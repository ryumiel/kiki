package voice

import (
	"context"
	"encoding/json"
	"errors"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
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
	relay := &attachedCoreRelay{payload: integrationRelayPayload,
		binding:   activityCoreBinding{logicalID: "core", enrollment: make(chan struct{})},
		state:     &coreRelayState{provider: "00000000000000000000000000000001", current: coreRelayPublication{id: 1}},
		available: true, scope: "one", transition: 1,
	}
	s := &voiceService{operation: op}
	op.fixtureApplication()
	s.activities.selection = activitySelection{ID: reservedCoreActivity, Core: relay.binding}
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
	if err := observeFixtureProjection(s, peer, cmd); err != nil {
		t.Fatal(err)
	}
	if op.fixtureApplication().Pilot.LastConditional != nil {
		t.Fatal("stale publisher supplied an observation")
	}
	message["publication_id"] = "00000000000000000000000000000001"
	if err := observeFixtureProjection(s, peer, cmd); err != nil {
		t.Fatal(err)
	}
	if op.fixtureApplication().Pilot.LastConditional == nil || len(op.fixtureApplication().Pilot.LastConditional.Destinations) != 1 || *op.fixtureApplication().Pilot.LastConditional.Destinations[0].ETASeconds != 300 {
		t.Fatalf("missing selected observation: %+v", op.fixtureApplication().Pilot.LastConditional)
	}
	s.activities.selection = activitySelection{}
	op.fixtureApplication().Pilot.LastConditional = nil
	if err := observeFixtureProjection(s, peer, cmd); err != nil {
		t.Fatal(err)
	}
	if op.fixtureApplication().Pilot.LastConditional != nil {
		t.Fatal("unselected core supplied observation")
	}
}

func TestSharedNoteProjectionCarriesLandingObservation(t *testing.T) {
	op := &voiceOperation{}
	relay := &attachedCoreRelay{payload: integrationRelayPayload,
		binding:   activityCoreBinding{logicalID: "core", enrollment: make(chan struct{})},
		state:     &coreRelayState{provider: "00000000000000000000000000000001", current: coreRelayPublication{id: 1}},
		available: true, scope: "one", transition: 1,
	}
	s := &voiceService{operation: op}
	op.fixtureApplication()
	s.activities.selection = activitySelection{ID: reservedCoreActivity, Core: relay.binding}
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
	if err := observeFixtureProjection(s, peer, cmd); err != nil {
		t.Fatal(err)
	}
	got := op.fixtureApplication().Pilot.LastNoteObservation
	if got == nil || got.SortieID != "sortie-one" || got.FuelLB == nil || *got.FuelLB != 6000 ||
		got.Landing == nil || got.Landing.FuelLB == nil || *got.Landing.FuelLB != 6100 ||
		got.Landing.TimeBasis != "first_post_wow_sample" {
		t.Fatalf("landing observation lost in shared relay: %+v", got)
	}
}

