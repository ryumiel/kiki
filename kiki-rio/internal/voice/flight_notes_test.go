package voice

import (
	"context"
	"encoding/json"
	"fmt"
	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func boolRef(value bool) *bool { return &value }
func TestFlightNoteMemoryStorageAndSortie(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op, noteStore: flightNoteStore{dir: t.TempDir()}}
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := noteObservation{operation: op, binding: b, sortieID: "sortie-1", elapsedSeconds: floatRef(20), altitudeFT: floatRef(2000), fuelLB: floatRef(10000), airborne: boolRef(true)}
	s.onNoteObservation(o)
	remembered := s.handleFlightNote(op, "remember_flight_observation", object{})
	if remembered["result"] != "ok" {
		t.Fatal(remembered)
	}
	o.fuelLB = floatRef(9000)
	s.onNoteObservation(o)
	read := s.handleFlightNote(op, "read_remembered_flight", object{})
	if read["current"].(object)["fuel_lb"].(*float64) == nil || *read["current"].(object)["fuel_lb"].(*float64) != 9000 {
		t.Fatalf("comparison lacks current value: %v", read)
	}
	notes, err := s.noteStore.Query(o.sortieID)
	if err != nil || len(notes) != 0 {
		t.Fatalf("temporary memory wrote disk: %v %v", notes, err)
	}
	saved := s.handleFlightNote(op, "save_flight_note", object{"kind": "bookmark", "text": "practice"})
	if saved["result"] != "ok" {
		t.Fatal(saved)
	}
	notes, err = s.noteStore.Query(o.sortieID)
	if err != nil || len(notes) != 1 || notes[0].Text != "practice" || notes[0].AltitudeReference != "barometric" {
		t.Fatalf("stored note: %+v %v", notes, err)
	}
	o.sortieID = "sortie-2"
	s.onNoteObservation(o)
	if got := s.handleFlightNote(op, "read_remembered_flight", object{}); got["result"] != "not_found" {
		t.Fatal(got)
	}
	previous := s.handleFlightNote(op, "list_flight_notes", object{"sortie": "previous"})
	if previous["result"] != "ok" || len(previous["notes"].([]object)) != 1 {
		t.Fatal(previous)
	}
}

func TestLandingNotesFutureHistoricalAndMissingFuel(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op, noteStore: flightNoteStore{dir: t.TempDir()}}
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := noteObservation{operation: op, binding: b, sortieID: "sortie", elapsedSeconds: floatRef(100), fuelLB: floatRef(5000), airborne: boolRef(true)}
	s.onNoteObservation(o)
	pending := s.handleFlightNote(op, "record_landing_note", object{"quiet": true})
	if pending["result"] != "pending" {
		t.Fatal(pending)
	}
	o.landing = &landingObservation{eventID: "touchdown", timeBasis: "first_post_wow_sample", elapsedSeconds: floatRef(120), fuelLB: floatRef(4500), fuelSampleElapsedSeconds: floatRef(119.75)}
	s.onNoteObservation(o)
	s.onNoteObservation(o)
	notes, err := s.noteStore.Query("sortie")
	if err != nil || len(notes) != 1 || *notes[0].FuelLB != 4500 || *notes[0].FuelOffsetSeconds != -0.25 || notes[0].LandingEventID != "touchdown" || notes[0].LandingTimeBasis != "first_post_wow_sample" || len(op.pendingTimerSpeech) != 0 {
		t.Fatalf("quiet recorded once: %+v %v", notes, err)
	}
	o.airborne = boolRef(false)
	s.onNoteObservation(o)
	if got := s.handleFlightNote(op, "record_landing_note", object{"text": "debrief"}); got["result"] != "ok" {
		t.Fatal(got)
	}
	notes, _ = s.noteStore.Query("sortie")
	if len(notes) != 2 {
		t.Fatalf("distinct explicit requests: %+v", notes)
	}
	o.landing = &landingObservation{eventID: "touchdown-2", elapsedSeconds: floatRef(200)}
	s.onNoteObservation(o)
	got := s.handleFlightNote(op, "record_landing_note", object{})
	if got["result"] != "ok" {
		t.Fatal(got)
	}
	note := got["note"].(object)
	if _, exists := note["fuel_lb"]; exists {
		t.Fatalf("unavailable fuel invented: %v", note)
	}
}

