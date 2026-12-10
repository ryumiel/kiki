// Package corewire defines Core transport data and the port consumed by Rio.
// Integration policy implements the port.
package corewire

import (
	"context"
	"time"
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

func ReadSnapshot(ctx context.Context, read Reader) (Snapshot, error) {
	var result Snapshot
	err := read(ctx, "/v1/context/snapshot", nil, 65536, &result)
	return result, err
}

// Turn exposes the admitted scope and operations that can affect the provider
// transaction. Core policy owns the catalog, validation and result projection.
type Turn interface {
	Admit(baseline, current *Snapshot) bool
	BaselineSnapshot() *Snapshot
	WithdrawBaseline()
	CurrentObservation() *Observation
	LoadCatalog(context.Context, Reader, Snapshot) error
	Instructions(prompts, routing object, actions bool) string
	ContextUpdate(version, previous uint64) (uint64, string)
	Bind(name string) (object, bool)
	Tools(followup, readFollowup bool, grant WritePermit) []object
	AllowsFollowupRead() bool
	AllowsQualifiedTools() bool
	Invoke(context.Context, Reader, time.Duration, WritePermit, Invocation) object
	CurrentResult(context.Context, Reader, Invocation, object) object
	HasRead(Invocation) bool
	RetainsOutcome(name string) bool
	Verify(context.Context, Reader, func(*Snapshot)) (*Snapshot, error)
	ObservationCurrent(context.Context, Reader) bool
}
