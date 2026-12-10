package voice

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
)

const testLowFuelWarning = "PLT_WARN_LFUELLOW"

func floatRef(value float64) *float64 { return &value }
func stringRef(value string) *string  { return &value }

func TestConditionalETAAlertUsesUpdatesAndRespectsCancellation(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op}
	op.fixtureApplication().store = s.noteStore
	binding := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	observation := coremodule.ConditionalObservation{Binding: binding, CurrentDestinationID: stringRef("waypoint-1"), Destinations: []coremodule.ConditionalDestination{{ID: "waypoint-1", ETASeconds: floatRef(450)}}}
	op.fixtureApplication().pilot.ObserveCondition(observation, op.fixtureApplication())
	result := s.handleConditionalAlert(op, "set_condition_alert", object{"kind": "eta", "threshold": 300.0})
	id, ok := result["alert_id"].(string)
	if result["result"] != "ok" || !ok || len(op.pendingTimerSpeech) != 0 {
		t.Fatalf("register: %v", result)
	}
	observation.Destinations[0].ETASeconds = floatRef(500)
	op.fixtureApplication().pilot.ObserveCondition(observation, op.fixtureApplication())
	observation.Destinations[0].ETASeconds = floatRef(299)
	op.fixtureApplication().pilot.ObserveCondition(observation, op.fixtureApplication())
	op.fixtureApplication().pilot.ObserveCondition(observation, op.fixtureApplication())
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
	op.fixtureApplication().pilot.ObserveCondition(observation, op.fixtureApplication())
	result = s.handleConditionalAlert(op, "set_condition_alert", object{"kind": "eta", "destination_id": "waypoint-2", "threshold": 300.0, "alert_id": id})
	if result["result"] != "ok" || len(op.pendingTimerSpeech) != 0 {
		t.Fatalf("replace alert: %v", result)
	}
	observation.Destinations = []coremodule.ConditionalDestination{{ID: "waypoint-1", ETASeconds: floatRef(1)}}
	op.fixtureApplication().pilot.ObserveCondition(observation, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 0 {
		t.Fatal("old target triggered after retarget")
	}
	observation.Destinations = []coremodule.ConditionalDestination{{ID: "waypoint-2", ETASeconds: floatRef(1)}}
	op.fixtureApplication().pilot.ObserveCondition(observation, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatal("new target did not trigger")
	}
	op.fixtureApplication().pilot.ObserveCondition(coremodule.ConditionalObservation{Unavailable: true}, op.fixtureApplication())
	if len(op.fixtureApplication().pilot.ConditionalAlerts) != 1 {
		t.Fatal("temporary loss discarded alert")
	}
	observation.Binding.Sequence++
	op.fixtureApplication().pilot.ObserveCondition(observation, op.fixtureApplication())
	if len(op.fixtureApplication().pilot.ConditionalAlerts) != 0 || len(op.pendingTimerSpeech) != 0 {
		t.Fatal("old mission retained alert or speech")
	}
}

