package voice

const maxOwnedReadProposals = 8

// toolInvocations belongs to one generation and is used only by the service
// event loop. A dispatched call can still settle its outcome after retirement.
type toolInvocations struct {
	count            uint8
	active           *dcsToolCall
	afterAudio       *dcsToolCall
	afterPilot       *dcsToolCall
	memoryAfterAudio *dcsToolCall
	clockAfterAudio  string
	clockUsed        bool
	activeClock      string
	retired          bool
}

func (t *toolInvocations) admit(call *dcsToolCall, allowFollowup func(*dcsToolCall) bool, afterAudio bool) bool {
	if call == nil || !t.available() ||
		t.count >= maxOwnedReadProposals || (t.count != 0 && (allowFollowup == nil || !allowFollowup(call))) {
		return false
	}
	t.count++
	if afterAudio {
		t.afterAudio = call
	} else {
		t.active = call
	}
	return true
}

func (t *toolInvocations) available() bool {
	return !t.retired && t.active == nil && t.afterPilot == nil && t.activeClock == "" && !t.waitingForAudio()
}

// A published device read waits for pilot transcription or the existing timeout
// before execution. Only dispatched calls are eligible for settlement.
func (t *toolInvocations) waitForPilot() {
	t.afterPilot, t.active = t.active, nil
}

func (t *toolInvocations) resumeAfterPilot() *dcsToolCall {
	t.active, t.afterPilot = t.afterPilot, nil
	return t.active
}

func (t *toolInvocations) waitingForAudio() bool {
	return t.memoryAfterAudio != nil || t.afterAudio != nil || t.clockAfterAudio != ""
}

func (t *toolInvocations) queueClock(id string) bool {
	if id == "" || t.clockUsed || !t.available() {
		return false
	}
	t.clockAfterAudio = id
	return true
}

func (t *toolInvocations) startClock(id string) bool {
	if id == "" || t.clockUsed || !t.available() {
		return false
	}
	t.clockUsed, t.activeClock = true, id
	return true
}

func (t *toolInvocations) settleClock(id string) bool {
	if id == "" || id != t.activeClock {
		return false
	}
	t.activeClock = ""
	return true
}

func (t *toolInvocations) drainAudio() (*dcsToolCall, string) {
	call, clock := t.afterAudio, t.clockAfterAudio
	t.afterAudio, t.clockAfterAudio = nil, ""
	if call != nil {
		t.active = call
	}
	return call, clock
}

func (t *toolInvocations) settle(call *dcsToolCall) bool {
	if call == nil || t.active != call {
		return false
	}
	t.active = nil
	return true
}

func (t *toolInvocations) retire() {
	t.retired = true
	t.memoryAfterAudio = nil
	t.afterAudio, t.afterPilot, t.clockAfterAudio, t.activeClock = nil, nil, "", ""
}
