package memory

import (
	"context"
	"encoding/json"
)

var fixturePolicy = InstructionPolicy{
	ActivityForOwner: func(owner string) string {
		if owner == "" {
			return ""
		}
		return "dcs"
	},
	AllowsRole: func(activity, role string) bool {
		return role == "assistant" || activity != "" && activity != "dcs"
	},
}

func loadMemory(ctx context.Context, name string) (*Registry, error) {
	return openLocal(ctx, name, fixturePolicy)
}

func reloadMemory(ctx context.Context, name string, prior *Registry) (*Registry, error) {
	return Reload(ctx, name, prior, fixturePolicy)
}

func (r *Registry) lookup(activity string) *Lookup {
	return r.LookupAt(activity, r.Snapshot(context.Background(), activity))
}

// Keep delivery evidence from the verified reply, independently of any
// provider, so a later assertion can compare it with the new snapshot.
type checkedLookup struct {
	lookup *Lookup
	scope  *checkedEvidence
}

type checkedEvidence struct {
	registry *Registry
	Evidence
}

func (e *checkedEvidence) valid() bool {
	for _, ref := range e.References {
		if !ref.Valid() {
			return false
		}
	}
	return e.registry.IsCurrent()
}

func (e *checkedEvidence) reusable(pins Snapshot) bool {
	for _, ref := range e.References {
		if pins[ref.Source()] != ref {
			return false
		}
	}
	return e.valid()
}

func fixtureEdit(raw string) (Edit, bool) {
	var e Edit
	err := json.Unmarshal([]byte(raw), &e)
	return e, err == nil && e.Valid()
}

func (j *Job) executeChange(ctx context.Context, raw string) object {
	e, ok := fixtureEdit(raw)
	if !ok {
		panic("invalid edit fixture: " + raw)
	}
	out := j.Save(ctx, e)
	got := object{"status": out.Status}
	if out.SyncStatus != "" {
		got["sync_status"] = out.SyncStatus
	}
	return got
}
