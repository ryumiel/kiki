package coremodule

import (
	"context"
	"encoding/json"
	"time"
)

// Proof is issued by Core with a read. Each scope token
// remains valid until Core publishes a different token for that scope.
type Proof struct {
	Binding Binding           `json:"binding"`
	Scopes  map[string]string `json:"scopes"`
}

func DecodeProof(value any) (Proof, bool) {
	raw, err := json.Marshal(value)
	if err != nil {
		return Proof{}, false
	}
	var wire struct {
		Binding map[string]json.RawMessage `json:"binding"`
		Scopes  map[string]string          `json:"scopes"`
	}
	if json.Unmarshal(raw, &wire) != nil || wire.Binding == nil || len(wire.Scopes) == 0 {
		return Proof{}, false
	}
	for _, name := range []string{"core_instance_id", "mission_id", "generation", "player_revision"} {
		if field, ok := wire.Binding[name]; !ok || string(field) == "null" {
			return Proof{}, false
		}
	}
	var proof Proof
	if json.Unmarshal(raw, &proof) != nil || !proof.validFor(proof.Binding) {
		return Proof{}, false
	}
	return proof, true
}

func (p Proof) validFor(binding Binding) bool {
	if !p.Binding.Matches(binding) || len(p.Scopes) == 0 {
		return false
	}
	for scope, token := range p.Scopes {
		if scope == "" || token == "" {
			return false
		}
	}
	return true
}

func (p Proof) Matches(binding Binding, validity map[string]string) bool {
	if !p.validFor(binding) || validity == nil {
		return false
	}
	for scope, token := range p.Scopes {
		if scope == "" || token == "" || validity[scope] != token {
			return false
		}
	}
	return true
}

type Observation struct {
	Proof    Proof
	Previous *Observation
}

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
	fresh, err := ReadSnapshot(ctx, read)
	return err == nil && observation.Matches(fresh)
}

func (o *Observation) Matches(fresh Snapshot) bool {
	if o.Previous != nil && !o.Previous.Matches(fresh) {
		return false
	}
	return fresh.Lifecycle.Status == "active" && o.Proof.Matches(fresh.Binding, fresh.ObservationValidity)
}
