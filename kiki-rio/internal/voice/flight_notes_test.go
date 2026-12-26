package voice

import (
	"context"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
)

func boolRef(value bool) *bool { return &value }
func TestFlightNoteMemoryStorageAndSortie(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op}
	op.fixtureApplication().Store = coremodule.FlightNoteStore{Dir: t.TempDir()}
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := coremodule.FlightNoteObservation{Binding: b, SortieID: "sortie-1", ElapsedSeconds: floatRef(20), AltitudeFT: floatRef(2000), FuelLB: floatRef(10000), Airborne: boolRef(true)}
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
	remembered := s.handleFlightNote(op, "remember_flight_observation", object{})
	if remembered["result"] != "ok" {
		t.Fatal(remembered)
	}
	o.FuelLB = floatRef(9000)
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
	read := s.handleFlightNote(op, "read_remembered_flight", object{})
	if read["current"].(object)["fuel_lb"].(*float64) == nil || *read["current"].(object)["fuel_lb"].(*float64) != 9000 {
		t.Fatalf("comparison lacks current value: %v", read)
	}
	notes, err := op.fixtureApplication().Store.Query(o.SortieID)
	if err != nil || len(notes) != 0 {
		t.Fatalf("temporary memory wrote disk: %v %v", notes, err)
	}
	saved := s.handleFlightNote(op, "save_flight_note", object{"kind": "bookmark", "text": "practice"})
	if saved["result"] != "ok" {
		t.Fatal(saved)
	}
	notes, err = op.fixtureApplication().Store.Query(o.SortieID)
	if err != nil || len(notes) != 1 || notes[0].Text != "practice" || notes[0].AltitudeReference != "barometric" {
		t.Fatalf("stored note: %+v %v", notes, err)
	}
	o.SortieID = "sortie-2"
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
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
	s := &voiceService{operation: op}
	op.fixtureApplication().Store = coremodule.FlightNoteStore{Dir: t.TempDir()}
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := coremodule.FlightNoteObservation{Binding: b, SortieID: "sortie", ElapsedSeconds: floatRef(100), FuelLB: floatRef(5000), Airborne: boolRef(true)}
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
	pending := s.handleFlightNote(op, "record_landing_note", object{"quiet": true})
	if pending["result"] != "pending" {
		t.Fatal(pending)
	}
	o.Landing = &coremodule.LandingObservation{EventID: "touchdown", TimeBasis: "first_post_wow_sample", ElapsedSeconds: floatRef(120), FuelLB: floatRef(4500), FuelSampleElapsedSeconds: floatRef(119.75)}
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
	notes, err := op.fixtureApplication().Store.Query("sortie")
	if err != nil || len(notes) != 1 || *notes[0].FuelLB != 4500 || *notes[0].FuelOffsetSeconds != -0.25 || notes[0].LandingEventID != "touchdown" || notes[0].LandingTimeBasis != "first_post_wow_sample" || len(op.pendingTimerSpeech) != 0 {
		t.Fatalf("quiet recorded once: %+v %v", notes, err)
	}
	o.Airborne = boolRef(false)
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
	if got := s.handleFlightNote(op, "record_landing_note", object{"text": "debrief"}); got["result"] != "ok" {
		t.Fatal(got)
	}
	notes, _ = op.fixtureApplication().Store.Query("sortie")
	if len(notes) != 2 {
		t.Fatalf("distinct explicit requests: %+v", notes)
	}
	o.Landing = &coremodule.LandingObservation{EventID: "touchdown-2", ElapsedSeconds: floatRef(200)}
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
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
	s := &voiceService{operation: op}
	op.fixtureApplication().Store = coremodule.FlightNoteStore{Dir: t.TempDir()}
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := coremodule.FlightNoteObservation{Binding: b, SortieID: "one", ElapsedSeconds: floatRef(10), Airborne: boolRef(true)}
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
	s.handleFlightNote(op, "record_landing_note", object{})
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, coremodule.FlightNoteObservation{Unavailable: true}, op.fixtureApplication())
	o.SortieID = "two"
	o.Landing = &coremodule.LandingObservation{EventID: "touchdown", ElapsedSeconds: floatRef(20), FuelLB: floatRef(100)}
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
	notes, _ := op.fixtureApplication().Store.Query("two")
	if len(notes) != 0 || op.fixtureApplication().Pilot.PendingLandingNote != nil {
		t.Fatalf("old landing recorded: %+v", notes)
	}
}

func TestLandingWithoutFuelNotifiesUnavailable(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op}
	op.fixtureApplication().Store = coremodule.FlightNoteStore{Dir: t.TempDir()}
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := coremodule.FlightNoteObservation{Binding: b, SortieID: "one", ElapsedSeconds: floatRef(10), Airborne: boolRef(true)}
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
	s.handleFlightNote(op, "record_landing_note", object{})
	o.Landing = &coremodule.LandingObservation{EventID: "l", ElapsedSeconds: floatRef(11)}
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 1 || !strings.Contains(op.pendingTimerSpeech[0].reminder, "unavailable") {
		t.Fatal(op.pendingTimerSpeech)
	}
}
func TestQueuedLandingConfirmationRetiredOnSortieChange(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op}
	op.fixtureApplication().Store = coremodule.FlightNoteStore{Dir: t.TempDir()}
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := coremodule.FlightNoteObservation{Binding: b, SortieID: "one", ElapsedSeconds: floatRef(10), Airborne: boolRef(true)}
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
	s.handleFlightNote(op, "record_landing_note", object{})
	o.Landing = &coremodule.LandingObservation{EventID: "l", ElapsedSeconds: floatRef(11), FuelLB: floatRef(30)}
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 1 {
		t.Fatal("missing confirmation")
	}
	o.SortieID = "two"
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
	if len(op.pendingTimerSpeech) != 0 {
		t.Fatal("old sortie confirmation survived")
	}
}
func TestFutureLandingCanBeRequestedBeforeTakeoff(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op}
	op.fixtureApplication().Store = coremodule.FlightNoteStore{Dir: t.TempDir()}
	b := coreBinding{Instance: "core", Mission: stringRef("mission"), Sequence: 1, Revision: 1}
	o := coremodule.FlightNoteObservation{Binding: b, SortieID: "one", ElapsedSeconds: floatRef(10), Airborne: boolRef(false)}
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
	if got := s.handleFlightNote(op, "record_landing_note", object{}); got["result"] != "pending" {
		t.Fatalf("preflight request: %v", got)
	}
	o.Airborne = boolRef(true)
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
	o.Airborne = boolRef(false)
	o.Landing = &coremodule.LandingObservation{EventID: "landing", ElapsedSeconds: floatRef(100), FuelLB: floatRef(50)}
	op.fixtureApplication().Pilot.ObserveNote(op.fixtureApplication().Store, o, op.fixtureApplication())
	notes, err := op.fixtureApplication().Store.Query("one")
	if err != nil || len(notes) != 1 {
		t.Fatalf("future landing not saved: %v %v", notes, err)
	}
}

func (s *voiceService) handleFlightNote(op *voiceOperation, name string, args object) object {
	if op == nil || s.operation != op || op.ctx.Err() != nil {
		return object{"result": "unavailable"}
	}
	return op.fixtureApplication().Pilot.HandleFlightNote(op.fixtureApplication().Store, name, args, newConversationID)
}
