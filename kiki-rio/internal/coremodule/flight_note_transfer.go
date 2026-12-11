package coremodule

import (
	"bytes"
	"crypto/rand"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"regexp"

	bolt "go.etcd.io/bbolt"
)

const flightNoteTransferVersion = 1
const maxFlightNoteExport = 64 << 20

var (
	noteCustodyBucket = []byte("flight-note-custody")
	noteCustodyKey    = []byte("owner")
	noteIDPattern     = regexp.MustCompile("^[0-9a-f]{32}$")
)

type FlightNoteCustody struct {
	ID       string `json:"id"`
	Epoch    uint64 `json:"epoch"`
	Target   string `json:"target,omitempty"`
	Imported string `json:"imported,omitempty"`
	Pending  bool   `json:"pending,omitempty"`
}

type noteTransferEnvelope struct {
	Version int    `json:"version"`
	Digest  string `json:"sha256"`
	Payload string `json:"payload"`
}

type noteTransfer struct {
	Source  string           `json:"source"`
	Target  string           `json:"target"`
	Epoch   uint64           `json:"epoch"`
	Sorties []retainedSortie `json:"sorties"`
}

type retainedSortie struct {
	ID    string       `json:"id"`
	Notes []NoteRecord `json:"notes"`
}

func flightNoteCustody(tx *bolt.Tx) (owner FlightNoteCustody, err error) {
	if bucket := tx.Bucket(noteCustodyBucket); bucket != nil {
		err = json.Unmarshal(bucket.Get(noteCustodyKey), &owner)
		if err == nil && !noteIDPattern.MatchString(owner.ID) {
			err = errors.New("invalid flight note store identity")
		}
	}
	return
}

func putFlightNoteCustody(tx *bolt.Tx, owner FlightNoteCustody) error {
	bucket, err := tx.CreateBucketIfNotExists(noteCustodyBucket)
	if err != nil {
		return err
	}
	raw, err := json.Marshal(owner)
	if err != nil {
		return err
	}
	return bucket.Put(noteCustodyKey, raw)
}

func (s FlightNoteStore) RetireAndExport(target string) ([]byte, error) {
	if !noteIDPattern.MatchString(target) {
		return nil, errors.New("invalid flight note destination identity")
	}
	db, err := s.open(true)
	if err != nil {
		return nil, err
	}
	defer db.Close()
	var export []byte
	err = db.Update(func(tx *bolt.Tx) error {
		owner, err := flightNoteCustody(tx)
		if err != nil {
			return err
		}
		if owner.ID == "" {
			owner.ID = newNoteStoreID()
		}
		if owner.Pending {
			return errors.New("activate the staged legacy flight notes before exporting again")
		}
		if owner.ID == target || owner.Target != "" && owner.Target != target {
			return errors.New("flight note store is already retired to a different destination")
		}
		sorties, err := retainedFlightNotes(tx)
		if err != nil {
			return err
		}
		data := noteTransfer{Source: owner.ID, Target: target, Epoch: owner.Epoch + 1, Sorties: sorties}
		if err = data.validate(); err != nil {
			return err
		}
		payload, err := json.Marshal(data)
		if err != nil {
			return err
		}
		export, err = json.Marshal(noteTransferEnvelope{
			Version: flightNoteTransferVersion,
			Digest:  fmt.Sprintf("%x", sha256.Sum256(payload)),
			Payload: string(payload),
		})
		if err != nil {
			return err
		}
		if len(export) > maxFlightNoteExport {
			return errors.New("flight note export exceeds the supported size")
		}
		owner.Target = target
		return putFlightNoteCustody(tx, owner)
	})
	if err != nil {
		return nil, err
	}
	return export, nil
}

func newNoteStoreID() string {
	var id [16]byte
	rand.Read(id[:])
	return hex.EncodeToString(id[:])
}