func TestConditionalWarningBaselineAndRecurrence(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op}
	op.fixtureApplication().store = s.noteStore
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := coremodule.ConditionalObservation{Binding: b, WarningStates: map[string]bool{"gear": true, "fuel": false}}
	op.fixtureApplication().pilot.ObserveCondition(o, op.fixtureApplication())
	result := s.handleConditionalAlert(op, "set_condition_alert", object{"kind": "warning"})
	if result["result"] != "ok" {
		t.Fatal(result)
	}
	op.fixtureApplication().pilot.ObserveCondition(o, op.fixtureApplication())
	o.WarningStates = nil
	op.fixtureApplication().pilot.ObserveCondition(o, op.fixtureApplication())
	o.WarningStates = map[string]bool{"gear": true, "fuel": true}
	op.fixtureApplication().pilot.ObserveCondition(o, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatal("new warning not reported exactly once")
	}
	op.fixtureApplication().pilot.ObserveCondition(o, op.fixtureApplication())
	o.WarningStates = map[string]bool{"gear": false, "fuel": true}
	op.fixtureApplication().pilot.ObserveCondition(o, op.fixtureApplication())
	o.WarningStates = map[string]bool{"gear": true, "fuel": true}
	op.fixtureApplication().pilot.ObserveCondition(o, op.fixtureApplication())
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
	op.fixtureApplication().store = s.noteStore
	s.activities.selection.kind = activityDCS
	binding := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	observation := coremodule.ConditionalObservation{Binding: binding}
	op.fixtureApplication().pilot.ObserveCondition(observation, op.fixtureApplication())
	registration := s.handleConditionalAlert(op, "set_condition_alert", object{"kind": "warning"})
	id, ok := registration["alert_id"].(string)
	if registration["result"] != "ok" || !ok {
		t.Fatal(registration)
	}
	observation.WarningStates = map[string]bool{testLowFuelWarning: false}
	op.fixtureApplication().pilot.ObserveCondition(observation, op.fixtureApplication())
	s.advanceTimerSpeech()
	if active, known := op.fixtureApplication().pilot.ConditionalAlerts[id].KnownWarnings[testLowFuelWarning]; !known || active {
		t.Fatal("the baseline did not record the inactive warning")
	}
	if len(op.writes) != 0 || len(op.pendingTimerSpeech) != 0 || s.generation != nil {
		t.Fatal("the baseline generated output")
	}

	s.input = &inputLease{}
	observation.WarningStates = map[string]bool{testLowFuelWarning: true}
	op.fixtureApplication().pilot.ObserveCondition(observation, op.fixtureApplication())
	op.fixtureApplication().pilot.ObserveCondition(observation, op.fixtureApplication())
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
	if len(op.writes) != 0 || len(op.pendingTimerSpeech) != 0 || len(op.fixtureApplication().pilot.ConditionalAlerts) != 0 {
		t.Fatal("activity end retained warning authority or output")
	}
}

func TestConditionalDestinationIdentityAndGating(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op}
	op.fixtureApplication().store = s.noteStore
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := coremodule.ConditionalObservation{Binding: b, Destinations: []coremodule.ConditionalDestination{
		{ID: "a", Label: "Home"}, {ID: "b", Label: "Home"}, {ID: "c", Label: "FIELD"},
	}}
	op.fixtureApplication().pilot.ObserveCondition(o, op.fixtureApplication())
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
	if unknown["result"] != "unknown_destination" || op.fixtureApplication().pilot.ConditionalAlerts[id].Destination != "c" {
		t.Fatalf("failed replacement changed existing alert: %v", unknown)
	}
	o.Destinations[2].ETASeconds = floatRef(200)
	op.fixtureApplication().pilot.ObserveCondition(o, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatal("destination did not trigger when ETA became available")
	}
	if (&dcsTurn{commonOnly: true}).offersConditionAlerts() || (&dcsTurn{catalog: &publicationTurn{generalActivity: true}}).offersConditionAlerts() {
		t.Fatal("general conversation must not advertise DCS conditional tools")
	}
	if !(&dcsTurn{catalog: &publicationTurn{mission: true}}).offersConditionAlerts() {
		t.Fatal("shared DCS must advertise conditional tools")
	}
}
func TestConditionalAlertVoicePath(t *testing.T) {
	for _, provider := range []string{"openai", "grok"} {
		t.Run(provider, func(t *testing.T) { checkConditionalAlertVoicePath(t, provider, "eta") })
	}
	t.Run("warning", func(t *testing.T) { checkConditionalAlertVoicePath(t, "openai", "warning") })
}

