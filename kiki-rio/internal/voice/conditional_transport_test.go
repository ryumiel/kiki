package voice

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func alertFixture() object {
	return object{
		"current_destination_id": "steer:WAY PT 1",
		"omitted_count":          float64(0),
		"destinations":           []any{object{"id": "steer:WAY PT 1", "label": "WAY PT 1", "eta_minutes": 5.0}},
		"fuel_lb":                float64(6500),
		"warning_states":         object{},
	}
}

func TestConditionalTransportUsesOnlySelectedCore(t *testing.T) {
	op := &voiceOperation{ctx: context.Background()}
	relay := &attachedCoreRelay{
		binding: activityCoreBinding{logicalID: "core"},
		state:   &coreRelayState{provider: "00000000000000000000000000000001", current: coreRelayPublication{id: 1}},
		mission: object{"core_instance_id": "core", "mission_id": "one", "generation": float64(1), "player_revision": float64(1)},
	}
	s := &voiceService{operation: op}
	s.activities.selection = activitySelection{kind: activityDCS, core: relay.binding}
	peer := &voiceAttachment{coreRelay: relay}
	message := object{"type": coreRelayAlertObservation, "provider_id": relay.state.provider,
		"publication_id": "00000000000000000000000000000001", "observation": alertFixture()}
	raw, err := json.Marshal(message)
	if err != nil {
		t.Fatal(err)
	}
	cmd, err := decodeActivityCommand(raw, message, coreRelayAlertObservation, true)
	if err != nil {
		t.Fatal(err)
	}
	message["publication_id"] = "00000000000000000000000000000002"
	if err := s.handleCoreRelay(peer, cmd); err != nil {
		t.Fatal(err)
	}
	if op.lastConditional != nil {
		t.Fatal("stale publisher supplied an observation")
	}
	message["publication_id"] = "00000000000000000000000000000001"
	if err := s.handleCoreRelay(peer, cmd); err != nil {
		t.Fatal(err)
	}
	if op.lastConditional == nil || len(op.lastConditional.destinations) != 1 || *op.lastConditional.destinations[0].etaSeconds != 300 {
		t.Fatalf("missing selected observation: %+v", op.lastConditional)
	}
	s.activities.selection.kind = activityNone
	op.lastConditional = nil
	if err := s.handleCoreRelay(peer, cmd); err != nil {
		t.Fatal(err)
	}
	if op.lastConditional != nil {
		t.Fatal("unselected core supplied observation")
	}
}