func (s FlightNoteStore) ImportRollback(raw []byte) (FlightNoteCustody, error) {
	data, digest, err := decodeFlightNoteTransfer(raw)
	if err != nil {
		return FlightNoteCustody{}, err
	}
	db, err := s.openMode(true, false)
	if err != nil {
		return FlightNoteCustody{}, err
	}
	defer db.Close()
	var owner FlightNoteCustody
	err = db.Update(func(tx *bolt.Tx) error {
		owner, err = flightNoteCustody(tx)
		if err != nil {
			return err
		}
		if owner.ID != data.Target {
			return errors.New("flight note transfer is addressed to a different store")
		}
		if owner.Target == "" && owner.Imported == digest {
			return nil
		}
		if owner.Target != data.Source || data.Epoch <= 1 || owner.Epoch != data.Epoch-2 {
			return errors.New("flight note transfer does not follow this store's retirement")
		}
		retained, err := retainedFlightNotes(tx)
		if err != nil {
			return err
		}
		if err = preserveRetainedFlightNotes(retained, data.Sorties); err != nil {
			return err
		}
		for _, sortie := range data.Sorties {
			for _, note := range sortie.Notes {
				rawNote, err := json.Marshal(note)
				if err != nil {
					return err
				}
				if err = saveFlightNote(tx, note, rawNote); err != nil {
					return err
				}
			}
		}
		owner.Target = ""
		owner.Epoch = data.Epoch
		owner.Imported = digest
		owner.Pending = true
		return putFlightNoteCustody(tx, owner)
	})
	return owner, err
}

func (s FlightNoteStore) ActivateRollback(receipt string) error {
	db, err := s.openMode(true, false)
	if err != nil {
		return err
	}
	defer db.Close()
	return db.Update(func(tx *bolt.Tx) error {
		owner, err := flightNoteCustody(tx)
		if err != nil {
			return err
		}
		if owner.Target != "" || owner.Imported == "" || owner.Imported != receipt {
			return errors.New("flight note activation does not match the staged transfer")
		}
		if !owner.Pending {
			return nil
		}
		owner.Pending = false
		return putFlightNoteCustody(tx, owner)
	})
}

func (s FlightNoteStore) Inspect() (map[string]any, error) {
	db, err := s.open(false)
	if err != nil {
		return nil, err
	}
	defer db.Close()
	var result map[string]any
	err = db.View(func(tx *bolt.Tx) error {
		owner, err := flightNoteCustody(tx)
		if err != nil {
			return err
		}
		sorties, err := retainedFlightNotes(tx)
		if err != nil {
			return err
		}
		records := 0
		for _, sortie := range sorties {
			records += len(sortie.Notes)
		}
		sample := func(offset int) any {
			if len(sorties) < offset {
				return nil
			}
			sortie := sorties[len(sorties)-offset]
			if len(sortie.Notes) == 0 {
				return nil
			}
			orderFlightNotes(sortie.Notes)
			return map[string]any{"sortie_id": sortie.ID, "sample": sortie.Notes[0]}
		}
		result = map[string]any{
			"id": owner.ID, "epoch": owner.Epoch, "sha256": owner.Imported,
			"pending": owner.Pending, "writer_active": owner.Target == "" && !owner.Pending,
			"record_count": records, "sortie_count": len(sorties),
			"current": sample(1), "previous": sample(2),
		}
		return nil
	})
	return result, err
}

func decodeFlightNoteTransfer(raw []byte) (noteTransfer, string, error) {
	var envelope noteTransferEnvelope
	var payload noteTransfer
	if len(raw) > maxFlightNoteExport {
		return payload, "", errors.New("flight note export exceeds the supported size")
	}
	if err := strictNoteJSON(raw, &envelope); err != nil {
		return payload, "", err
	}
	if envelope.Version != flightNoteTransferVersion || fmt.Sprintf("%x", sha256.Sum256([]byte(envelope.Payload))) != envelope.Digest {
		return payload, "", errors.New("invalid flight note transfer version or digest")
	}
	if err := strictNoteJSON([]byte(envelope.Payload), &payload); err != nil {
		return payload, "", err
	}
	return payload, envelope.Digest, payload.validate()
}

func strictNoteJSON(raw []byte, destination any) error {
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(destination); err != nil {
		return err
	}
	if err := decoder.Decode(new(any)); err != io.EOF {
		return errors.New("trailing data in flight note transfer")
	}
	return nil
}

