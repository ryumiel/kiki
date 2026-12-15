package voice

import "github.com/ryumiel/kiki/kiki-rio/internal/calls"

const maxOwnedReadProposals = 8

// toolInvocations belongs to one generation and is used only by the service
// event loop. A dispatched call can still settle its outcome after retirement.
type toolInvocations struct {
	calls.Progress
	memoryAfterAudio *calls.Call
	clockAfterAudio  *calls.Call
	clockUsed        bool
	activeClock      *calls.Call
}

func (t *toolInvocations) admit(call *calls.Call, allowFollowup func(*calls.Call) bool, afterAudio bool) bool {
	return t.available() && t.Admit(maxOwnedReadProposals, call, allowFollowup, afterAudio)
}

func (t *toolInvocations) available() bool {
	return t.Available() && t.activeClock == nil && t.clockAfterAudio == nil && t.memoryAfterAudio == nil
}

func (t *toolInvocations) waitingForAudio() bool {
	return t.memoryAfterAudio != nil || t.WaitingForAudio() || t.clockAfterAudio != nil
}

func (t *toolInvocations) queueClock(call *calls.Call) bool {
	if call == nil || call.CallID == "" || t.clockUsed || !t.available() {
		return false
	}
	t.clockAfterAudio = call
	return true
}

func (t *toolInvocations) startClock(call *calls.Call) bool {
	if call == nil || call.CallID == "" || t.clockUsed || !t.available() {
		return false
	}
	t.clockUsed, t.activeClock = true, call
	return true
}

func (t *toolInvocations) settleClock(call *calls.Call) bool {
	if call == nil || call.CallID == "" || call != t.activeClock {
		return false
	}
	t.activeClock = nil
	return true
}

func (t *toolInvocations) drainAudio() (*calls.Call, *calls.Call) {
	clock := t.clockAfterAudio
	t.clockAfterAudio = nil
	return t.DrainAudio(), clock
}

func (t *toolInvocations) retire() {
	t.Retire()
	t.memoryAfterAudio, t.clockAfterAudio, t.activeClock = nil, nil, nil
}
