package voice

import (
	"context"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
)

func TestMissionTransitionPreservesConversationAndRetiresMissionTimers(t *testing.T) {
	mission := "Elvis54"
	old := &coreContext{Observation: "old", Binding: coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}}
	old.Lifecycle.Status = "active"
	next := &coreContext{Observation: "new", Binding: coreBinding{Instance: "core", Mission: &mission, Sequence: 2, Revision: 1}}
	next.Lifecycle.Status = "active"
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx, dcsLast: old, dcsCurrent: old, dcsConfirmed: old, application: &integrationOperation{Timers: coremodule.MissionTimers[*ApplicationCall]{Reminders: map[string]string{"mission-timer": "fuel"}}},
		pendingTimerSpeech: []timerExpired{{kind: "mission", timerID: "mission-timer"}, {kind: "real", timerID: "real-timer"}}}
	s := &voiceService{operation: op}
	op.fixtureApplication()

	s.updateDCSContext(op, nil)
	if s.operation != op || op.dcsMissionVersion != 0 {
		t.Fatal("a transport gap replaced the conversation or declared a mission change")
	}
	unknown := &coreContext{Observation: "unknown", Binding: coreBinding{Instance: "core", Sequence: 2}}
	unknown.Lifecycle.Status = "unknown"
	s.updateDCSContext(op, unknown)
	if op.dcsMissionVersion != 0 || op.fixtureApplication().Timers.Reminders["mission-timer"] != "fuel" {
		t.Fatal("unknown observation treated as a confirmed mission transition")
	}
	s.updateDCSContext(op, next)
	if s.operation != op || op.dcsCurrent != next || op.dcsMissionVersion != 1 {
		t.Fatal("mission replacement did not update the existing conversation")
	}
	if len(op.fixtureApplication().Timers.Reminders) != 0 || len(op.pendingTimerSpeech) != 1 || op.pendingTimerSpeech[0].kind != "real" {
		t.Fatal("mission timer survived or a real timer was removed")
	}
	turn := &dcsTurn{core: &fixtureDirectTurn{}, missionVersion: op.dcsMissionVersion}
	if !strings.Contains(turn.instructions(), "earlier missions as historical") {
		t.Fatal("turn lacks historical flight guidance")
	}
}

func TestSeatChangePreservesDirectCoreTimer(t *testing.T) {
	mission := "Elvis54"
	old := &coreContext{Observation: "old", Binding: coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}}
	old.Lifecycle.Status = "active"
	next := *old
	next.Binding.Revision = 2
	op := &voiceOperation{dcsLast: old, dcsCurrent: old, application: &integrationOperation{Timers: coremodule.MissionTimers[*ApplicationCall]{Reminders: map[string]string{"timer": "fuel"}}}}
	s := &voiceService{operation: op}
	op.fixtureApplication()
	s.updateDCSContext(op, &next)
	if op.dcsMissionVersion != 1 || op.fixtureApplication().Timers.Reminders["timer"] != "fuel" {
		t.Fatal("seat transition did not retain mission timers or update conversation context")
	}
}

func TestLateOldWriterCannotFenceReplacement(t *testing.T) {
	mission := "Elvis54"
	old := coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}
	next := &coreContext{Observation: "next", Binding: coreBinding{Instance: "core", Mission: &mission, Sequence: 2, Revision: 1}}
	next.Lifecycle.Status = "active"
	op := &voiceOperation{dcsLast: next, dcsCurrent: next}
	g := &generation{token: 7, origin: &voiceAttachment{}, dcs: &dcsTurn{ctx: context.Background()}}
	s := &voiceService{operation: op, generation: g}
	op.fixtureApplication()
	s.retireDCSWriterTurn(dcsWriterWithdrawal{operation: op, turn: 7, rejected: &old})
	if op.dcsCurrent != next || op.dcsFenced != nil {
		t.Fatal("late rejection of old flight fenced replacement flight")
	}
}

