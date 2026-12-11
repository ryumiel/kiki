package externalmemory

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"

	bolt "go.etcd.io/bbolt"
)

const (
	transferFormat    = "kiki-memory/1"
	reservationFormat = "kiki-memory-reservation/1"
	maxTransferBytes  = 64 << 20
)

var (
	transferID   = regexp.MustCompile("^[a-f0-9]{32}$")
	nativeSource = regexp.MustCompile("^native-v1-[a-f0-9]{64}$")
	releasedKey  = []byte("released_transfer")
)

type admission struct {
	Conversation string `json:"conversation_id"`
	Incarnation  string `json:"incarnation"`
	Revision     string `json:"revision"`
	Token        string `json:"source_token"`
	Turn         string `json:"turn"`
	InputID      int32  `json:"input_id"`
}

func (a admission) valid() bool {
	if observationSequence("turn-"+a.Turn) == 0 || a.InputID <= 0 {
		return false
	}
	for _, field := range []string{a.Conversation, a.Incarnation, a.Revision, a.Token} {
		if field == "" || len(field) > 128 || strings.ContainsRune(field, 0) {
			return false
		}
	}
	return true
}

func (a admission) observationID() string {
	return "native-v1-" + fingerprint([]string{a.Conversation, a.Incarnation, a.Revision, a.Token, a.Turn, strconv.FormatInt(int64(a.InputID), 10)})
}

type reservation struct {
	Format string `json:"format"`
	Scope  string `json:"scope"`
	ID     string `json:"transfer_id"`
	Digest string `json:"digest"`
}

type transfer struct {
	Format   string `json:"format"`
	ID       string `json:"transfer_id"`
	ParentID string `json:"parent_transfer_id,omitempty"`
	Digest   string `json:"digest"`
	Payload  string `json:"payload"`
}

type transferData struct {
	Scope        string            `json:"scope"`
	Refresh      string            `json:"refresh"`
	Snapshot     *Snapshot         `json:"snapshot"`
	Observations []Observation     `json:"observations"`
	Records      map[string]record `json:"records"`
	Pending      []string          `json:"pending"`
}

func validSource(id string) bool {
	return observationSequence(id) != 0 || nativeSource.MatchString(id)
}

func storedObservationKey(id string) []byte {
	if nativeSource.MatchString(id) {
		return []byte(id)
	}
	return observationKey(observationSequence(id))
}

func consumedReservation(id string) []byte {
	return []byte("consumed_reservation:" + id)
}

func hashPayload(payload string) string {
	sum := sha256.Sum256([]byte(payload))
	return hex.EncodeToString(sum[:])
}

// Release freezes the source before exposing its snapshot. Retrying with the
// same transfer ID reads the same bytes while the legacy writer remains stopped.
func (c Config) Release(input io.Reader, output io.Writer) error {
	contents, err := io.ReadAll(io.LimitReader(input, 1025))
	if err != nil {
		return err
	}
	var destination reservation
	if len(contents) > 1024 || json.Unmarshal(contents, &destination) != nil ||
		destination.Format != reservationFormat || !transferID.MatchString(destination.ID) ||
		destination.Scope != fingerprint([]string{c.Repository, c.Branch, c.Path}) ||
		destination.Digest != fingerprint([]string{destination.Scope, destination.ID}) {
		return errors.New("memory destination reservation does not match this queue; run kiki-cli memory prepare-import with the matching configuration")
	}
	id := destination.ID
	var bundle transfer
	err = c.withStoppedWorker(func(tx *bolt.Tx) error {
		metadata := tx.Bucket(metadataBucket)
		if metadata.Get(consumedReservation(id)) != nil {
			return errors.New("memory destination reservation has already been consumed; make a new reservation")
		}
		if saved := metadata.Get(releasedKey); saved != nil {
			if err := json.Unmarshal(saved, &bundle); err != nil {
				return err
			}
			if bundle.ID != id {
				return errors.New("memory queue was released under another transfer ID")
			}
			return nil
		}
		data, err := readTransferData(tx)
		if err != nil {
			return err
		}
		payload, err := json.Marshal(data)
		if err != nil {
			return err
		}
		bundle = transfer{
			Format: transferFormat, ID: id, Payload: string(payload), Digest: hashPayload(string(payload)),
		}
		encoded, err := json.Marshal(bundle)
		if err != nil {
			return err
		}
		if len(encoded) >= maxTransferBytes {
			return errors.New("memory bundle exceeds its size limit")
		}
		return metadata.Put(releasedKey, encoded)
	})
	if err != nil {
		return err
	}
	return json.NewEncoder(output).Encode(bundle)
}

