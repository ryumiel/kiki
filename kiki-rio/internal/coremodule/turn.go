package coremodule

import (
	"context"
	"encoding/json"
	"errors"
	"sync"
	"sync/atomic"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
)

type object = map[string]any

type Reader func(context.Context, string, map[string]any, int64, any) error

// WritePermit is supplied by the voice operation owner. Claim atomically
// fences retirement against first dispatch. Settlement, when supplied, binds
// an admitted write to the authenticated peer after the turn ends.
type WritePermit struct {
	Granted    bool
	Authority  context.Context
	Claim      func() bool
	Settlement func() (context.Context, context.CancelFunc)
}

type Invocation struct {
	Name, ID, Arguments string
	ReadOnly            bool
}

// Turn owns the catalog and scoped read state for one admitted Core turn.
// Baseline and Observed can be inspected by the voice playback owner to fence
// outputs when a context update invalidates an observation.
type Turn struct {
	Baseline    atomic.Pointer[Snapshot]
	Observed    atomic.Pointer[Observation]
	Catalog     atomic.Pointer[Catalog]
	reads       sync.Mutex
	readResults map[string]turnRead
}

func (t *Turn) Admit(baseline, current *Snapshot) bool {
	if baseline == nil || current == nil || !current.Usable() || !baseline.Binding.Matches(current.Binding) {
		return false
	}
	t.Baseline.Store(baseline)
	return true
}

func ReadSnapshot(ctx context.Context, read Reader) (Snapshot, error) {
	var result Snapshot
	err := read(ctx, "/v1/context/snapshot", nil, 65536, &result)
	return result, err
}

func (t *Turn) LoadCatalog(ctx context.Context, read Reader, snapshot Snapshot) error {
	catalog, err := LoadCatalog(ctx, read, snapshot.Binding)
	if err != nil {
		return err
	}
	t.Catalog.Store(catalog)
	return nil
}

func (t *Turn) Instructions(prompts, routing object, actions bool) string {
	turn := kikiapp.DCSContext{Preferences: prompts, Actions: actions, Routing: routing}
	if baseline := t.Baseline.Load(); baseline != nil {
		turn.CockpitIdentity = object{"binding": baseline.Binding, "observation_id": baseline.Observation}
	}
	return kikiapp.DCSInstructions(turn)
}

func (t *Turn) ContextUpdate(version, previous uint64) (uint64, string) {
	if version <= previous {
		return previous, ""
	}
	return version, kikiapp.MissionTransition(version - previous)
}

func (t *Turn) Bind(name string) (object, bool) {
	catalog := t.Catalog.Load()
	if catalog == nil {
		return nil, true
	}
	entry := catalog.Descriptor(name)
	return entry, entry != nil
}

func (t *Turn) CatalogTools(readOnly bool, grant WritePermit) []object {
	catalog := t.Catalog.Load()
	if catalog == nil {
		return []object{}
	}
	allowActions := grant.Granted && grant.Authority != nil && grant.Authority.Err() == nil
	return catalog.AvailableTools(readOnly || !allowActions)
}

func (t *Turn) Tools(followup, readFollowup bool, grant WritePermit) []object {
	if t.Baseline.Load() == nil || followup && (!readFollowup || !t.canOfferMoreReads()) {
		return []object{}
	}
	return t.CatalogTools(followup, grant)
}

func (t *Turn) AllowsFollowupRead() bool {
	return t.Catalog.Load() != nil
}

func (t *Turn) AllowsQualifiedTools() bool {
	snapshot := t.Baseline.Load()
	return snapshot != nil && snapshot.Usable()
}

func RetainsOutcome(name string) bool {
	switch name {
	case "execute_comm", "execute_checklist", "execute_jester", "start_mission_timer", "cancel_mission_timer":
		return true
	}
	return false
}

var ErrContextChanged = errors.New("DCS turn context changed")

func outcome(result, reason string) object {
	return object{"outcome": result, "reason": reason}
}

const readLimit = 3

type turnRead struct {
	result, delivered object
	deadline          time.Time
	name, arguments   string
	observation       *Observation
}

func (t *Turn) Invoke(ctx context.Context, readJSON Reader, timeout time.Duration, permit WritePermit, call Invocation) object {
	if catalog := t.Catalog.Load(); catalog != nil && catalog.Descriptor(call.Name) == nil {
		return outcome("rejected", "unsupported_tool")
	}
	if !call.ReadOnly {
		ctx, cancel := context.WithTimeout(ctx, timeout)
		defer cancel()
		return t.invokeUncached(ctx, readJSON, permit, call, nil)
	}
	t.reads.Lock()
	defer t.reads.Unlock()
	if read, ok := t.readResults[call.ID]; ok {
		if !read.matches(call) {
			return outcome("rejected", "invalid_arguments")
		}
		return read.result
	}
	if len(t.readResults) >= readLimit {
		return outcome("rejected", "read_budget_exceeded")
	}
	if t.readResults == nil {
		t.readResults = make(map[string]turnRead, readLimit)
	}
	deadline := time.Now().Add(timeout)
	ctx, cancel := context.WithDeadline(ctx, deadline)
	defer cancel()
	read := turnRead{deadline: deadline, name: call.Name, arguments: normalizedArguments(call.Arguments)}
	read.result = t.invokeUncached(ctx, readJSON, permit, call, &read.observation)
	t.readResults[call.ID] = read
	return read.result
}

