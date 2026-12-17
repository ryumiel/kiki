// Package runloop owns request transitions on the Rio session event loop.
package runloop

import "github.com/ryumiel/kiki/kiki-rio/internal/calls"

const MaxOwnedReadProposals = 8

// Request belongs to one generation and is used only by the service
// event loop. A dispatched call can still settle its outcome after retirement.
type Request struct {
	calls.Progress
	scope            Scope
	retired          bool
	delivery         *Delivery
	memory           *calls.Call
	memoryAfterAudio *calls.Call
	clockAfterAudio  *calls.Call
	clockUsed        bool
	activeClock      *calls.Call
}

func (t *Request) Admit(call *calls.Call, allowFollowup func(*calls.Call) bool, afterAudio bool) bool {
	return t.Available() && t.Progress.Admit(MaxOwnedReadProposals, call, allowFollowup, afterAudio)
}

func (t *Request) Available() bool {
	return t.Progress.Available() && t.memory == nil && t.activeClock == nil && t.clockAfterAudio == nil && t.memoryAfterAudio == nil
}

func (t *Request) WaitingForAudio() bool {
	return t.memoryAfterAudio != nil || t.Progress.WaitingForAudio() || t.clockAfterAudio != nil
}

func (t *Request) QueueClock(call *calls.Call) bool {
	if call == nil || call.CallID == "" || t.clockUsed || !t.Available() {
		return false
	}
	t.clockAfterAudio = call
	return true
}

func (t *Request) StartClock(call *calls.Call) bool {
	if call == nil || call.CallID == "" || t.clockUsed || !t.Available() {
		return false
	}
	t.clockUsed, t.activeClock = true, call
	return true
}

func (t *Request) SettleClock(call *calls.Call) bool {
	if call == nil || call.CallID == "" || call != t.activeClock {
		return false
	}
	t.activeClock = nil
	return true
}

func (t *Request) DrainAudio() (*calls.Call, *calls.Call, *calls.Call) {
	memory := t.memoryAfterAudio
	t.memoryAfterAudio = nil
	clock := t.clockAfterAudio
	t.clockAfterAudio = nil
	return t.Progress.DrainAudio(), clock, memory
}

// BindResult runs on the owner before releasing the ordered writer.
// Even when a preceding write already started, cancellation must prevent
// the next effect in that sequence.
func (t *Request) BindResult(scope Scope, d *Delivery) bool {
	if t.retired || t.scope != scope || d == nil || d == t.delivery {
		return false
	}
	t.cancelDelivery()
	t.delivery = d
	return true
}

// ScopeChanged reports pending work whose response can no longer arrive.
// A primary write already claimed still owns its response and receipt.
func (t *Request) ScopeChanged(scope Scope) bool {
	if t.retired || t.scope == scope {
		return false
	}
	pending := !t.Available()
	if t.delivery != nil {
		pending = t.delivery.Cancel() || pending
		t.delivery = nil
	}
	return pending
}

// SelectedActivity allows a successful synchronous selection to report
// its own change. No other part of the request identity can change.
func (t *Request) SelectedActivity(revision uint64) {
	t.scope.Activity = revision
}

func (t *Request) cancelDelivery() {
	if t.delivery != nil {
		t.delivery.Cancel()
		t.delivery = nil
	}
}

func (t *Request) Retire() {
	t.cancelDelivery()
	t.Progress.Retire()
	t.retired = true
	t.memory = nil
	t.memoryAfterAudio, t.clockAfterAudio, t.activeClock = nil, nil, nil
}

// Scope is captured from the conversation owner. A replacement request has
// its own identity even if every external identifier is reused.
type Scope struct {
	Operation, Conversation string
	Generation, Activity    uint64
}

func Start(scope Scope) Request { return Request{scope: scope} }

// Conversation remains the original publication target after retirement.
func (t *Request) Conversation() string { return t.scope.Conversation }

func (t *Request) Current(current *Request, scope Scope) bool {
	return t == current && !t.retired && t.scope == scope
}

func (t *Request) Accepts(call *calls.Call, response string) bool {
	return !t.retired && call != nil && call.Matches(t.scope.Operation, t.scope.Generation, response)
}

func (t *Request) ClockUsed() bool     { return t.clockUsed }
func (t *Request) MemoryWaiting() bool { return t.memoryAfterAudio != nil }
func (t *Request) QueueMemory(call *calls.Call) bool {
	if call == nil || !t.Available() {
		return false
	}
	t.memoryAfterAudio = call
	return true
}
func (t *Request) StartMemory(call *calls.Call) bool {
	if call == nil || !t.Available() || t.Count() != 0 {
		return false
	}
	t.memory = call
	return true
}
func (t *Request) MemoryPending() bool { return t.memory != nil }
func (t *Request) SettleMemory(call *calls.Call) bool {
	if call == nil || t.memory != call {
		return false
	}
	t.memory = nil
	return true
}
