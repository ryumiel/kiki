package externalmemory

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"strconv"
	"strings"
	"time"

	bolt "go.etcd.io/bbolt"
)

const recentTurnLimit = 64

var observationBucket = []byte("observations")

type Observation struct {
	ID string `json:"id"`
	Snapshot
	ObservedAt time.Time  `json:"observed_at"`
	Admission  *admission `json:"admission,omitempty"`
}

// Observe records revision provenance without putting database I/O or Git on
// the voice path. A full queue drops new observations to keep speech responsive.
func (r *Runtime) Observe(snapshot Snapshot) {
	if snapshot.Revision == "" {
		return
	}
	select {
	case r.observations <- Observation{Snapshot: snapshot, ObservedAt: time.Now().UTC()}:
	default:
	}
}

func (r *Runtime) recordObservations(ctx context.Context) {
	for {
		select {
		case first := <-r.observations:
			r.flushObservations([]Observation{first})
		case <-ctx.Done():
			r.flushObservations(nil)
			return
		}
	}
}

func (r *Runtime) flushObservations(batch []Observation) {
drain:
	for len(batch) < recentTurnLimit {
		select {
		case observation := <-r.observations:
			batch = append(batch, observation)
		default:
			break drain
		}
	}
	if len(batch) != 0 {
		if err := r.config.saveObservations(batch); err != nil {
			log.Print("Rio external memory worker could not record turn provenance")
		}
	}
}

func observationSequence(id string) uint64 {
	part, ok := strings.CutPrefix(id, "turn-")
	n, err := strconv.ParseUint(part, 10, 64)
	if !ok || err != nil || strconv.FormatUint(n, 10) != part {
		return 0
	}
	return n
}

func observationKey(sequence uint64) []byte {
	return []byte(fmt.Sprintf("%020d", sequence))
}

func (c Config) saveObservations(batch []Observation) error {
	return c.update(func(tx *bolt.Tx) error {
		bucket := tx.Bucket(observationBucket)
		for _, observation := range batch {
			sequence, err := bucket.NextSequence()
			if err != nil {
				return err
			}
			observation.ID = "turn-" + strconv.FormatUint(sequence, 10)
			data, err := json.Marshal(observation)
			if err != nil {
				return err
			}
			if err := bucket.Put(observationKey(sequence), data); err != nil {
				return err
			}
			if sequence > recentTurnLimit {
				if err := bucket.Delete(observationKey(sequence - recentTurnLimit)); err != nil {
					return err
				}
			}
		}
		return nil
	})
}

func (c Config) Observations() ([]Observation, error) {
	result := make([]Observation, 0)
	err := c.update(func(tx *bolt.Tx) error {
		cursor := tx.Bucket(observationBucket).Cursor()
		for key, value := cursor.Last(); key != nil; key, value = cursor.Prev() {
			var observation Observation
			if err := json.Unmarshal(value, &observation); err != nil {
				return err
			}
			result = append(result, observation)
		}
		return nil
	})
	return result, err
}

func observedSourceTurn(tx *bolt.Tx, candidate Candidate) (Observation, error) {
	key := storedObservationKey(candidate.Source)
	data := tx.Bucket(observationBucket).Get(key)
	if data == nil {
		return Observation{}, errors.New("candidate source must identify a retained Rio turn")
	}
	var observation Observation
	if err := json.Unmarshal(data, &observation); err != nil {
		return Observation{}, err
	}
	if observation.Revision != candidate.Base {
		return Observation{}, errors.New("candidate base does not match the source turn's observed revision")
	}
	return observation, nil
}