func TestLandingPendingIsRetiredOnSortieChange(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op, noteStore: flightNoteStore{dir: t.TempDir()}}
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := noteObservation{operation: op, binding: b, sortieID: "one", elapsedSeconds: floatRef(10), airborne: boolRef(true)}
	s.onNoteObservation(o)
	s.handleFlightNote(op, "record_landing_note", object{})
	s.onNoteObservation(noteObservation{operation: op, unavailable: true})
	o.sortieID = "two"
	o.landing = &landingObservation{eventID: "touchdown", elapsedSeconds: floatRef(20), fuelLB: floatRef(100)}
	s.onNoteObservation(o)
	notes, _ := s.noteStore.Query("two")
	if len(notes) != 0 || op.pendingLandingNote != nil {
		t.Fatalf("old landing recorded: %+v", notes)
	}
}

func TestLandingWithoutFuelNotifiesUnavailable(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op, noteStore: flightNoteStore{dir: t.TempDir()}}
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := noteObservation{operation: op, binding: b, sortieID: "one", elapsedSeconds: floatRef(10), airborne: boolRef(true)}
	s.onNoteObservation(o)
	s.handleFlightNote(op, "record_landing_note", object{})
	o.landing = &landingObservation{eventID: "l", elapsedSeconds: floatRef(11)}
	s.onNoteObservation(o)
	if len(op.pendingTimerSpeech) != 1 || !strings.Contains(op.pendingTimerSpeech[0].reminder, "unavailable") {
		t.Fatal(op.pendingTimerSpeech)
	}
}
func TestQueuedLandingConfirmationRetiredOnSortieChange(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op, noteStore: flightNoteStore{dir: t.TempDir()}}
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := noteObservation{operation: op, binding: b, sortieID: "one", elapsedSeconds: floatRef(10), airborne: boolRef(true)}
	s.onNoteObservation(o)
	s.handleFlightNote(op, "record_landing_note", object{})
	o.landing = &landingObservation{eventID: "l", elapsedSeconds: floatRef(11), fuelLB: floatRef(30)}
	s.onNoteObservation(o)
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatal("missing confirmation")
	}
	o.sortieID = "two"
	s.onNoteObservation(o)
	if len(op.pendingTimerSpeech) != 0 {
		t.Fatal("old sortie confirmation survived")
	}
}
func TestFlightNoteQuietAtProviderBoundary(t *testing.T) {
	for _, quiet := range []bool{false, true} {
		for _, provider := range []string{"openai", "grok"} {
			t.Run(fmt.Sprintf("%s_quiet_%v", provider, quiet), func(t *testing.T) {
				projection := object{"current_destination_id": nil, "omitted_count": 0, "destinations": []object{}, "fuel_lb": nil, "warning_states": nil, "note_observation": object{
					"sortie_id": "sortie", "elapsed_seconds": 100.0, "altitude_ft": 2000.0, "fuel_lb": 4500.0, "airborne": true, "landing": nil}}
				snapshot := object{"observation_id": "obs", "binding": object{"core_instance_id": "core", "mission_id": "mission", "generation": 1, "player_revision": 1}, "lifecycle": object{"status": "active"}, "pilot_alert_observation": projection}
				core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
					switch r.URL.Path {
					case "/v1/context/snapshot":
						_ = json.NewEncoder(w).Encode(snapshot)
					case "/v1/tools":
						_ = json.NewEncoder(w).Encode(object{"binding": object{"instance": "core", "mission": object{"mission": "mission", "generation": 1, "player_revision": 1}}, "tools": []object{}})
					case "/v1/stream":
						w.Header().Set("Content-Type", "text/event-stream")
						writeTestContextEvent(w, snapshot, 1)
						<-r.Context().Done()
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
				dir := t.TempDir()
				configure := func(c *serviceConfig) { c.mode, c.dcs, c.noteStoreDir = "dcs", route, dir }
				var f *realtimeFixture
				if provider == "grok" {
					f = newGrokFixtureWithListener(t, kikiapp.GeneralInstructions, configure, nil, nil, nil)
				} else {
					f = newRealtimeFixtureWithConfig(t, nil, nil, configure)
				}
				p := realPeer(t, f.ln)
				op := beginOperation(p)
				f.watch(f.peers)
				args := fmt.Sprintf(`{"kind":"note","text":"practice","quiet":%v}`, quiet)
				if provider == "grok" {
					input := testPCM(8, 13)
					sendTurn(p, op, 4, 1, input)
					f.wsCommand("input_audio_buffer.append")
					f.wsCommand("session.update")
					f.wsCommand("input_audio_buffer.commit")
					f.provider(f.committed("pilot"))
					p.reply(5)
					f.provider(object{"type": "response.created", "response": object{"id": "save-response"}})
					f.provider(object{"type": "response.function_call_arguments.done", "call_id": "save-call", "name": "save_flight_note", "arguments": args})
					f.provider(object{"type": "response.done", "response_id": "save-response", "response": object{"status": "completed", "output": []object{{"type": "function_call", "id": "save-item", "call_id": "save-call"}}}})
				} else {
					response := dcsTestTurn(f, p, op, 4, 1, nil)
					turn := response["metadata"].(object)["turn"].(string)
					f.provider(responseCreated("save-response", turn))
					f.provider(object{"type": "response.done", "response": object{"id": "save-response", "status": "completed", "output": []object{{
						"type": "function_call", "status": "completed", "id": "save-item", "call_id": "save-call", "name": "save_flight_note", "arguments": args}}}})
				}
				item := f.wsCommand("conversation.item.create")["item"].(object)
				result := object{}
				if err := json.Unmarshal([]byte(item["output"].(string)), &result); err != nil || result["result"] != "ok" {
					t.Fatalf("save result: %v %v", result, err)
				}
				if quiet {
					p.status(op, false, false)
					select {
					case cmd := <-f.commands:
						t.Fatalf("quiet save generated a response: %v", cmd)
					case <-time.After(150 * time.Millisecond):
					}
				} else {
					followup := f.wsCommand("response.create")
					if provider == "openai" && followup["response"].(object)["tool_choice"] != "none" {
						t.Fatal(followup)
					}
				}
				notes, err := (flightNoteStore{dir: dir}).Query("sortie")
				if err != nil || len(notes) != 1 || notes[0].Text != "practice" {
					t.Fatalf("saved note: %v %v", notes, err)
				}
			})
		}
	}
}
func TestFutureLandingCanBeRequestedBeforeTakeoff(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op, noteStore: flightNoteStore{dir: t.TempDir()}}
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := noteObservation{operation: op, binding: b, sortieID: "one", elapsedSeconds: floatRef(10), airborne: boolRef(false)}
	s.onNoteObservation(o)
	if got := s.handleFlightNote(op, "record_landing_note", object{}); got["result"] != "pending" {
		t.Fatalf("preflight request: %v", got)
	}
	o.airborne = boolRef(true)
	s.onNoteObservation(o)
	o.airborne = boolRef(false)
	o.landing = &landingObservation{eventID: "landing", elapsedSeconds: floatRef(100), fuelLB: floatRef(50)}
	s.onNoteObservation(o)
	notes, err := s.noteStore.Query("one")
	if err != nil || len(notes) != 1 {
		t.Fatalf("future landing not saved: %v %v", notes, err)
	}
}
