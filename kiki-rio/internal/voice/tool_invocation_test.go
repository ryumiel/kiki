package voice

import "testing"

func TestScopedInvocationBudgetAndSettlement(t *testing.T) {
	read := &publishedTool{descriptor: object{"readOnly": true}}
	action := &publishedTool{descriptor: object{"readOnly": false}}
	turn := &dcsTurn{catalog: &publicationTurn{byName: map[string]*publishedTool{"read": read, "action": action}}}
	var tools toolInvocations
	first := &dcsToolCall{Name: "action", publicationTool: action}
	if !tools.admit(first, turn.allowsFollowupRead, true) || !tools.waitingForAudio() || tools.settle(first) {
		t.Fatal("action must wait for playback")
	}
	call, clock := tools.drainAudio()
	if call != first || clock != "" || !tools.settle(first) || tools.settle(first) {
		t.Fatal("first action did not settle exactly once")
	}
	if tools.admit(first, turn.allowsFollowupRead, false) {
		t.Fatal("follow-up action admitted")
	}
	for i := 1; i < maxOwnedReadProposals; i++ {
		next := &dcsToolCall{Name: "read", publicationTool: read}
		if !tools.admit(next, turn.allowsFollowupRead, false) || tools.settle(first) || !tools.settle(next) {
			t.Fatalf("read %d lost correlation with its own result", i)
		}
	}
	if tools.admit(&dcsToolCall{Name: "read", publicationTool: read}, turn.allowsFollowupRead, false) {
		t.Fatal("read admitted beyond budget")
	}
}

func TestRetirementDiscardsDeferredToolsAndPrograms(t *testing.T) {
	call := &dcsToolCall{CallID: "tool"}
	for _, clock := range []bool{false, true} {
		g := &generation{}
		g.program.offerPrograms([]capabilitySelection{{}}, nil)
		if !g.program.propose(&savedProgramProposal{}) {
			t.Fatal("missing program proposal")
		}
		if clock {
			if !g.tools.queueClock("clock") {
				t.Fatal("clock admission")
			}
		} else if !g.tools.admit(call, nil, true) {
			t.Fatal("scoped admission")
		}
		g.retire()
		if g.program.pending() || g.tools.waitingForAudio() || g.tools.settle(call) ||
			g.tools.admit(call, nil, false) || g.tools.startClock("clock") {
			t.Fatal("retired generation retained pending work or admitted another call")
		}
	}
}

func TestPublishedReadRetiredWhileAwaitingPilot(t *testing.T) {
	var tools toolInvocations
	call := &dcsToolCall{CallID: "device"}
	tools.admit(call, nil, false)
	tools.waitForPilot()
	if tools.settle(call) {
		t.Fatal("undispatched device read accepted a result")
	}
	tools.retire()
	if tools.resumeAfterPilot() != nil || tools.settle(call) {
		t.Fatal("retirement left the device read resumable")
	}
}

func TestReplacementSettlesOnlyItsOwnTool(t *testing.T) {
	p := &voiceAttachment{attachment: &attachment{ready: true}, epoch: &deliveryEpoch{}}
	op := &voiceOperation{writes: make(chan providerAction, 4)}
	old := &generation{token: 1, dcs: &dcsTurn{}, origin: p, epoch: p.epoch}
	current := &generation{token: 2, dcs: &dcsTurn{}, origin: p, epoch: p.epoch}
	s := &voiceService{current: p, operation: op, generation: current, pendingOutcomes: 2}
	oldCall, currentCall := &dcsToolCall{CallID: "same"}, &dcsToolCall{CallID: "same"}
	old.tools.admit(oldCall, nil, false)
	old.retire()
	current.tools.admit(currentCall, nil, false)
	result := func(g *generation, call *dcsToolCall) {
		s.onDCSToolResult(dcsToolResult{operation: op, generation: g, call: call, reserved: true})
	}
	result(current, oldCall)
	result(old, oldCall)
	result(old, oldCall)
	if len(op.writes) != 0 || s.pendingOutcomes != 1 {
		t.Fatal("late result consumed replacement or resumed old response")
	}
	result(current, currentCall)
	result(current, currentCall)
	if len(op.writes) != 1 || s.pendingOutcomes != 0 {
		t.Fatal("replacement did not settle exactly once")
	}
	if action := <-op.writes; action.turn != current.token || action.tool != currentCall || action.dcsResultSequence != 1 {
		t.Fatalf("wrong continuation: %+v", action.providerActionID)
	}
}