func TestLateOldCoreSnapshotCannotReplaceNewCore(t *testing.T) {
	mission := "Elvis54"
	old := &coreContext{Observation: "old", Binding: coreBinding{Instance: "core-a", Mission: &mission, Sequence: 1, Revision: 1}}
	old.Lifecycle.Status = "active"
	next := &coreContext{Observation: "new", Binding: coreBinding{Instance: "core-b", Mission: &mission, Sequence: 1, Revision: 1}}
	next.Lifecycle.Status = "active"
	op := &voiceOperation{dcsLast: old, dcsConfirmed: old, dcsCurrent: old}
	s := &voiceService{operation: op}
	op.fixtureApplication()
	s.updateDCSContext(op, next)
	s.updateDCSContext(op, old)
	if op.dcsCurrent != next || op.dcsMissionVersion != 1 {
		t.Fatal("late snapshot restored an already replaced Core")
	}
}

func TestTimerResultUsesTurnVersionForSharedAndDirect(t *testing.T) {
	for _, shared := range []bool{false, true} {
		t.Run(map[bool]string{false: "direct", true: "shared"}[shared], func(t *testing.T) {
			call := &calls.Call{Name: "start_mission_timer", Arguments: `{"duration_seconds":1,"reminder":"fuel"}`}
			turn := &dcsTurn{}
			if shared {
				call.Name = "alias"
				turn.catalog = &publicationTurn{byName: map[string]*publishedTool{"alias": {descriptor: object{"id": "start_mission_timer"}}}}
			}
			app := turn.applicationCall(call)
			op := &voiceOperation{dcsMissionVersion: 1, application: &integrationOperation{Timers: coremodule.MissionTimers[*ApplicationCall]{PendingStarts: map[*ApplicationCall]bool{app: true}}}}
			g := &generation{retired: true, dcs: turn, applicationCall: app, tools: retiredTools(call)}
			s := &voiceService{operation: op}
			op.fixtureApplication()
			s.onDCSToolResult(dcsToolResult{operation: op, generation: g, call: call, result: object{"outcome": "executed", "timer_id": "new"}})
			if op.fixtureApplication().Timers.Reminders["new"] != "fuel" {
				t.Fatal("current mission timer result was lost after seat transition")
			}
			op.fixtureApplication().Timers.PendingStarts[app] = true
			op.changeMission()
			oldTurn := &generation{retired: true, dcs: g.dcs, applicationCall: app, tools: retiredTools(call)}
			s.onDCSToolResult(dcsToolResult{operation: op, generation: oldTurn, call: call, result: object{"outcome": "executed", "timer_id": "old"}})
			if len(op.fixtureApplication().Timers.Reminders) != 0 {
				t.Fatal("old mission timer was restored after transition")
			}
		})
	}
}

func TestOldMissionTimerReceiptIsRetained(t *testing.T) {
	op := &voiceOperation{state: conversation{id: "operation"}}
	s := &voiceService{operation: op}
	op.fixtureApplication()
	call := &calls.Call{Name: "start_mission_timer", Arguments: `{"duration_seconds":60}`}
	s.settleDCSOutcome(dcsToolResult{operation: op, call: call, result: object{"trace_id": "trace", "outcome": "executed"}})
	if len(s.outcomes) != 1 || s.outcomes[0].wire["intent_id"] != "start_mission_timer" {
		t.Fatal("timer receipt was not retained")
	}
}

func TestContextChangeCancelsUnsentDispatchWithoutEndingConversation(t *testing.T) {
	mission := "Elvis54"
	old := &coreContext{Observation: "old", Binding: coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}}
	old.Lifecycle.Status = "active"
	next := &coreContext{Observation: "new", Binding: coreBinding{Instance: "core", Mission: &mission, Sequence: 2, Revision: 1}}
	next.Lifecycle.Status = "active"
	op := &voiceOperation{dcsLast: old, dcsConfirmed: old, dcsCurrent: old}
	p := &voiceAttachment{attachment: &attachment{}}
	turn := &dcsTurn{ctx: context.Background()}
	fixtureCoreTurn(turn).Baseline.Store(old)
	g := &generation{origin: p, dcs: turn}
	s := &voiceService{operation: op, current: p, generation: g}
	op.fixtureApplication()
	s.updateDCSContext(op, next)
	if s.operation != op || fixtureCoreTurn(turn).Baseline.Load() != nil || turn.dispatch.start() {
		t.Fatal("old flight still had unsent dispatch authority or lost its conversation")
	}
}