func TestConditionalTransportPreservesUnknownETAs(t *testing.T) {
	o := pilotAlertObservation{}
	raw, _ := json.Marshal(alertFixture())
	if err := json.Unmarshal(raw, &o); err != nil {
		t.Fatal(err)
	}
	o.Destinations[0].ETAMinutes = nil
	result := o.conditional(&voiceOperation{}, coreBinding{})
	if len(result.destinations) != 1 || result.destinations[0].etaSeconds != nil {
		t.Fatalf("unknown ETA discarded destination: %+v", result.destinations)
	}
}
func TestConditionalTransportDirectAndRecovery(t *testing.T) {
	mission := "one"
	binding := coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}
	var projection pilotAlertObservation
	raw, _ := json.Marshal(alertFixture())
	if err := json.Unmarshal(raw, &projection); err != nil {
		t.Fatal(err)
	}
	current := &coreContext{Observation: "one", Binding: binding, PilotAlertObservation: &projection}
	current.Lifecycle.Status = "active"
	op := &voiceOperation{ctx: context.Background()}
	s := &voiceService{operation: op}
	s.updateDCSContext(op, current)
	if op.lastConditional == nil || len(op.lastConditional.destinations) != 1 {
		t.Fatal("missing direct projection")
	}
	intermediate := *current
	intermediate.PilotAlertObservation = nil
	s.updateDCSContext(op, &intermediate)
	if op.lastConditional == nil || len(op.lastConditional.destinations) != 1 {
		t.Fatal("omitted intermediate projection discarded current readings")
	}
	result := s.handleConditionalAlert(op, "set_condition_alert", object{
		"kind": "eta", "destination_id": "steer:WAY PT 1", "threshold": 300.0,
	})
	if result["result"] != "ok" {
		t.Fatalf("registration after intermediate snapshot: %v", result)
	}
	intermediate.Binding.Revision++
	s.updateDCSContext(op, &intermediate)
	if op.lastConditional != nil || len(op.conditionalAlerts) != 0 {
		t.Fatal("changed player retained old observation or alert")
	}
	current.Binding.Revision++
	s.updateDCSContext(op, current)
	s.updateDCSContext(op, nil)
	if op.lastConditional != nil {
		t.Fatal("stale projection retained after stream loss")
	}
	s.updateDCSContext(op, current)
	if op.lastConditional == nil {
		t.Fatal("projection did not recover")
	}
}
func TestContextSnapshotBoundCoversTimerAndAlertProjection(t *testing.T) {
	ids := make([]string, 128)
	for i := range ids {
		ids[i] = strings.Repeat("t", 127) + "x"
	}
	mission := "mission"
	fixture := object{
		"observation_id": "obs", "binding": object{"core_instance_id": "core", "mission_id": mission, "generation": 1, "player_revision": 1},
		"lifecycle": object{"status": "active"}, "mission_timer_completions": ids, "pilot_alert_observation": alertFixture(),
	}
	raw, err := json.Marshal(fixture)
	if err != nil {
		t.Fatal(err)
	}
	if len(raw) <= 16384 {
		t.Fatalf("fixture did not exercise expanded limit: %d", len(raw))
	}
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { _, _ = w.Write(raw) }))
	defer core.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	snapshot, err := route.readContext(t.Context())
	if err != nil || len(snapshot.MissionTimerCompletions) != 128 || snapshot.PilotAlertObservation == nil {
		t.Fatalf("bounded snapshot failed: %v, %+v", err, snapshot)
	}
}
func TestConditionalPublicationInvalidatesBeforeNextObservation(t *testing.T) {
	for _, scenario := range []struct {
		name             string
		mission          string
		revision         int
		unavailableFirst bool
		wantRetained     bool
	}{
		{"same binding", "one", 1, false, true},
		{"changed player", "one", 2, false, false},
		{"changed mission", "two", 1, false, false},
		{"unavailable then changed player", "one", 2, true, false},
		{"unavailable then same binding", "one", 1, true, true},
	} {
		t.Run(scenario.name, func(t *testing.T) {
			oldMission := "one"
			oldBinding := coreBinding{Instance: "core", Mission: &oldMission, Sequence: 1, Revision: 1}
			op := &voiceOperation{
				lastConditional:    &conditionalObservation{binding: oldBinding},
				conditionalAlerts:  map[string]*conditionalAlert{"a": {id: "a", binding: oldBinding, kind: "completed"}},
				pendingTimerSpeech: []timerExpired{{kind: "condition", timerID: "a", reminder: "old alert"}},
			}
			s := &voiceService{operation: op}
			if scenario.unavailableFirst {
				s.reconcileConditionalPublication(op, nil, true)
				if len(op.conditionalAlerts) != 1 || len(op.pendingTimerSpeech) != 1 || op.lastConditional != nil {
					t.Fatal("temporary outage discarded alert")
				}
			}
			mission := object{"core_instance_id": "core", "mission_id": scenario.mission,
				"generation": 1, "player_revision": scenario.revision}
			s.reconcileConditionalPublication(op, mission, false)
			retained := len(op.conditionalAlerts) == 1 && len(op.pendingTimerSpeech) == 1
			if retained != scenario.wantRetained {
				t.Fatalf("retained=%v, want %v", retained, scenario.wantRetained)
			}
			if !scenario.wantRetained && op.lastConditional != nil {
				t.Fatal("stale observation retained")
			}
		})
	}
}