func (r turnRead) matches(call Invocation) bool {
	return r.name == call.Name && r.arguments == normalizedArguments(call.Arguments)
}

func normalizedArguments(raw string) string {
	var arguments any
	if json.Unmarshal([]byte(raw), &arguments) == nil {
		if normalized, err := json.Marshal(arguments); err == nil {
			return string(normalized)
		}
	}
	return raw
}

func (t *Turn) HasRead(call Invocation) bool {
	if !call.ReadOnly {
		return false
	}
	t.reads.Lock()
	defer t.reads.Unlock()
	_, known := t.readResults[call.ID]
	return known
}

func (t *Turn) canOfferMoreReads() bool {
	t.reads.Lock()
	defer t.reads.Unlock()
	return len(t.readResults) < readLimit
}

func (t *Turn) invokeUncached(ctx context.Context, read Reader, permit WritePermit, call Invocation, observation **Observation) object {
	var args object
	if json.Unmarshal([]byte(call.Arguments), &args) != nil || args == nil {
		return outcome("rejected", "invalid_arguments")
	}
	baseline := t.Baseline.Load()
	if baseline == nil || !baseline.Usable() {
		return outcome("unavailable", "core_context_unavailable")
	}
	if t.Catalog.Load() == nil {
		return outcome("unavailable", "core_catalog_unavailable")
	}
	return t.Call(ctx, read, permit, call, args, *baseline, observation)
}

func (t *Turn) CurrentResult(ctx context.Context, readJSON Reader, call Invocation, result object) object {
	if !call.ReadOnly {
		return result
	}
	t.reads.Lock()
	defer t.reads.Unlock()
	read, counted := t.readResults[call.ID]
	if !counted || !read.matches(call) {
		return result
	}
	if read.delivered != nil {
		return read.delivered
	}
	ctx, cancel := context.WithDeadline(ctx, read.deadline)
	defer cancel()
	read.delivered = t.QualifyResult(ctx, readJSON, result, read.observation)
	t.readResults[call.ID] = read
	return read.delivered
}

func (t *Turn) QualifyResult(ctx context.Context, read Reader, result object, pending *Observation) object {
	if pending == nil {
		return result
	}
	if t.Baseline.Load() == nil {
		return outcome("unavailable", "observation_withdrawn")
	}
	current, err := ReadSnapshot(ctx, read)
	if err != nil {
		if t.Observed.Load() != nil {
			return outcome("unavailable", "observation_withdrawn")
		}
		return outcome("unavailable", "core_observation_unavailable")
	}
	if t.Baseline.Load() == nil {
		return outcome("unavailable", "observation_withdrawn")
	}
	if !pending.Proof.Binding.Matches(current.Binding) || current.Lifecycle.Status != "active" {
		return outcome("unavailable", "context_changed")
	}
	if !pending.Matches(current) || !t.matchesObservations(current) {
		return outcome("unavailable", "observation_withdrawn")
	}
	t.rememberObservation(pending)
	// Publish the proof before checking the turn again. A context update
	// racing with publication either sees the proof or clears the baseline.
	if t.Baseline.Load() == nil {
		return outcome("unavailable", "observation_withdrawn")
	}
	return result
}

// Validate the captured authority without adopting a replacement at the
// provider writer boundary.
func (t *Turn) Verify(ctx context.Context, read Reader, observe func(*Snapshot)) (*Snapshot, error) {
	baseline := t.Baseline.Load()
	if baseline == nil {
		return nil, nil
	}
	ctx, cancel := context.WithTimeout(ctx, time.Second)
	defer cancel()
	current, err := ReadSnapshot(ctx, read)
	if err != nil || !current.Valid() {
		return nil, nil
	}
	if !current.Usable() || !baseline.Binding.Matches(current.Binding) {
		if observe != nil {
			observe(&current)
		}
		if t.Observed.Load() != nil {
			return &current, ErrContextChanged
		}
		t.Baseline.CompareAndSwap(baseline, nil)
		return nil, nil
	}
	if t.Catalog.Load() == nil {
		if err := t.LoadCatalog(ctx, read, current); err != nil {
			return nil, nil
		}
	}
	return &current, nil
}
