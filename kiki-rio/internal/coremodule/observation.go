package coremodule

import (
	"context"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/corewire"
)

type Proof = corewire.Proof
type Observation = corewire.Observation

func (t *Turn) rememberObservation(observation *Observation) {
	// Reads are serialized by the owner, and this link is immutable after publication.
	observation.Previous = t.Observed.Load()
	t.Observed.Store(observation)
}

func (t *Turn) matchesObservations(fresh Snapshot) bool {
	observation := t.Observed.Load()
	return observation == nil || observation.Matches(fresh)
}

func (t *Turn) ObservationCurrent(ctx context.Context, read Reader) bool {
	observation := t.Observed.Load()
	if observation == nil {
		return true
	}
	ctx, cancel := context.WithTimeout(ctx, time.Second)
	defer cancel()
	fresh, err := corewire.ReadSnapshot(ctx, read)
	return err == nil && observation.Matches(fresh)
}