func readTransferData(tx *bolt.Tx) (transferData, error) {
	metadata := tx.Bucket(metadataBucket)
	data := transferData{
		Scope:        string(metadata.Get(scopeKey)),
		Refresh:      string(metadata.Get(availabilityKey)),
		Observations: []Observation{},
		Records:      map[string]record{},
		Pending:      []string{},
	}
	if raw := metadata.Get(snapshotKey); raw != nil {
		if err := json.Unmarshal(raw, &data.Snapshot); err != nil {
			return data, err
		}
	}
	cursor := tx.Bucket(observationBucket).Cursor()
	for key, value := cursor.Last(); key != nil; key, value = cursor.Prev() {
		var observation Observation
		if err := json.Unmarshal(value, &observation); err != nil {
			return data, err
		}
		data.Observations = append(data.Observations, observation)
	}
	if err := tx.Bucket(candidateBucket).ForEach(func(key, value []byte) error {
		var candidate record
		if err := json.Unmarshal(value, &candidate); err != nil {
			return err
		}
		data.Records[string(key)] = candidate
		return nil
	}); err != nil {
		return data, err
	}
	return data, tx.Bucket(queueBucket).ForEach(func(key, _ []byte) error {
		data.Pending = append(data.Pending, string(key))
		return nil
	})
}

// Restore accepts a reverse export only for the active legacy release. The
// retained source data is used to reject conflicting immutable identities.
func (c Config) Restore(input io.Reader) error {
	bytes, err := io.ReadAll(io.LimitReader(input, maxTransferBytes+1))
	if err != nil {
		return err
	}
	if len(bytes) > maxTransferBytes {
		return errors.New("memory bundle exceeds its size limit")
	}
	var bundle transfer
	if err := json.Unmarshal(bytes, &bundle); err != nil {
		return err
	}
	if bundle.Format != transferFormat || !transferID.MatchString(bundle.ID) ||
		!transferID.MatchString(bundle.ParentID) || bundle.ID == bundle.ParentID ||
		bundle.Digest != hashPayload(bundle.Payload) {
		return errors.New("invalid reverse memory transfer")
	}
	var data transferData
	if err := json.Unmarshal([]byte(bundle.Payload), &data); err != nil {
		return err
	}
	if err := c.validateTransferData(data); err != nil {
		return err
	}
	return c.withStoppedWorker(func(tx *bolt.Tx) error {
		metadata := tx.Bucket(metadataBucket)
		receipt := bundle.ID + " " + bundle.Digest
		consumedKey := consumedReservation(bundle.ParentID)
		activeRelease := metadata.Get(releasedKey)
		if activeRelease == nil && string(metadata.Get(consumedKey)) == receipt {
			return nil
		}
		var previous transfer
		if err := json.Unmarshal(activeRelease, &previous); err != nil || previous.ID != bundle.ParentID {
			return errors.New("reverse transfer does not match the frozen Go queue")
		}
		if err := restoreTransferData(tx, data); err != nil {
			return err
		}
		if err := metadata.Put(consumedKey, []byte(receipt)); err != nil {
			return err
		}
		return metadata.Delete(releasedKey)
	})
}