func TestConditionalTransportPreservesUnknownETAs(t *testing.T) {
	o := coremodule.PilotAlertObservation{}
	raw, _ := json.Marshal(alertFixture())
	if err := json.Unmarshal(raw, &o); err != nil {
		t.Fatal(err)
	}
	o.Destinations[0].ETAMinutes = nil
	result := coremodule.ProjectPilotAlert(&o, coreBinding{})
	if len(result.Destinations) != 1 || result.Destinations[0].ETASeconds != nil {
		t.Fatalf("unknown ETA discarded destination: %+v", result.Destinations)
	}
}
func TestConditionalTransportDirectAndRecovery(t *testing.T) {
	mission := "one"
	binding := coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}
	var projection coremodule.PilotAlertObservation
	raw, _ := json.Marshal(alertFixture())
	if err := json.Unmarshal(raw, &projection); err != nil {
		t.Fatal(err)
	}
	current := &coreContext{Observation: "one", Binding: binding, PilotAlertObservation: &projection}
	current.Lifecycle.Status = "active"
	op := &voiceOperation{ctx: context.Background()}
	s := &voiceService{operation: op}
	op.fixtureApplication()
	op.fixtureApplication().ObserveSnapshot(current)
	if op.fixtureApplication().Pilot.LastConditional == nil || len(op.fixtureApplication().Pilot.LastConditional.Destinations) != 1 {
		t.Fatal("missing direct projection")
	}
	intermediate := *current
	intermediate.PilotAlertObservation = nil
	op.fixtureApplication().ObserveSnapshot(&intermediate)
	if op.fixtureApplication().Pilot.LastConditional == nil || len(op.fixtureApplication().Pilot.LastConditional.Destinations) != 1 {
		t.Fatal("omitted intermediate projection discarded current readings")
	}
	result := s.handleConditionalAlert(op, "set_condition_alert", object{
		"kind": "eta", "destination_id": "steer:WAY PT 1", "threshold": 300.0,
	})
	if result["result"] != "ok" {
		t.Fatalf("registration after intermediate snapshot: %v", result)
	}
	intermediate.Binding.Revision++
	op.fixtureApplication().ObserveSnapshot(&intermediate)
	if op.fixtureApplication().Pilot.LastConditional != nil || len(op.fixtureApplication().Pilot.ConditionalAlerts) != 0 {
		t.Fatal("changed player retained old observation or alert")
	}
	current.Binding.Revision++
	op.fixtureApplication().ObserveSnapshot(current)
	op.fixtureApplication().ObserveSnapshot(nil)
	if op.fixtureApplication().Pilot.LastConditional != nil {
		t.Fatal("stale projection retained after stream loss")
	}
	op.fixtureApplication().ObserveSnapshot(current)
	if op.fixtureApplication().Pilot.LastConditional == nil {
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
	route, err := newModuleHTTP(core.URL, fixtureToken)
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
				application:        &integrationOperation{Pilot: coremodule.PilotPolicy{LastConditional: &coremodule.ConditionalObservation{Binding: oldBinding}, ConditionalAlerts: map[string]*coremodule.ConditionalAlert{"a": {ID: "a", Binding: oldBinding, Kind: "completed"}}}},
				pendingTimerSpeech: []timerExpired{{kind: "condition", timerID: "a", reminder: "old alert"}},
			}
			op.fixtureApplication()
			if scenario.unavailableFirst {
				op.reconcileApplication(nil, true)
				if len(op.fixtureApplication().Pilot.ConditionalAlerts) != 1 || len(op.pendingTimerSpeech) != 1 || op.fixtureApplication().Pilot.LastConditional != nil {
					t.Fatal("temporary outage discarded alert")
				}
			}
			mission := object{"core_instance_id": "core", "mission_id": scenario.mission,
				"generation": 1, "player_revision": scenario.revision}
			op.reconcileApplication(mission, false)
			retained := len(op.fixtureApplication().Pilot.ConditionalAlerts) == 1 && len(op.pendingTimerSpeech) == 1
			if retained != scenario.wantRetained {
				t.Fatalf("retained=%v, want %v", retained, scenario.wantRetained)
			}
			if !scenario.wantRetained && op.fixtureApplication().Pilot.LastConditional != nil {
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
	if !coremodule.ValidPilotAlertObservation(object{"current_destination_id": nil, "omitted_count": float64(0), "destinations": []any{}, "fuel_lb": nil, "warning_states": nil, "note_observation": source}) {
		t.Fatal("valid note observation rejected")
	}
	raw, err := json.Marshal(source)
	if err != nil {
		t.Fatal(err)
	}
	var note coremodule.NoteObservation
	if err := json.Unmarshal(raw, &note); err != nil {
		t.Fatal(err)
	}
	got := coremodule.ProjectCoreNote(&note, coreBinding{})
	if got.FuelLB == nil || *got.FuelLB != 6000 || got.Landing == nil || got.Landing.FuelLB != nil {
		t.Fatalf("landing fuel was confused with current fuel: %+v", got)
	}
	source["landing"].(object)["fuel_lb"] = 6100.0
	source["landing"].(object)["fuel_sample_elapsed_seconds"] = 639.8
	raw, _ = json.Marshal(source)
	if err := json.Unmarshal(raw, &note); err != nil {
		t.Fatal(err)
	}
	got = coremodule.ProjectCoreNote(&note, coreBinding{})
	if got.Landing.FuelLB == nil || *got.Landing.FuelLB != 6100 || got.Landing.FuelSampleElapsedSeconds == nil || *got.Landing.FuelSampleElapsedSeconds != 639.8 {
		t.Fatalf("landing sample was not preserved: %+v", got.Landing)
	}
}