func TestDirectCaptureAcrossReplacementKeepsVoiceWithoutOldAuthority(t *testing.T) {
	core := newLifecycleFixture(t)
	f, p, op := lifecycleVoice(t, core.route, nil)
	requestTurn(p, op, 4, 1, false)
	pcm := testPCM(8, 13)
	sendInputFrame(p, op, 1, 0, pcm)
	core.selected.Store(1)
	endInput(p, op, 5, 1, len(pcm)/2)
	installed, _ := dcsCommit(f, pcm).(string)
	if !strings.Contains(installed, "Current cockpit context is unavailable") {
		t.Fatalf("old capture adopted a replacement flight: %s", installed)
	}
	f.provider(f.committed("pilot-across-transition"))
	p.reply(5)
	create := f.wsCommand("response.create")["response"].(object)
	if tools, _ := create["tools"].([]any); len(withoutRealTimerTools(tools)) != 0 {
		t.Fatalf("old capture acquired replacement flight tools: %v", tools)
	}
	finishDCSNoTool(f, p, op, create, "general-response-across-transition")
	create = dcsTestTurn(f, p, op, 6, 2, nil)
	if instructions := create["instructions"].(string); !strings.Contains(instructions, *core.replacement.Mission) {
		t.Fatalf("writer-detected replacement was not adopted for the next question: %s", instructions)
	}
	finishDCSNoTool(f, p, op, create, "replacement-question")
}

func TestWaitingPTTKeepsContextFromRequestUntilAdmission(t *testing.T) {
	mission := "Elvis54"
	old := &coreContext{Observation: "old", Binding: coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}}
	old.Lifecycle.Status = "active"
	next := &coreContext{Observation: "new", Binding: coreBinding{Instance: "core", Mission: &mission, Sequence: 2, Revision: 1}}
	next.Lifecycle.Status = "active"
	op := &voiceOperation{dcsCurrent: old, writes: make(chan providerAction, 1)}
	p := &voiceAttachment{attachment: &attachment{ready: true, send: func(object) error { return nil }}}
	s := &voiceService{operation: op, current: p}
	p.session = &s.state
	p.admit = func(c command) bool { return s.admitInput(p, c) }
	op.fixtureApplication()
	c := command{data: object{"request_id": float64(6), "utterance_id": float64(2)}}
	w := s.waitingInput(p, c, &outputCorrection{resolved: true})
	op.interrupt.waiting = w
	op.dcsCurrent = next
	s.advanceInterruption()
	if op.interrupt.waiting != nil || s.input == nil || s.input.dcsStart != old {
		t.Fatal("delayed PTT admission adopted the later flight")
	}

	// A captured lack of context must remain a lack of authority even when a
	// cockpit appears before the waiting request is admitted.
	op.dcsCurrent = nil
	w = s.waitingInput(p, c, &outputCorrection{resolved: true})
	op.interrupt.waiting = w
	op.dcsCurrent = next
	s.advanceInterruption()
	if op.interrupt.waiting != nil || s.input == nil || s.input.dcsStart != nil {
		t.Fatal("delayed PTT adopted a flight unavailable at request time")
	}

	p.shared = true
	oldFlight := relayAdmission{owner: &attachedCoreRelay{}, scope: "old", publication: 1}
	w.sharedFlightStart = &oldFlight
	op.interrupt.waiting = w
	s.advanceInterruption()
	if op.interrupt.waiting != nil || s.input == nil || s.input.sharedFlightStart == nil || *s.input.sharedFlightStart != oldFlight {
		t.Fatal("delayed shared PTT lost its captured flight")
	}
}

func TestSeatChangePreservesMissionTimer(t *testing.T) {
	f, id := registeredTimer(t)
	op := f.s.operation
	f.sample(t, 1500, nil)
	v, _ := f.r.world.Read(0)
	v.Definition.Player = "second seat"
	v.Scope.Publication++
	op.missionTimers.evaluate(op, v, nil, nil)
	if len(op.pendingTimerSpeech) != 1 || op.pendingTimerSpeech[0].timerID != id {
		t.Fatal(op.pendingTimerSpeech)
	}
	v.Scope.Instance = "restarted"
	op.missionTimers.evaluate(op, v, nil, nil)
	if _, ok := op.nextTimerSpeech(); ok {
		t.Fatal("unverified Core restart")
	}
	v.Scope.Instance = "core"
	v.Definition.Generation = "2"
	op.missionTimers.evaluate(op, v, nil, nil)
	if op.missionTimers != nil || len(op.pendingTimerSpeech) != 0 {
		t.Fatal("old mission survived")
	}
}
