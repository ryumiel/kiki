package voice

import (
	"context"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
)

const testLowFuelWarning = "PLT_WARN_LFUELLOW"

func floatRef(value float64) *float64 { return &value }
func stringRef(value string) *string  { return &value }

func TestConditionalETAAlertUsesUpdatesAndRespectsCancellation(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op}
	op.fixtureApplication()
	binding := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	observation := coremodule.ConditionalObservation{Binding: binding, CurrentDestinationID: stringRef("waypoint-1"), Destinations: []coremodule.ConditionalDestination{{ID: "waypoint-1", ETASeconds: floatRef(450)}}}
	op.fixtureApplication().Pilot.ObserveCondition(observation, op.fixtureApplication())
	result := s.handleConditionalAlert(op, "set_condition_alert", object{"kind": "eta", "threshold": 300.0})
	id, ok := result["alert_id"].(string)
	if result["result"] != "ok" || !ok || len(op.pendingTimerSpeech) != 0 {
		t.Fatalf("register: %v", result)
	}
	observation.Destinations[0].ETASeconds = floatRef(500)
	op.fixtureApplication().Pilot.ObserveCondition(observation, op.fixtureApplication())
	observation.Destinations[0].ETASeconds = floatRef(299)
	op.fixtureApplication().Pilot.ObserveCondition(observation, op.fixtureApplication())
	op.fixtureApplication().Pilot.ObserveCondition(observation, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatalf("expected one threshold crossing: %+v", op.pendingTimerSpeech)
	}
	if got := s.handleConditionalAlert(op, "cancel_condition_alert", object{"alert_id": id}); got["result"] != "ok" || len(op.pendingTimerSpeech) != 0 {
		t.Fatalf("cancel queued announcement: %v, %v", got, op.pendingTimerSpeech)
	}
	result = s.handleConditionalAlert(op, "set_condition_alert", object{"kind": "eta", "threshold": 300.0})
	id = result["alert_id"].(string)
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatal("already met condition was not announced")
	}
	observation.Destinations = append(observation.Destinations, coremodule.ConditionalDestination{ID: "waypoint-2"})
	op.fixtureApplication().Pilot.ObserveCondition(observation, op.fixtureApplication())
	result = s.handleConditionalAlert(op, "set_condition_alert", object{"kind": "eta", "destination_id": "waypoint-2", "threshold": 300.0, "alert_id": id})
	if result["result"] != "ok" || len(op.pendingTimerSpeech) != 0 {
		t.Fatalf("replace alert: %v", result)
	}
	observation.Destinations = []coremodule.ConditionalDestination{{ID: "waypoint-1", ETASeconds: floatRef(1)}}
	op.fixtureApplication().Pilot.ObserveCondition(observation, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 0 {
		t.Fatal("old target triggered after retarget")
	}
	observation.Destinations = []coremodule.ConditionalDestination{{ID: "waypoint-2", ETASeconds: floatRef(1)}}
	op.fixtureApplication().Pilot.ObserveCondition(observation, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatal("new target did not trigger")
	}
	op.fixtureApplication().Pilot.ObserveCondition(coremodule.ConditionalObservation{Unavailable: true}, op.fixtureApplication())
	if len(op.fixtureApplication().Pilot.ConditionalAlerts) != 1 {
		t.Fatal("temporary loss discarded alert")
	}
	observation.Binding.Sequence++
	op.fixtureApplication().Pilot.ObserveCondition(observation, op.fixtureApplication())
	if len(op.fixtureApplication().Pilot.ConditionalAlerts) != 0 || len(op.pendingTimerSpeech) != 0 {
		t.Fatal("old mission retained alert or speech")
	}
}

func TestConditionalWarningBaselineAndRecurrence(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op}
	op.fixtureApplication()
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := coremodule.ConditionalObservation{Binding: b, WarningStates: map[string]bool{"gear": true, "fuel": false}}
	op.fixtureApplication().Pilot.ObserveCondition(o, op.fixtureApplication())
	result := s.handleConditionalAlert(op, "set_condition_alert", object{"kind": "warning"})
	if result["result"] != "ok" {
		t.Fatal(result)
	}
	op.fixtureApplication().Pilot.ObserveCondition(o, op.fixtureApplication())
	o.WarningStates = nil
	op.fixtureApplication().Pilot.ObserveCondition(o, op.fixtureApplication())
	o.WarningStates = map[string]bool{"gear": true, "fuel": true}
	op.fixtureApplication().Pilot.ObserveCondition(o, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatal("new warning not reported exactly once")
	}
	op.fixtureApplication().Pilot.ObserveCondition(o, op.fixtureApplication())
	o.WarningStates = map[string]bool{"gear": false, "fuel": true}
	op.fixtureApplication().Pilot.ObserveCondition(o, op.fixtureApplication())
	o.WarningStates = map[string]bool{"gear": true, "fuel": true}
	op.fixtureApplication().Pilot.ObserveCondition(o, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 2 {
		t.Fatal("warning recurrence not reported")
	}
}

