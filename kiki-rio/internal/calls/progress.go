package calls

// Progress is owned by a single generation's event loop. A dispatched
// call can settle once after retirement. Deferred calls cannot.
type Progress struct {
	count                          uint8
	active, afterAudio, afterPilot *Call
	retired                        bool
}

func (t *Progress) Count() uint8          { return t.count }
func (t *Progress) Active() *Call         { return t.active }
func (t *Progress) AfterPilot() *Call     { return t.afterPilot }
func (t *Progress) WaitingForAudio() bool { return t.afterAudio != nil }

func (t *Progress) Admit(limit uint8, call *Call, allowFollowup func(*Call) bool, afterAudio bool) bool {
	if call == nil || !t.Available() ||
		t.count >= limit || (t.count != 0 && (allowFollowup == nil || !allowFollowup(call))) {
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

func (t *Progress) Available() bool {
	return !t.retired && t.active == nil && t.afterPilot == nil && t.afterAudio == nil
}

// A published device read waits for pilot transcription or the existing timeout
// before execution. Only dispatched calls are eligible for settlement.
func (t *Progress) WaitForPilot() {
	t.afterPilot, t.active = t.active, nil
}

func (t *Progress) ResumeAfterPilot() *Call {
	t.active, t.afterPilot = t.afterPilot, nil
	return t.active
}

func (t *Progress) DrainAudio() *Call {
	call := t.afterAudio
	t.afterAudio = nil
	if call != nil {
		t.active = call
	}
	return call
}

func (t *Progress) Settle(call *Call) bool {
	if call == nil || t.active != call {
		return false
	}
	t.active = nil
	return true
}

func (t *Progress) Retire() {
	t.retired = true
	t.afterAudio, t.afterPilot = nil, nil
}