func TestDirectNoteProjectionKeepsLandingObservation(t *testing.T) {
	mission := "one"
	binding := coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}
	projection := &coremodule.PilotAlertObservation{NoteObservation: &coremodule.NoteObservation{SortieID: "sortie-one"}}
	current := &coreContext{Observation: "one", Binding: binding, PilotAlertObservation: projection}
	current.Lifecycle.Status = "active"
	op := &voiceOperation{}
	op.fixtureApplication().ObserveSnapshot(current)
	if op.fixtureApplication().Pilot.LastNoteObservation == nil || op.fixtureApplication().Pilot.LastNoteObservation.SortieID != "sortie-one" {
		t.Fatal("note observation missing from direct context update")
	}
}
func TestAlertProjectionAcceptsAbsentNoteObservation(t *testing.T) {
	fixture := alertFixture()
	delete(fixture, "note_observation")
	if !coremodule.ValidPilotAlertObservation(fixture) {
		t.Fatal("an alert projection without an available sortie was rejected")
	}
}
func TestNotePublicationInvalidatesOnMissionChangeDuringOutage(t *testing.T) {
	mission := "one"
	binding := coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}
	op := &voiceOperation{
		application: &integrationOperation{Pilot: coremodule.PilotPolicy{NoteBinding: binding, NoteSortieID: "sortie-one", LastNoteObservation: &coremodule.FlightNoteObservation{Binding: binding, SortieID: "sortie-one"}, PendingLandingNote: &coremodule.PendingLandingNote{SortieID: "sortie-one"}}},
	}
	op.fixtureApplication()
	op.reconcileApplication(nil, true)
	if op.fixtureApplication().Pilot.LastNoteObservation != nil || op.fixtureApplication().Pilot.PendingLandingNote == nil {
		t.Fatal("outage retired pending landing note")
	}
	op.reconcileApplication(object{"core_instance_id": "core", "mission_id": "one", "generation": 1, "player_revision": 1}, false)
	if op.fixtureApplication().Pilot.PendingLandingNote == nil {
		t.Fatal("same mission retired pending note")
	}
	op.reconcileApplication(object{"core_instance_id": "core", "mission_id": "two", "generation": 2, "player_revision": 1}, false)
	if op.fixtureApplication().Pilot.PendingLandingNote != nil {
		t.Fatal("changed mission retained pending note")
	}
}

