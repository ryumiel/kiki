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
		"note_observation":       nil,
	}
}

func TestConditionalTransportUsesOnlySelectedCore(t *testing.T) {
	op := &voiceOperation{ctx: context.Background()}
	relay := &attachedCoreRelay{
		binding: activityCoreBinding{logicalID: "core", enrollment: make(chan struct{})},
		state:   &coreRelayState{provider: "00000000000000000000000000000001", current: coreRelayPublication{id: 1}},
		mission: object{"core_instance_id": "core", "mission_id": "one", "generation": float64(1), "player_revision": float64(1)},
	}
	s := &voiceService{operation: op}
	s.activities.selection = activitySelection{id: legacyCoreActivity, core: relay.binding}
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
	s.activities.selection = activitySelection{}
	op.lastConditional = nil
	if err := s.handleCoreRelay(peer, cmd); err != nil {
		t.Fatal(err)
	}
	if op.lastConditional != nil {
		t.Fatal("unselected core supplied observation")
	}
}

func TestSharedNoteProjectionCarriesLandingObservation(t *testing.T) {
	op := &voiceOperation{}
	relay := &attachedCoreRelay{
		binding: activityCoreBinding{logicalID: "core", enrollment: make(chan struct{})},
		state:   &coreRelayState{provider: "00000000000000000000000000000001", current: coreRelayPublication{id: 1}},
		mission: object{"core_instance_id": "core", "mission_id": "one", "generation": float64(1), "player_revision": float64(1)},
	}
	s := &voiceService{operation: op}
	s.activities.selection = activitySelection{id: legacyCoreActivity, core: relay.binding}
	peer := &voiceAttachment{coreRelay: relay}
	observation := alertFixture()
	observation["note_observation"] = object{
		"sortie_id": "sortie-one", "elapsed_seconds": 650.0, "altitude_ft": 30.0,
		"fuel_lb": 6000.0, "airborne": false,
		"landing": object{"event_id": "landing-one", "time_basis": "first_post_wow_sample",
			"elapsed_seconds": 640.0, "fuel_lb": 6100.0, "fuel_sample_elapsed_seconds": 639.8},
	}
	message := object{"type": coreRelayAlertObservation, "provider_id": relay.state.provider,
		"publication_id": "00000000000000000000000000000001", "observation": observation}
	raw, err := json.Marshal(message)
	if err != nil {
		t.Fatal(err)
	}
	cmd, err := decodeActivityCommand(raw, message, coreRelayAlertObservation, true)
	if err != nil {
		t.Fatal(err)
	}
	if err := s.handleCoreRelay(peer, cmd); err != nil {
		t.Fatal(err)
	}
	got := op.lastNoteObservation
	if got == nil || got.sortieID != "sortie-one" || got.fuelLB == nil || *got.fuelLB != 6000 ||
		got.landing == nil || got.landing.fuelLB == nil || *got.landing.fuelLB != 6100 ||
		got.landing.timeBasis != "first_post_wow_sample" {
		t.Fatalf("landing observation lost in shared relay: %+v", got)
	}
}

func TestConditionalTransportPreservesUnknownETAs(t *testing.T) {
	o := pilotAlertObservation{}
	raw, _ := json.Marshal(alertFixture())
	if err := json.Unmarshal(raw, &o); err != nil {
		t.Fatal(err)
	}
	o.Destinations[0].ETAMinutes = nil
	result := projectPilotAlert(&o, &voiceOperation{}, coreBinding{})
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
func TestNoteProjectionKeepsLandingFuelSeparateFromCurrent(t *testing.T) {
	source := object{
		"sortie_id": "sortie-one", "elapsed_seconds": 650.0, "altitude_ft": 40.0,
		"fuel_lb": 6000.0, "airborne": false,
		"landing": object{"event_id": "landing-one", "time_basis": "first_post_wow_sample", "elapsed_seconds": 640.0, "fuel_lb": nil, "fuel_sample_elapsed_seconds": nil},
	}
	if !validCoreNoteObservation(source) {
		t.Fatal("valid note observation rejected")
	}
	raw, err := json.Marshal(source)
	if err != nil {
		t.Fatal(err)
	}
	var note coreNoteObservation
	if err := json.Unmarshal(raw, &note); err != nil {
		t.Fatal(err)
	}
	got := projectCoreNote(&note, &voiceOperation{}, coreBinding{})
	if got.fuelLB == nil || *got.fuelLB != 6000 || got.landing == nil || got.landing.fuelLB != nil {
		t.Fatalf("landing fuel was confused with current fuel: %+v", got)
	}
	source["landing"].(object)["fuel_lb"] = 6100.0
	source["landing"].(object)["fuel_sample_elapsed_seconds"] = 639.8
	raw, _ = json.Marshal(source)
	if err := json.Unmarshal(raw, &note); err != nil {
		t.Fatal(err)
	}
	got = projectCoreNote(&note, &voiceOperation{}, coreBinding{})
	if got.landing.fuelLB == nil || *got.landing.fuelLB != 6100 || got.landing.fuelSampleElapsedSeconds == nil || *got.landing.fuelSampleElapsedSeconds != 639.8 {
		t.Fatalf("landing sample was not preserved: %+v", got.landing)
	}
}

func TestDirectNoteProjectionKeepsLandingObservation(t *testing.T) {
	mission := "one"
	binding := coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}
	projection := &pilotAlertObservation{NoteObservation: &coreNoteObservation{SortieID: "sortie-one"}}
	current := &coreContext{Observation: "one", Binding: binding, PilotAlertObservation: projection}
	current.Lifecycle.Status = "active"
	op := &voiceOperation{}
	s := &voiceService{operation: op}
	s.updateDCSContext(op, current)
	if op.lastNoteObservation == nil || op.lastNoteObservation.sortieID != "sortie-one" {
		t.Fatal("note observation missing from direct context update")
	}
}
func TestAlertProjectionAcceptsAbsentNoteObservation(t *testing.T) {
	fixture := alertFixture()
	delete(fixture, "note_observation")
	if !validPilotAlertObservation(fixture) {
		t.Fatal("an alert projection without an available sortie was rejected")
	}
}
func TestNotePublicationInvalidatesOnMissionChangeDuringOutage(t *testing.T) {
	mission := "one"
	binding := coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}
	op := &voiceOperation{
		noteBinding: binding, noteSortieID: "sortie-one",
		lastNoteObservation: &noteObservation{binding: binding, sortieID: "sortie-one"},
		pendingLandingNote:  &pendingLandingNote{sortieID: "sortie-one"},
	}
	s := &voiceService{operation: op}
	s.reconcileNotePublication(op, nil, true)
	if op.lastNoteObservation != nil || op.pendingLandingNote == nil {
		t.Fatal("outage retired pending landing note")
	}
	s.reconcileNotePublication(op, object{"core_instance_id": "core", "mission_id": "one", "generation": 1, "player_revision": 1}, false)
	if op.pendingLandingNote == nil {
		t.Fatal("same mission retired pending note")
	}
	s.reconcileNotePublication(op, object{"core_instance_id": "core", "mission_id": "two", "generation": 2, "player_revision": 1}, false)
	if op.pendingLandingNote != nil {
		t.Fatal("changed mission retained pending note")
	}
}
