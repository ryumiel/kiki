package externalmemory

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"time"

	bolt "go.etcd.io/bbolt"
)

const maxPending = 32

var (
	metadataBucket  = []byte("metadata")
	candidateBucket = []byte("candidates")
	queueBucket     = []byte("queue")
	scopeKey        = []byte("scope")
	snapshotKey     = []byte("snapshot")
	availabilityKey = []byte("availability")
)

type Snapshot struct {
	Path       string    `json:"path"`
	Revision   string    `json:"revision"`
	Detail     Detail    `json:"detail"`
	AcceptedAt time.Time `json:"accepted_at"`
}

type Candidate struct {
	ID     string `json:"id"`
	Base   string `json:"base"`
	Source string `json:"source"`
	Issue  string `json:"issue"`
	Detail Detail `json:"detail"`
}

func (c Candidate) validate() error {
	if !candidateIDPattern.MatchString(c.ID) || !revisionPattern.MatchString(c.Base) ||
		!issuePattern.MatchString(c.Issue) || !c.Detail.valid() || !validSource(c.Source) {
		return errors.New("candidate requires a stable ID, full base revision, observed turn ID, GitHub issue URL and reply detail")
	}
	return nil
}

type record struct {
	Candidate
	ObservedTurn        Observation `json:"observed_turn"`
	State               string      `json:"state"`
	Attempts            int         `json:"attempts"`
	Revision            string      `json:"revision,omitempty"`
	UnconfirmedRevision string      `json:"unconfirmed_revision,omitempty"`
}

const (
	queued         = "queued"
	reconciling    = "reconciling"
	published      = "published"
	heldStale      = "held_stale"
	heldInvalid    = "held_invalid"
	heldIDConflict = "held_id_conflict"
	unavailable    = "unavailable"
)

type Status struct {
	Refresh     string    `json:"refresh"`
	Snapshot    *Snapshot `json:"snapshot,omitempty"`
	AgeSeconds  *int64    `json:"snapshot_age_seconds,omitempty"`
	AutoPublish bool      `json:"auto_publish"`
	Pending     int       `json:"pending"`
	Candidate   *record   `json:"candidate,omitempty"`
}

func (c Config) Status(id string) (status Status, err error) {
	err = c.update(func(tx *bolt.Tx) error {
		metadata := tx.Bucket(metadataBucket)
		status.Refresh = string(metadata.Get(availabilityKey))
		if status.Refresh == "" {
			status.Refresh = "waiting"
		}
		status.AutoPublish = c.Publisher != nil
		status.Pending = tx.Bucket(queueBucket).Stats().KeyN
		if data := metadata.Get(snapshotKey); data != nil {
			status.Snapshot = new(Snapshot)
			if err := json.Unmarshal(data, status.Snapshot); err != nil {
				return err
			}
			age := max(int64(time.Since(status.Snapshot.AcceptedAt)/time.Second), 0)
			status.AgeSeconds = &age
		}
		if id != "" {
			result, err := readCandidate(tx, id)
			if err != nil {
				return err
			}
			if result.State == queued && c.Publisher == nil {
				result.State = "held_disabled"
			}
			status.Candidate = &result
		}
		return nil
	})
	return status, err
}

func (c Config) Submit(candidate Candidate) error {
	if err := candidate.validate(); err != nil {
		return err
	}
	return c.update(func(tx *bolt.Tx) error {
		candidates := tx.Bucket(candidateBucket)
		if data := candidates.Get([]byte(candidate.ID)); data != nil {
			var existing record
			if err := json.Unmarshal(data, &existing); err != nil {
				return err
			}
			if existing.Candidate != candidate {
				return errors.New("candidate ID already binds different input")
			}
			return nil
		}
		turn, err := observedSourceTurn(tx, candidate)
		if err != nil {
			return err
		}
		return enqueue(tx, record{Candidate: candidate, ObservedTurn: turn, State: queued})
	})
}