func checkConditionalAlertVoicePath(t *testing.T, provider, kind string) {
	updates := make(chan object, 4)
	snapshot := func(eta float64, fuelWarning bool) object {
		projection := object{"current_destination_id": "waypoint-1", "omitted_count": 0,
			"destinations": []object{{"id": "waypoint-1", "label": "WAY PT 1", "eta_minutes": eta}},
			"fuel_lb":      nil, "warning_states": nil, "note_observation": nil}
		if kind == "warning" {
			projection["warning_states"] = object{testLowFuelWarning: fuelWarning}
		}
		return object{"observation_id": "obs", "binding": object{"core_instance_id": "core", "mission_id": "mission", "generation": 1, "player_revision": 1},
			"lifecycle": object{"status": "active"}, "pilot_alert_observation": projection}
	}
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/v1/context/snapshot":
			_ = json.NewEncoder(w).Encode(snapshot(6, false))
		case "/v1/tools":
			_ = json.NewEncoder(w).Encode(object{"binding": object{"instance": "core", "mission": object{"mission": "mission", "generation": 1, "player_revision": 1}}, "tools": []object{}})
		case "/v1/stream":
			w.Header().Set("Content-Type", "text/event-stream")
			writeTestContextEvent(w, snapshot(6, false), 1)
			for sequence := 2; ; sequence++ {
				select {
				case next := <-updates:
					writeTestContextEvent(w, next, sequence)
				case <-r.Context().Done():
					return
				}
			}
		default:
			http.NotFound(w, r)
		}
	}))
	defer core.Close()
	defer core.CloseClientConnections()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	if provider == "grok" {
		f := newGrokFixtureWithListener(t, kikiapp.GeneralInstructions, func(c *serviceConfig) {
			c.mode, c.dcs = "dcs", route
		}, nil, nil, nil)
		p := realPeer(t, f.ln)
		op := beginOperation(p)
		f.watch(f.peers)
		input := testPCM(8, 13)
		sendTurn(p, op, 4, 1, input)
		f.wsCommand("input_audio_buffer.append")
		session := f.wsCommand("session.update")["session"].(object)
		found := false
		for _, entry := range session["tools"].([]any) {
			if entry.(object)["name"] == "set_condition_alert" {
				found = true
			}
		}
		if !found {
			t.Fatalf("conditional tool missing: %v", session)
		}
		f.wsCommand("input_audio_buffer.commit")
		f.provider(f.committed("pilot"))
		p.reply(5)
		f.provider(object{"type": "response.created", "response": object{"id": "grok-alert"}})
		f.provider(object{"type": "response.function_call_arguments.done", "call_id": "grok-call", "name": "set_condition_alert", "arguments": `{"kind":"eta","threshold":300}`})
		f.provider(object{"type": "response.done", "response_id": "grok-alert", "response": object{"status": "completed", "output": []object{{"type": "function_call", "id": "grok-item", "call_id": "grok-call"}}}})
		item := f.wsCommand("conversation.item.create")["item"].(object)
		result := object{}
		if err := json.Unmarshal([]byte(item["output"].(string)), &result); err != nil || result["result"] != "ok" {
			t.Fatalf("alert registration: %v %v", result, err)
		}
		f.wsCommand("response.create")
		f.provider(object{"type": "response.created", "response": object{"id": "grok-ack"}})
		f.provider(object{"type": "response.done", "response_id": "grok-ack", "response": object{"status": "completed", "output": []object{}}})
		p.read("status")
		updates <- snapshot(4.9, false)
		notice := f.wsCommand("response.create")["response"].(object)
		if !strings.Contains(notice["instructions"].(string), "WAY PT 1") {
			t.Fatalf("wrong alert: %v", notice)
		}
		return
	}
	f, p, op := lifecycleVoiceManual(t, route)
	response := dcsTestTurn(f, p, op, 4, 1, nil)
	tools, _ := response["tools"].([]any)
	found := false
	for _, entry := range tools {
		if entry.(object)["name"] == "set_condition_alert" {
			found = true
		}
	}
	if !found {
		t.Fatalf("DCS conditional alert was not offered: %v", response)
	}
	turn := response["metadata"].(object)["turn"].(string)
	f.provider(responseCreated("alert-response", turn))
	args := `{"kind":"eta","threshold":300}`
	if kind == "warning" {
		args = `{"kind":"warning"}`
	}
	f.provider(object{"type": "response.done", "response": object{"id": "alert-response", "status": "completed", "output": []object{{
		"type": "function_call", "status": "completed", "id": "alert-item", "call_id": "alert-call", "name": "set_condition_alert", "arguments": args,
	}}}})
	item := f.wsCommand("conversation.item.create")["item"].(object)
	result := object{}
	if err := json.Unmarshal([]byte(item["output"].(string)), &result); err != nil || result["result"] != "ok" {
		t.Fatalf("alert registration: %v %v", result, err)
	}
	followup := f.wsCommand("response.create")["response"].(object)
	f.provider(object{"type": "response.created", "response": object{"id": "alert-ack", "metadata": followup["metadata"]}})
	f.provider(object{"type": "response.done", "response": object{"id": "alert-ack", "status": "completed", "output": []object{}}})
	p.read("status")
	updates <- snapshot(4.9, true)
	notice := f.wsCommand("response.create")["response"].(object)
	if kind == "warning" {
		if !strings.Contains(notice["instructions"].(string), "New warning: "+testLowFuelWarning+".") {
			t.Fatalf("wrong warning: %v", notice)
		}
		const responseID = "warning-announcement"
		pcm := testPCM(16, 3)
		f.provider(object{"type": "response.created", "response": object{"id": responseID, "metadata": notice["metadata"]}})
		f.provider(responsePCM(responseID, pcm))
		p.status(op, false, true)
		audio := p.read("output_audio")
		f.provider(responsePartDone(responseID))
		f.provider(responseTerminal(responseID))
		done := p.read("output_done")
		if audio["operation_id"] != op || done["operation_id"] != op || audio["output_id"] != done["output_id"] {
			t.Fatalf("warning output identity changed: audio %v, done %v", audio, done)
		}
		p.send(object{"type": "utterance_start", "request_id": 6, "operation_id": op, "utterance_id": 2, "interruption": object{"kind": "none"}})
		if reply := p.read("reply"); reply["request_id"] != float64(6) || reply["result"] != "busy" {
			t.Fatalf("generated warning audio was treated as delivered: %v", reply)
		}
		p.send(object{"type": "playback", "operation_id": op, "output_id": done["output_id"], "state": "complete", "played_samples": len(pcm) / 2})
		p.status(op, false, false)
		return
	}
	if !strings.Contains(notice["instructions"].(string), "WAY PT 1") {
		t.Fatalf("wrong alert: %v", notice)
	}
}
func TestWarningPartialSamplesDoNotImplyClearOrNewInitialState(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op}
	op.fixtureApplication().store = s.noteStore
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := coremodule.ConditionalObservation{Binding: b, WarningStates: map[string]bool{"gear": true, "fuel": false}}
	op.fixtureApplication().pilot.ObserveCondition(o, op.fixtureApplication())
	s.handleConditionalAlert(op, "set_condition_alert", object{"kind": "warning"})
	o.WarningStates = map[string]bool{"fuel": false}
	op.fixtureApplication().pilot.ObserveCondition(o, op.fixtureApplication())
	o.WarningStates = map[string]bool{"gear": true, "fuel": true, "hydraulic": true}
	op.fixtureApplication().pilot.ObserveCondition(o, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 1 || op.pendingTimerSpeech[0].reminder != "New warning: fuel." {
		t.Fatalf("partial observation invented transition: %v", op.pendingTimerSpeech)
	}
	o.WarningStates = map[string]bool{"gear": false}
	op.fixtureApplication().pilot.ObserveCondition(o, op.fixtureApplication())
	o.WarningStates = map[string]bool{"gear": true}
	op.fixtureApplication().pilot.ObserveCondition(o, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 2 || !strings.Contains(op.pendingTimerSpeech[1].reminder, "gear") {
		t.Fatalf("real recurrence missed: %v", op.pendingTimerSpeech)
	}
}

func (s *voiceService) handleConditionalAlert(op *voiceOperation, name string, args object) object {
	if op == nil || s.operation != op || op.ctx.Err() != nil {
		return object{"result": "unavailable"}
	}
	return op.fixtureApplication().pilot.HandleConditionalAlert(name, args, newConversationID, op.fixtureApplication())
}