func TestConditionalWarningContextAndActivityEnd(t *testing.T) {
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	op := &voiceOperation{ctx: ctx, provider: &realtimeProvider{}, writes: make(chan providerAction, 2)}
	p := &voiceAttachment{attachment: &attachment{ready: true}}
	s := &voiceService{operation: op, current: p}
	op.fixtureApplication()
	s.activities.selection = activitySelection{ID: reservedCoreActivity,
		Core: activityCoreBinding{logicalID: "core", enrollment: make(chan struct{})}}
	binding := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	observation := coremodule.ConditionalObservation{Binding: binding}
	op.fixtureApplication().Pilot.ObserveCondition(observation, op.fixtureApplication())
	registration := s.handleConditionalAlert(op, "set_condition_alert", object{"kind": "warning"})
	id, ok := registration["alert_id"].(string)
	if registration["result"] != "ok" || !ok {
		t.Fatal(registration)
	}
	observation.WarningStates = map[string]bool{testLowFuelWarning: false}
	op.fixtureApplication().Pilot.ObserveCondition(observation, op.fixtureApplication())
	s.advanceTimerSpeech()
	if active, known := op.fixtureApplication().Pilot.ConditionalAlerts[id].KnownWarnings[testLowFuelWarning]; !known || active {
		t.Fatal("the baseline did not record the inactive warning")
	}
	if len(op.writes) != 0 || len(op.pendingTimerSpeech) != 0 || s.generation != nil {
		t.Fatal("the baseline generated output")
	}

	s.input = &inputLease{}
	observation.WarningStates = map[string]bool{testLowFuelWarning: true}
	op.fixtureApplication().Pilot.ObserveCondition(observation, op.fixtureApplication())
	op.fixtureApplication().Pilot.ObserveCondition(observation, op.fixtureApplication())
	s.advanceTimerSpeech()
	if len(op.writes) != 0 || len(op.pendingTimerSpeech) != 1 {
		t.Fatalf("expected one deferred announcement: %v", op.pendingTimerSpeech)
	}
	queued := op.pendingTimerSpeech[0]
	if queued.operation != op || queued.timerID != id || queued.kind != "condition" || queued.reminder != "New warning: "+testLowFuelWarning+"." {
		t.Fatalf("wrong alert attribution: %+v", queued)
	}
	if result := s.applyActivity(p, object{"op": "end", "activity": "dcs"}); result != "ok" {
		t.Fatal(result)
	}
	s.input = nil
	s.advanceTimerSpeech()
	if len(op.writes) != 0 || len(op.pendingTimerSpeech) != 0 || len(op.fixtureApplication().Pilot.ConditionalAlerts) != 0 {
		t.Fatal("activity end retained warning authority or output")
	}
}

func TestConditionalDestinationIdentityAndGating(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op}
	op.fixtureApplication()
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := coremodule.ConditionalObservation{Binding: b, Destinations: []coremodule.ConditionalDestination{
		{ID: "a", Label: "Home"}, {ID: "b", Label: "Home"}, {ID: "c", Label: "FIELD"},
	}}
	op.fixtureApplication().Pilot.ObserveCondition(o, op.fixtureApplication())
	ambiguous := s.handleConditionalAlert(op, "set_condition_alert", object{"kind": "eta", "destination_id": "Home", "threshold": 300.0})
	if ambiguous["result"] != "ambiguous_destination" || len(ambiguous["alternatives"].([]object)) != 2 {
		t.Fatal(ambiguous)
	}
	known := s.handleConditionalAlert(op, "set_condition_alert", object{"kind": "eta", "destination_id": "field", "threshold": 300.0})
	id, ok := known["alert_id"].(string)
	if known["result"] != "ok" || !ok {
		t.Fatalf("known destination without ETA must register: %v", known)
	}
	unknown := s.handleConditionalAlert(op, "set_condition_alert", object{"kind": "eta", "destination_id": "unknown", "threshold": 300.0, "alert_id": id})
	if unknown["result"] != "unknown_destination" || op.fixtureApplication().Pilot.ConditionalAlerts[id].Destination != "c" {
		t.Fatalf("failed replacement changed existing alert: %v", unknown)
	}
	o.Destinations[2].ETASeconds = floatRef(200)
	op.fixtureApplication().Pilot.ObserveCondition(o, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatal("destination did not trigger when ETA became available")
	}
	if (&dcsTurn{commonOnly: true}).offersConditionAlerts() || (&dcsTurn{catalog: &publicationTurn{generalActivity: true}}).offersConditionAlerts() {
		t.Fatal("general conversation must not advertise DCS conditional tools")
	}
	if (&dcsTurn{catalog: &publicationTurn{contextAvailable: true}}).offersConditionAlerts() {
		t.Fatal("context availability alone must not authorize condition tools")
	}
}
func TestWarningPartialSamplesDoNotImplyClearOrNewInitialState(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op}
	op.fixtureApplication()
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := coremodule.ConditionalObservation{Binding: b, WarningStates: map[string]bool{"gear": true, "fuel": false}}
	op.fixtureApplication().Pilot.ObserveCondition(o, op.fixtureApplication())
	s.handleConditionalAlert(op, "set_condition_alert", object{"kind": "warning"})
	o.WarningStates = map[string]bool{"fuel": false}
	op.fixtureApplication().Pilot.ObserveCondition(o, op.fixtureApplication())
	o.WarningStates = map[string]bool{"gear": true, "fuel": true, "hydraulic": true}
	op.fixtureApplication().Pilot.ObserveCondition(o, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 1 || op.pendingTimerSpeech[0].reminder != "New warning: fuel." {
		t.Fatalf("partial observation invented transition: %v", op.pendingTimerSpeech)
	}
	o.WarningStates = map[string]bool{"gear": false}
	op.fixtureApplication().Pilot.ObserveCondition(o, op.fixtureApplication())
	o.WarningStates = map[string]bool{"gear": true}
	op.fixtureApplication().Pilot.ObserveCondition(o, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 2 || !strings.Contains(op.pendingTimerSpeech[1].reminder, "gear") {
		t.Fatalf("real recurrence missed: %v", op.pendingTimerSpeech)
	}
}

func (s *voiceService) handleConditionalAlert(op *voiceOperation, name string, args object) object {
	if op == nil || s.operation != op || op.ctx.Err() != nil {
		return object{"result": "unavailable"}
	}
	return op.fixtureApplication().Pilot.HandleConditionalAlert(name, args, newConversationID, op.fixtureApplication())
}