func (c Config) validateTransferData(data transferData) error {
	if data.Scope != fingerprint([]string{c.Repository, c.Branch, c.Path}) || len(data.Pending) > maxPending {
		return errors.New("invalid memory scope or queue size")
	}
	validSnapshot := func(s Snapshot) bool {
		return s.Path == c.Path && revisionPattern.MatchString(s.Revision) && s.Detail.valid()
	}
	validObservation := func(o Observation) bool {
		if !validSnapshot(o.Snapshot) {
			return false
		}
		if o.Admission == nil {
			return observationSequence(o.ID) != 0
		}
		return o.Admission.valid() && o.Admission.observationID() == o.ID
	}
	if data.Snapshot != nil && !validSnapshot(*data.Snapshot) {
		return errors.New("invalid memory snapshot")
	}
	seen := map[string]Observation{}
	for _, o := range data.Observations {
		if _, exists := seen[o.ID]; !validObservation(o) || exists {
			return errors.New("invalid or duplicate memory observation")
		}
		seen[o.ID] = o
	}
	pending := map[string]bool{}
	for _, id := range data.Pending {
		if _, ok := data.Records[id]; !ok || pending[id] {
			return errors.New("memory queue references a missing or duplicate candidate")
		}
		pending[id] = true
	}
	states := []string{queued, reconciling, published, heldStale, heldInvalid, heldIDConflict, "held_no_change", unavailable}
	for id, r := range data.Records {
		if existing, ok := seen[r.ObservedTurn.ID]; ok && !sameObservation(existing, r.ObservedTurn) {
			return fmt.Errorf("conflicting memory observation provenance for %s", id)
		}
		seen[r.ObservedTurn.ID] = r.ObservedTurn
		if id != r.ID || r.Candidate.validate() != nil || !validObservation(r.ObservedTurn) ||
			r.Source != r.ObservedTurn.ID || r.Base != r.ObservedTurn.Revision ||
			!slices.Contains(states, r.State) || r.Attempts < 0 || r.Attempts > maxAttempts ||
			pending[id] != (r.State == queued || r.State == reconciling) ||
			(r.Revision != "" && !revisionPattern.MatchString(r.Revision)) ||
			(r.UnconfirmedRevision != "" && !revisionPattern.MatchString(r.UnconfirmedRevision)) ||
			(r.State == published && r.Revision == "") {
			return fmt.Errorf("invalid migrated memory candidate %s", id)
		}
	}
	return nil
}

func sameObservation(a, b Observation) bool {
	return a.ID == b.ID && a.Path == b.Path && a.Revision == b.Revision && a.Detail == b.Detail &&
		a.AcceptedAt.Equal(b.AcceptedAt) && a.ObservedAt.Equal(b.ObservedAt) &&
		(a.Admission == nil && b.Admission == nil || a.Admission != nil && b.Admission != nil && *a.Admission == *b.Admission)
}

func restoreTransferData(tx *bolt.Tx, data transferData) error {
	old, err := readTransferData(tx)
	if err != nil {
		return err
	}
	for id, record := range old.Records {
		incoming, ok := data.Records[id]
		if !ok || incoming.Candidate != record.Candidate || !sameObservation(incoming.ObservedTurn, record.ObservedTurn) {
			return fmt.Errorf("reverse transfer conflicts with candidate %s", id)
		}
	}
	metadata := tx.Bucket(metadataBucket)
	if err := metadata.Put(availabilityKey, []byte(data.Refresh)); err != nil {
		return err
	}
	if data.Snapshot != nil {
		value, err := json.Marshal(data.Snapshot)
		if err != nil {
			return err
		}
		if err := metadata.Put(snapshotKey, value); err != nil {
			return err
		}
	} else if old.Snapshot != nil {
		return errors.New("reverse transfer lost the last accepted snapshot")
	}
	bucket := tx.Bucket(observationBucket)
	for _, observation := range data.Observations {
		key := storedObservationKey(observation.ID)
		if value := bucket.Get(key); value != nil {
			var existing Observation
			if err := json.Unmarshal(value, &existing); err != nil || !sameObservation(existing, observation) {
				return fmt.Errorf("reverse transfer conflicts with observation %s", observation.ID)
			}
			continue
		}
		value, err := json.Marshal(observation)
		if err != nil {
			return err
		}
		if err := bucket.Put(key, value); err != nil {
			return err
		}
	}
	for _, record := range data.Records {
		if err := writeCandidate(tx, record); err != nil {
			return err
		}
	}
	for _, id := range old.Pending {
		if err := tx.Bucket(queueBucket).Delete([]byte(id)); err != nil {
			return err
		}
	}
	for _, id := range data.Pending {
		if err := tx.Bucket(queueBucket).Put([]byte(id), []byte{1}); err != nil {
			return err
		}
	}
	return nil
}

func (c Config) withStoppedWorker(apply func(*bolt.Tx) error) error {
	if _, err := os.Stat(c.StateFile); err != nil {
		return fmt.Errorf("legacy memory state unavailable: %w", err)
	}
	worker, err := bolt.Open(c.StateFile+".worker", 0600, &bolt.Options{Timeout: 500 * time.Millisecond})
	if err != nil {
		return errors.New("stop the legacy memory worker before transferring custody")
	}
	defer worker.Close()
	return c.updateState(true, apply)
}
