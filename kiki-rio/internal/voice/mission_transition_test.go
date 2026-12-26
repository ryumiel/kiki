package voice

import (
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
)

func TestPublishedTimerResultUsesTurnVersion(t *testing.T) {
	for _, name := range []string{"start_mission_timer", "alias"} {
		t.Run(name, func(t *testing.T) {
			call := &calls.Call{Name: name, Arguments: `{"duration_seconds":1,"reminder":"fuel"}`}
			turn := &dcsTurn{catalog: &publicationTurn{byName: map[string]*publishedTool{name: {descriptor: object{"id": "start_mission_timer"}}}}}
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

func TestWaitingPTTKeepsContextFromRequestUntilAdmission(t *testing.T) {
	op := &voiceOperation{writes: make(chan providerAction, 1)}
	p := &voiceAttachment{attachment: &attachment{ready: true, shared: true, hello: true, send: func(object) error { return nil }},
		capabilityEnrollment: capabilityEnrollment{device: [16]byte{1}, revoked: make(chan struct{})}}
	relay := &attachedCoreRelay{binding: activityCoreBinding{logicalID: "core", enrollment: p.capabilityEnrollment.revoked}, state: newCoreRelayState("core", nil), available: true, scope: "old", transition: 1}
	relay.state.publish("one", 0)
	p.coreRelay = relay
	s := &voiceService{operation: op, current: p, peers: map[*voiceAttachment]struct{}{p: {}}}
	s.activities.selection = activitySelection{ID: reservedCoreActivity, Core: relay.binding}
	p.session = &s.state
	p.admit = func(c command) bool { return s.admitInput(p, c) }
	op.fixtureApplication()
	c := command{data: object{"request_id": float64(6), "utterance_id": float64(2)}}
	oldFlight := relay.marker()
	op.interrupt.waiting = s.waitingInput(p, c, &outputCorrection{resolved: true})
	relay.scope = "new"
	relay.transition++
	s.advanceInterruption()
	if op.interrupt.waiting != nil || s.input == nil || s.input.sharedFlightStart == nil || *s.input.sharedFlightStart != *oldFlight {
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
	f.timers().evaluate(op, v, nil, nil)
	if len(op.pendingTimerSpeech) != 1 || op.pendingTimerSpeech[0].timerID != id {
		t.Fatal(op.pendingTimerSpeech)
	}
	v.Scope.Instance = "restarted"
	f.timers().evaluate(op, v, nil, nil)
	if _, ok := op.nextTimerSpeech(); ok {
		t.Fatal("unverified Core restart")
	}
	v.Scope.Instance = "core"
	v.Definition.Generation = "2"
	f.timers().evaluate(op, v, nil, nil)
	if len(op.missionTimers) != 0 || len(op.pendingTimerSpeech) != 0 {
		t.Fatal("old mission survived")
	}
}