func (t noteTransfer) validate() error {
	if t.Epoch == 0 || t.Epoch > 9007199254740991 || t.Source == t.Target ||
		!noteIDPattern.MatchString(t.Source) || !noteIDPattern.MatchString(t.Target) || t.Sorties == nil {
		return errors.New("invalid flight note transfer header")
	}
	seen := make(map[string]bool, len(t.Sorties))
	for _, sortie := range t.Sorties {
		if sortie.ID == "" || seen[sortie.ID] || len(sortie.Notes) == 0 {
			return errors.New("invalid sortie order in flight note transfer")
		}
		seen[sortie.ID] = true
		notes := make(map[string]bool, len(sortie.Notes))
		for _, note := range sortie.Notes {
			if note.ID == "" || note.SortieID != sortie.ID || notes[note.ID] {
				return errors.New("invalid record identity in flight note transfer")
			}
			notes[note.ID] = true
		}
	}
	return checkFlightNoteTransferBudget(t.Sorties)
}

// Match the native profile budget, including both JSON encoding layers.
func checkFlightNoteTransferBudget(sorties []retainedSortie) error {
	size := int64(4096)
	for _, sortie := range sorties {
		size += 128 + 12*int64(len(sortie.ID))
		for _, note := range sortie.Notes {
			stringBytes := len(note.ID) + len(note.SortieID) + len(note.MissionID) + len(note.Kind) +
				len(note.Text) + len(note.LandingEventID) + len(note.LandingTimeBasis) + len(note.AltitudeReference)
			size += 1024 + 12*int64(stringBytes)
		}
		if size > maxFlightNoteExport {
			return errors.New("flight note history exceeds the portable transfer budget")
		}
	}
	return nil
}

func retainedFlightNotes(tx *bolt.Tx) ([]retainedSortie, error) {
	ordered := []retainedSortie{}
	order, all := tx.Bucket([]byte("sorties")), tx.Bucket([]byte("notes"))
	if order == nil && all == nil {
		return ordered, nil
	}
	if order == nil || all == nil {
		return nil, errors.New("incomplete flight note bucket layout")
	}
	err := order.ForEach(func(key, id []byte) error {
		bucket := all.Bucket(id)
		if len(key) != binary.Size(uint64(0)) || bucket == nil {
			return errors.New("invalid flight note sortie index")
		}
		sortie := retainedSortie{ID: string(id)}
		if err := bucket.ForEach(func(key, data []byte) error {
			var note NoteRecord
			if err := strictNoteJSON(data, &note); err != nil {
				return err
			}
			if string(key) != note.ID {
				return errors.New("flight note key differs from record identity")
			}
			sortie.Notes = append(sortie.Notes, note)
			return nil
		}); err != nil {
			return err
		}
		ordered = append(ordered, sortie)
		return nil
	})
	if err != nil {
		return nil, err
	}
	buckets := 0
	if err = all.ForEachBucket(func([]byte) error {
		buckets++
		return nil
	}); err != nil {
		return nil, err
	}
	if len(ordered) != buckets {
		return nil, errors.New("flight note sortie index does not cover all records")
	}
	return ordered, nil
}

func preserveRetainedFlightNotes(retained, imported []retainedSortie) error {
	if len(retained) > len(imported) {
		return errors.New("flight note transfer would omit retained sorties")
	}
	for i, sortie := range retained {
		if imported[i].ID != sortie.ID {
			return errors.New("flight note transfer conflicts with retained sortie order")
		}
		notes := make(map[string][]byte, len(imported[i].Notes))
		for _, note := range imported[i].Notes {
			// All records were already checked by the JSON decoder.
			notes[note.ID], _ = json.Marshal(note)
		}
		for _, note := range sortie.Notes {
			raw, _ := json.Marshal(note)
			if !bytes.Equal(raw, notes[note.ID]) {
				return errors.New("flight note transfer conflicts with a retained record")
			}
		}
	}
	return nil
}

func ReadFlightNoteExport(input io.Reader) ([]byte, error) {
	raw, err := io.ReadAll(io.LimitReader(input, maxFlightNoteExport+1))
	if err == nil && len(raw) > maxFlightNoteExport {
		err = errors.New("flight note export exceeds the supported size")
	}
	return raw, err
}