// Retry permits another bounded cycle with the same evidence and ID. Held
// stale or invalid candidates need a new proposal rather than a retry.
func (c Config) Retry(id string) error {
	return c.update(func(tx *bolt.Tx) error {
		r, err := readCandidate(tx, id)
		if err != nil {
			return err
		}
		if r.State != unavailable {
			return errors.New("only unavailable candidates can be retried")
		}
		r.State = queued
		r.Attempts = 0
		return enqueue(tx, r)
	})
}

func enqueue(tx *bolt.Tx, r record) error {
	queue := tx.Bucket(queueBucket)
	if queue.Stats().KeyN >= maxPending {
		return errors.New("external memory candidate queue is full")
	}
	if err := writeCandidate(tx, r); err != nil {
		return err
	}
	return queue.Put([]byte(r.ID), []byte{1})
}

func readCandidate(tx *bolt.Tx, id string) (r record, err error) {
	data := tx.Bucket(candidateBucket).Get([]byte(id))
	if data == nil {
		return r, errors.New("external memory candidate not found")
	}
	err = json.Unmarshal(data, &r)
	return r, err
}

func writeCandidate(tx *bolt.Tx, r record) error {
	data, err := json.Marshal(r)
	if err != nil {
		return err
	}
	return tx.Bucket(candidateBucket).Put([]byte(r.ID), data)
}

func (c Config) saveCandidate(r record, finished bool) error {
	return c.update(func(tx *bolt.Tx) error {
		if finished {
			if err := tx.Bucket(queueBucket).Delete([]byte(r.ID)); err != nil {
				return err
			}
		}
		return writeCandidate(tx, r)
	})
}

func (c Config) nextCandidate() (r record, err error) {
	err = c.update(func(tx *bolt.Tx) error {
		key, _ := tx.Bucket(queueBucket).Cursor().First()
		if key != nil {
			r, err = readCandidate(tx, string(key))
		}
		return err
	})
	return r, err
}

func (c Config) saveSnapshot(state string, snapshot *Snapshot) error {
	return c.update(func(tx *bolt.Tx) error {
		bucket := tx.Bucket(metadataBucket)
		if err := bucket.Put(availabilityKey, []byte(state)); err != nil || snapshot == nil {
			return err
		}
		data, err := json.Marshal(snapshot)
		if err != nil {
			return err
		}
		return bucket.Put(snapshotKey, data)
	})
}

func (c Config) update(apply func(*bolt.Tx) error) error {
	return c.updateState(false, apply)
}

func (c Config) updateState(allowReleased bool, apply func(*bolt.Tx) error) error {
	if err := c.validate(); err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(c.StateFile), 0700); err != nil {
		return err
	}
	db, err := bolt.Open(c.StateFile, 0600, &bolt.Options{Timeout: 500 * time.Millisecond})
	if err != nil {
		return fmt.Errorf("open external memory state: %w", err)
	}
	defer db.Close()
	scope := fingerprint([]string{c.Repository, c.Branch, c.Path})
	return db.Update(func(tx *bolt.Tx) error {
		for _, bucket := range [][]byte{metadataBucket, candidateBucket, queueBucket, observationBucket} {
			if _, err := tx.CreateBucketIfNotExists(bucket); err != nil {
				return err
			}
		}
		metadata := tx.Bucket(metadataBucket)
		switch saved := string(metadata.Get(scopeKey)); saved {
		case scope:
		case "":
			if err := metadata.Put(scopeKey, []byte(scope)); err != nil {
				return err
			}
		default:
			return errors.New("external memory state belongs to a different repository, branch or path")
		}
		if !allowReleased && metadata.Get(releasedKey) != nil {
			return errors.New("memory queue custody has been released; use kiki-cli memory")
		}
		return apply(tx)
	})
}

func fingerprint(fields []string) string {
	input, _ := json.Marshal(fields)
	sum := sha256.Sum256(input)
	return hex.EncodeToString(sum[:])
}
