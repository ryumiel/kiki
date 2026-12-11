package coremodule

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"sort"
	"time"

	bolt "go.etcd.io/bbolt"
)

// Only explicit retention requests reach the store. Conversational memory is
// scoped to the voice operation and never opens this database.
type FlightNoteStore struct{ Dir string }

func (s FlightNoteStore) open(write bool) (*bolt.DB, error) {
	return s.openMode(write, write)
}

func (s FlightNoteStore) openMode(write, create bool) (*bolt.DB, error) {
	dir := s.Dir
	if dir == "" {
		root, err := os.UserConfigDir()
		if err != nil {
			return nil, err
		}
		dir = filepath.Join(root, "Kiki", "Rio")
	}
	path := filepath.Join(dir, "flight-notes.db")
	if create {
		if err := os.MkdirAll(dir, 0700); err != nil {
			return nil, err
		}
	} else if _, err := os.Stat(path); err != nil {
		return nil, err
	}
	return bolt.Open(path, 0600, &bolt.Options{ReadOnly: !write, Timeout: 250 * time.Millisecond})
}

func (s FlightNoteStore) Save(record NoteRecord) error {
	if record.SortieID == "" || record.ID == "" {
		return errors.New("missing sortie or note identifier")
	}
	data, err := json.Marshal(record)
	if err != nil {
		return err
	}
	db, err := s.open(true)
	if err != nil {
		return err
	}
	defer db.Close()
	return db.Update(func(tx *bolt.Tx) error {
		owner, err := flightNoteCustody(tx)
		if err != nil {
			return err
		}
		if owner.Target != "" || owner.Pending {
			return errors.New("legacy flight note writer is inactive")
		}
		if err = saveFlightNote(tx, record, data); err != nil || owner.ID == "" {
			return err
		}
		sorties, err := retainedFlightNotes(tx)
		if err != nil {
			return err
		}
		return checkFlightNoteTransferBudget(sorties)
	})
}

func saveFlightNote(tx *bolt.Tx, record NoteRecord, data []byte) error {
	order, err := tx.CreateBucketIfNotExists([]byte("sorties"))
	if err != nil {
		return err
	}
	all, err := tx.CreateBucketIfNotExists([]byte("notes"))
	if err != nil {
		return err
	}
	sortie := []byte(record.SortieID)
	bucket := all.Bucket(sortie)
	if bucket == nil {
		bucket, err = all.CreateBucket(sortie)
		if err != nil {
			return err
		}
		seq, err := order.NextSequence()
		if err != nil {
			return err
		}
		if err = order.Put(binary.BigEndian.AppendUint64(nil, seq), sortie); err != nil {
			return err
		}
	}
	key := []byte(record.ID)
	if prior := bucket.Get(key); prior != nil {
		if bytes.Equal(prior, data) {
			return nil
		}
		return errors.New("note identifier already in use")
	}
	return bucket.Put(key, data)
}

func (s FlightNoteStore) Query(sortieID string) ([]NoteRecord, error) { return s.read(sortieID, false) }
func (s FlightNoteStore) Previous(sortieID string) ([]NoteRecord, error) {
	return s.read(sortieID, true)
}

func (s FlightNoteStore) read(sortieID string, previous bool) ([]NoteRecord, error) {
	result := []NoteRecord{}
	if sortieID == "" {
		return nil, errors.New("missing sortie identifier")
	}
	db, err := s.open(false)
	if errors.Is(err, os.ErrNotExist) {
		return result, nil
	}
	if err != nil {
		return nil, err
	}
	defer db.Close()
	err = db.View(func(tx *bolt.Tx) error {
		all := tx.Bucket([]byte("notes"))
		if all == nil {
			return nil
		}
		target := []byte(sortieID)
		if previous {
			order := tx.Bucket([]byte("sorties"))
			if order == nil {
				return nil
			}
			cursor := order.Cursor()
			var last []byte
			for key, id := cursor.First(); key != nil; key, id = cursor.Next() {
				if bytes.Equal(target, id) {
					break
				}
				last = id
			}
			if last == nil {
				return nil
			}
			target = last
		}
		bucket := all.Bucket(target)
		if bucket == nil {
			return nil
		}
		return bucket.ForEach(func(_, data []byte) error {
			var record NoteRecord
			if err := json.Unmarshal(data, &record); err != nil {
				return err
			}
			result = append(result, record)
			return nil
		})
	})
	if err != nil {
		return nil, err
	}
	orderFlightNotes(result)
	return result, nil
}

func orderFlightNotes(notes []NoteRecord) {
	// Within a sortie, debrief notes follow the observed mission clock.
	sort.SliceStable(notes, func(i, j int) bool {
		a, b := notes[i].AtMissionSeconds, notes[j].AtMissionSeconds
		return a != nil && (b == nil || *a < *b)
	})
}
