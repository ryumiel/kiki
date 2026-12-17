// Package runloop owns request transitions on the Rio session event loop.
package runloop

import (
	"sync"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
)

const MaxOwnedReadProposals = 8

// Request is allocated at admission. Its address distinguishes even two
// requests with identical external IDs. Only the event loop reads scope.
// Writers share the short cancellation boundary, never transport I/O.
type Request struct {
	scope    Scope
	mu       sync.Mutex
	canceled bool
	done     chan struct{}
}

func Start(scope Scope) *Request { return &Request{scope: scope, done: make(chan struct{})} }

func (r *Request) Cancel() {
	if r == nil {
		return
	}
	r.mu.Lock()
	if !r.canceled && r.done != nil {
		close(r.done)
	}
	r.canceled = true
	r.mu.Unlock()
}

// Claim orders a single adapter's queued-to-writing transition against
// cancellation. Infrastructure messages without a request retain their own gate.
func (r *Request) Claim(transition func() bool) bool {
	if r == nil {
		return transition()
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	return !r.canceled && transition()
}

func (r *Request) Live() bool {
	return r.Claim(func() bool { return true })
}

func (r *Request) Current(current *Request, scope Scope) bool {
	return r != nil && r == current && r.scope == scope && r.Live()
}
func (r *Request) Conversation() string {
	if r == nil {
		return ""
	}
	return r.scope.Conversation
}

// Tools tracks one generation's work. Ending the generation leaves the
// owning request available for detached receipts and original settlement.
type Tools struct {
	calls.Progress
	Owner            *Request
	Generation       uint64
	retired          bool
	delivery         *Delivery
	memory           *calls.Call
	memoryWork       *Delivery
	memoryAfterAudio *calls.Call
	clockAfterAudio  *calls.Call
	clockUsed        bool
	activeClock      *calls.Call
}

func (t *Tools) Admit(call *calls.Call, allowFollowup func(*calls.Call) bool, afterAudio bool) bool {
	return t.Available() && t.Progress.Admit(MaxOwnedReadProposals, call, allowFollowup, afterAudio)
}

func (t *Tools) Available() bool {
	return t.Owner.Live() && !t.pending()
}

func (t *Tools) pending() bool {
	return !(t.Progress.Available() && t.memory == nil && t.activeClock == nil && t.clockAfterAudio == nil && t.memoryAfterAudio == nil)
}

func (t *Tools) WaitingForAudio() bool {
	return t.memoryAfterAudio != nil || t.Progress.WaitingForAudio() || t.clockAfterAudio != nil
}

func (t *Tools) QueueClock(call *calls.Call) bool {
	if call == nil || call.CallID == "" || t.clockUsed || !t.Available() {
		return false
	}
	t.clockAfterAudio = call
	return true
}

func (t *Tools) StartClock(call *calls.Call) bool {
	if call == nil || call.CallID == "" || t.clockUsed || !t.Available() {
		return false
	}
	t.clockUsed, t.activeClock = true, call
	return true
}

func (t *Tools) SettleClock(call *calls.Call) bool {
	if call == nil || call.CallID == "" || call != t.activeClock {
		return false
	}
	t.activeClock = nil
	return true
}

func (t *Tools) DrainAudio() (*calls.Call, *calls.Call, *calls.Call) {
	memory := t.memoryAfterAudio
	t.memoryAfterAudio = nil
	clock := t.clockAfterAudio
	t.clockAfterAudio = nil
	return t.Progress.DrainAudio(), clock, memory
}

// BindDelivery runs on the owner before releasing the ordered writer.
// Even when a preceding write already started, cancellation must prevent
// the next effect in that sequence.
func (t *Tools) BindDelivery(scope Scope, d *Delivery) bool {
	if t.retired || !t.Owner.Current(t.Owner, scope) || d == nil || d == t.delivery || !d.Bind(t.Owner) {
		return false
	}
	t.cancelDelivery()
	t.delivery = d
	return true
}

// ScopeChanged reports pending work whose response can no longer arrive.
// A primary write already claimed still owns its response and receipt.
func (t *Tools) ScopeChanged(scope Scope) bool {
	if t.retired || t.Owner == nil || t.Owner.scope == scope {
		return false
	}
	pending := t.pending()
	if t.delivery != nil {
		pending = t.delivery.Cancel() || pending
		t.delivery = nil
	}
	return pending
}

// SelectedActivity allows a successful synchronous selection to report
// its own change. No other part of the request identity can change.
func (t *Tools) SelectedActivity(revision uint64) {
	if t.Owner != nil {
		t.Owner.scope.Activity = revision
	}
}

func (t *Tools) cancelDelivery() {
	if t.delivery != nil {
		t.delivery.Cancel()
		t.delivery = nil
	}
}

func (t *Tools) Retire() {
	t.cancelDelivery()
	t.Progress.Retire()
	t.retired = true
	t.finishMemoryWork()
	t.memoryAfterAudio, t.clockAfterAudio, t.activeClock = nil, nil, nil
}

// Scope is captured from the conversation owner. A replacement request has
// its own identity even if every external identifier is reused.
type Scope struct {
	Operation, Conversation string
	Admission, Activity     uint64
}

func (t *Tools) Accepts(call *calls.Call, response string) bool {
	return !t.retired && t.Owner != nil && call != nil && call.Matches(t.Owner.scope.Operation, t.Generation, response)
}

func (t *Tools) ClockUsed() bool     { return t.clockUsed }
func (t *Tools) MemoryWaiting() bool { return t.memoryAfterAudio != nil }
func (t *Tools) QueueMemory(call *calls.Call) bool {
	if call == nil || !t.Available() {
		return false
	}
	t.memoryAfterAudio = call
	return true
}
func (t *Tools) StartMemory(call *calls.Call) bool {
	if call == nil || !t.Available() || t.Count() != 0 {
		return false
	}
	t.memory = call
	t.memoryWork = &Delivery{owner: t.Owner}
	return true
}

// MemoryWork is captured on the loop. Only the per-call permit crosses
// into the worker. Once claimed, storage owns completion of the operation.
func (t *Tools) MemoryWork() *Delivery { return t.memoryWork }
func (t *Tools) finishMemoryWork() {
	if t.memoryWork != nil {
		t.memoryWork.Cancel()
	}
	t.memory, t.memoryWork = nil, nil
}
func (t *Tools) MemoryPending() bool { return t.memory != nil }
func (t *Tools) SettleMemory(call *calls.Call) bool {
	if call == nil || t.memory != call {
		return false
	}
	t.finishMemoryWork()
	return true
}