func TestQuietLandingNoteIgnoresRetiredRelayPublication(t *testing.T) {
	op := &voiceOperation{}
	relay := &attachedCoreRelay{payload: integrationRelayPayload,
		binding: activityCoreBinding{logicalID: "fixture", enrollment: make(chan struct{})},
		state: &coreRelayState{
			provider: "00000000000000000000000000000001",
			current:  coreRelayPublication{id: 1},
		},
		available: true, scope: "one", transition: 1,
	}
	s := &voiceService{operation: op}
	op.fixtureApplication().Store = coremodule.FlightNoteStore{Dir: t.TempDir()}
	s.activities.selection = activitySelection{ID: reservedCoreActivity, Core: relay.binding}
	peer := &voiceAttachment{coreRelay: relay}
	flight := object{"sortie_id": "sample", "elapsed_seconds": 10.0, "altitude_ft": nil, "fuel_lb": nil, "airborne": true, "landing": nil}
	observation := alertFixture()
	observation["note_observation"] = flight
	send := func(publication string) {
		t.Helper()
		frame := object{"type": coreRelayAlertObservation, "provider_id": relay.state.provider,
			"publication_id": publication, "observation": observation}
		raw, err := json.Marshal(frame)
		if err != nil {
			t.Fatal(err)
		}
		cmd, err := decodeActivityCommand(raw, frame, coreRelayAlertObservation, true)
		if err != nil {
			t.Fatal(err)
		}
		if err := observeFixtureProjection(s, peer, cmd); err != nil {
			t.Fatal(err)
		}
	}
	verifyNotes := func(want int) {
		t.Helper()
		records, err := op.fixtureApplication().Store.Query("sample")
		if err != nil || len(records) != want || len(op.pendingTimerSpeech) != 0 || s.generation != nil {
			t.Fatalf("notes=%v, pending announcements=%d, generation=%v, err=%v", records, len(op.pendingTimerSpeech), s.generation, err)
		}
	}
	const first = "00000000000000000000000000000001"
	const second = "00000000000000000000000000000002"
	send(first)
	result := op.fixtureApplication().Pilot.HandleTool("record_landing_note", object{"quiet": true}, func() string { return "fixture-note" }, op.fixtureApplication().Store, op.fixtureApplication())
	if result["result"] != "pending" {
		t.Fatalf("record request returned %v", result)
	}

	// Retire the first publication and resume the same mission from its new publication.
	mission := fixtureProjectionBinding()
	withdraw := command{kind: coreRelayWithdraw, data: object{
		"provider_id": relay.state.provider, "publication_id": first,
	}}
	// The fixture does not attach a writer. The relay must still retire the
	// accepted publication before it discovers that it cannot send the receipt.
	if err := s.handleCoreRelay(peer, withdraw); !errors.Is(err, net.ErrClosed) || relay.state.current.id != 0 {
		t.Fatalf("withdrawal left current publication %d, err=%v", relay.state.current.id, err)
	}
	if got := op.application.LocalTool("save_flight_note", object{"kind": "note"}); got["result"] != "unavailable" {
		t.Fatalf("withdrawn observation available to a pending tool: %v", got)
	}
	flight["airborne"] = false
	flight["landing"] = object{"event_id": "sample-event", "time_basis": "first_post_wow_sample",
		"elapsed_seconds": 11.0, "fuel_lb": nil, "fuel_sample_elapsed_seconds": nil}
	send(first)
	verifyNotes(0)

	relay.state.current.id = 2
	relay.available = true
	op.reconcileApplication(mission, false)
	send(first)
	verifyNotes(0)
	send(second)
	send(second)
	verifyNotes(1)
}

func TestManualRebindClearsNoticeWithoutAlertProjection(t *testing.T) {
	mission := "sample"
	previous := &coreContext{Observation: "starting", Binding: coreBinding{Instance: "fixture", Mission: &mission, Sequence: 1, Revision: 1}}
	previous.Lifecycle.Status = "active"
	op := &voiceOperation{}
	app := op.fixtureApplication()
	app.ObserveSnapshot(previous)
	fuel := 1.0
	app.Pilot.ObserveCondition(coremodule.ConditionalObservation{Binding: previous.Binding, FuelLB: &fuel}, app)
	result := app.LocalTool("set_condition_alert", object{"kind": "fuel", "threshold": 2.0})
	if result["result"] != "ok" || len(op.pendingTimerSpeech) != 1 {
		t.Fatalf("fixture didn't queue an alert: result=%v pending=%v", result, op.pendingTimerSpeech)
	}
	op.fixtureApplication().ObserveSnapshot(nil)
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatal("transient outage discarded the alert")
	}
	next := *previous
	next.Observation = "replacement"
	next.Binding.Revision++
	op.fixtureApplication().ObserveSnapshot(&next)
	if len(op.pendingTimerSpeech) != 0 {
		t.Fatal("replacement retained the old binding's notice")
	}
}

// Legacy application projection is exercised outside the scoped serving path.
func fixtureProjectionBinding() object {
	return object{"core_instance_id": "fixture", "mission_id": "example", "generation": float64(1), "player_revision": float64(1)}
}
func observeFixtureProjection(s *voiceService, p *voiceAttachment, c command) error {
	relay := p.coreRelay
	if s.activities.selection.Core != relay.binding || !relay.available || relay.state.provider != c.data["provider_id"] || relay.state.current.id != relayPublicationID(c.data["publication_id"]) {
		return nil
	}
	return s.operation.application.ObservePublication(fixtureProjectionBinding(), c.data["observation"])
}
