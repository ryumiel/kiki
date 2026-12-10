package coremodule

import (
	"encoding/json"
	"fmt"
	"math"
	"strings"

	"github.com/ryumiel/kiki/kiki-rio/internal/voiceruntime"
)

type LandingObservation struct {
	EventID                  string
	TimeBasis                string
	ElapsedSeconds           *float64
	FuelLB                   *float64
	FuelSampleElapsedSeconds *float64
}

type FlightNoteObservation struct {
	Binding                            Binding
	SortieID                           string
	ElapsedSeconds, AltitudeFT, FuelLB *float64
	Airborne                           *bool
	Landing                            *LandingObservation
	Unavailable                        bool
}

type PendingLandingNote struct {
	SortieID  string
	NoteID    string
	lastEvent string
	text      string
	quiet     bool
}

var FlightNoteTools = []object{
	voiceruntime.FunctionDescriptor("remember_flight_observation", "Remember the current flight altitude and fuel as a temporary comparison point for this conversation. Use only on explicit request.", object{}),
	voiceruntime.FunctionDescriptor("read_remembered_flight", "Read the flight observation remembered in this conversation.", object{}),
	voiceruntime.FunctionDescriptor("save_flight_note", "Save a durable pilot note for this sortie, including the current Core flight observation. Use kind bookmark when marking the present moment. Save only when the pilot explicitly requests retention.", object{
		"kind": enum("note", "bookmark"), "text": object{"type": "string", "maxLength": 1024}, "quiet": object{"type": "boolean"},
	}, "kind"),
	voiceruntime.FunctionDescriptor("list_flight_notes", "List explicitly saved notes for the current sortie or the previous distinct sortie with saved records on this local pilot profile.", object{
		"sortie": enum("current", "previous"),
	}, "sortie"),
	voiceruntime.FunctionDescriptor("record_landing_note", "Record the current sortie's landing time and fuel, or wait for the next landing when still airborne. Set quiet only when the pilot explicitly requests recording without a spoken confirmation.", object{
		"text": object{"type": "string", "maxLength": 1024}, "quiet": object{"type": "boolean"},
	}),
}

func IsFlightNoteTool(name string) bool {
	switch name {
	case "remember_flight_observation", "read_remembered_flight", "save_flight_note", "list_flight_notes", "record_landing_note":
		return true
	default:
		return false
	}
}

func noteForCurrent(obs *FlightNoteObservation, id, kind, text string) NoteRecord {
	return NoteRecord{ID: id, SortieID: obs.SortieID, MissionID: *obs.Binding.Mission, Kind: kind, Text: text,
		AtMissionSeconds: obs.ElapsedSeconds, AltitudeFT: obs.AltitudeFT, FuelLB: obs.FuelLB, AltitudeReference: "barometric"}
}

func noteOutput(note NoteRecord) object {
	raw, _ := json.Marshal(note)
	var out object
	_ = json.Unmarshal(raw, &out)
	return out
}

func (p *PilotPolicy) HandleFlightNote(store NoteStore, name string, args object, newID func() string) object {
	if name == "read_remembered_flight" {
		if !voiceruntime.Fields(args, "", "") {
			return object{"result": "invalid"}
		}
		if p.RememberedFlight == nil {
			return object{"result": "not_found"}
		}
		result := object{"result": "ok", "note": noteOutput(*p.RememberedFlight)}
		if current := p.LastNoteObservation; current != nil && current.SortieID == p.RememberedFlight.SortieID {
			result["current"] = object{"mission_seconds": current.ElapsedSeconds, "altitude_ft": current.AltitudeFT,
				"altitude_reference": "barometric", "fuel_lb": current.FuelLB}
		}
		return result
	}
	obs := p.LastNoteObservation
	if obs == nil || obs.SortieID == "" || !obs.Binding.Matches(obs.Binding) {
		return object{"result": "unavailable"}
	}
	switch name {
	case "remember_flight_observation":
		if !voiceruntime.Fields(args, "", "") {
			return object{"result": "invalid"}
		}
		if obs.ElapsedSeconds == nil || (obs.AltitudeFT == nil && obs.FuelLB == nil) {
			return object{"result": "unavailable"}
		}
		note := noteForCurrent(obs, newID(), "observation", "")
		p.RememberedFlight = &note
		return object{"result": "ok", "note": noteOutput(note)}
	case "save_flight_note":
		if !voiceruntime.Fields(args, "kind", "text quiet") {
			return object{"result": "invalid"}
		}
		kind, _ := args["kind"].(string)
		text, ok := optionalNoteText(args)
		if (kind != "note" && kind != "bookmark") || !ok || obs.ElapsedSeconds == nil {
			return object{"result": "invalid"}
		}
		quiet, hasQuiet := args["quiet"].(bool)
		if _, supplied := args["quiet"]; supplied && !hasQuiet {
			return object{"result": "invalid"}
		}
		note := noteForCurrent(obs, newID(), kind, text)
		if err := store.Save(note); err != nil {
			return object{"result": "unavailable"}
		}
		return object{"result": "ok", "note": noteOutput(note), "quiet": quiet}
	case "list_flight_notes":
		if !voiceruntime.Fields(args, "sortie", "") {
			return object{"result": "invalid"}
		}
		sortie, _ := args["sortie"].(string)
		var notes []NoteRecord
		var err error
		switch sortie {
		case "current":
			notes, err = store.Query(obs.SortieID)
		case "previous":
			notes, err = store.Previous(obs.SortieID)
		default:
			return object{"result": "invalid"}
		}
		if err != nil {
			return object{"result": "unavailable"}
		}
		records := make([]object, 0, len(notes))
		for _, note := range notes {
			records = append(records, noteOutput(note))
		}
		return object{"result": "ok", "sortie": sortie, "notes": records}
	case "record_landing_note":
		if !voiceruntime.Fields(args, "", "text quiet") {
			return object{"result": "invalid"}
		}
		text, ok := optionalNoteText(args)
		quiet, hasQuiet := args["quiet"].(bool)
		if _, supplied := args["quiet"]; !ok || supplied && !hasQuiet {
			return object{"result": "invalid"}
		}
		if obs.Airborne == nil {
			return object{"result": "unavailable"}
		}
		pending := &PendingLandingNote{SortieID: obs.SortieID, NoteID: newID(), text: text, quiet: quiet}
		if obs.Landing != nil {
			pending.lastEvent = obs.Landing.EventID
		}
		if !*obs.Airborne && obs.Landing != nil {
			note, saved := saveLandingNote(store, obs, pending)
			if !saved {
				return object{"result": "unavailable"}
			}
			return object{"result": "ok", "note": noteOutput(note), "quiet": quiet}
		}
		p.PendingLandingNote = pending
		return object{"result": "pending", "quiet": quiet}
	}
	return object{"result": "invalid"}
}

func optionalNoteText(args object) (string, bool) {
	value, exists := args["text"]
	if !exists {
		return "", true
	}
	text, ok := value.(string)
	return text, ok && len([]rune(text)) <= 1024
}

func saveLandingNote(store NoteStore, obs *FlightNoteObservation, pending *PendingLandingNote) (NoteRecord, bool) {
	landing := obs.Landing
	if landing == nil || landing.EventID == "" || landing.ElapsedSeconds == nil || math.IsNaN(*landing.ElapsedSeconds) ||
		(landing.FuelLB != nil && math.IsNaN(*landing.FuelLB)) {
		return NoteRecord{}, false
	}
	note := NoteRecord{ID: pending.NoteID, SortieID: obs.SortieID, MissionID: *obs.Binding.Mission, Kind: "landing", Text: pending.text,
		LandingEventID: landing.EventID, LandingTimeBasis: landing.TimeBasis, AtMissionSeconds: landing.ElapsedSeconds, FuelLB: landing.FuelLB}
	if landing.FuelSampleElapsedSeconds != nil {
		offset := *landing.FuelSampleElapsedSeconds - *landing.ElapsedSeconds
		note.FuelOffsetSeconds = &offset
	}
	if err := store.Save(note); err != nil {
		return NoteRecord{}, false
	}
	return note, true
}

func (p *PilotPolicy) ObserveNote(store NoteStore, event FlightNoteObservation, notices NoticeSink) {
	if event.Unavailable {
		p.LastNoteObservation = nil
		return
	}
	if !event.Binding.Matches(event.Binding) || event.SortieID == "" {
		notices.DiscardNotices(NoteNotice, "")
		p.NoteBinding = Binding{}
		p.LastNoteObservation = nil
		p.PendingLandingNote = nil
		p.RememberedFlight = nil
		return
	}
	if p.NoteSortieID != "" && p.NoteSortieID != event.SortieID {
		notices.DiscardNotices(NoteNotice, "")
		p.PendingLandingNote = nil
		p.RememberedFlight = nil
	}
	p.NoteBinding = event.Binding
	p.NoteSortieID = event.SortieID
	copy := event
	p.LastNoteObservation = &copy
	pending := p.PendingLandingNote
	if pending == nil || pending.SortieID != event.SortieID || event.Landing == nil || event.Landing.EventID == pending.lastEvent {
		return
	}
	note, saved := saveLandingNote(store, &event, pending)
	if !saved {
		return
	}
	p.PendingLandingNote = nil
	if !pending.quiet {
		message := "Landing recorded. Fuel is unavailable."
		if note.FuelLB != nil {
			message = fmt.Sprintf("Landing recorded, fuel %.0f pounds.", *note.FuelLB)
		}
		if note.FuelOffsetSeconds != nil && *note.FuelOffsetSeconds != 0 {
			message += fmt.Sprintf(" Fuel sample offset %.1f seconds.", *note.FuelOffsetSeconds)
		}
		notices.QueueNotice(Notice{Group: NoteNotice, ID: note.ID, Text: strings.TrimSpace(message)})
	}
}

type NoteRecord struct {
	ID                string   `json:"id"`
	SortieID          string   `json:"sortie_id"`
	MissionID         string   `json:"mission_id"`
	Kind              string   `json:"kind"`
	Text              string   `json:"text,omitempty"`
	LandingEventID    string   `json:"landing_event_id,omitempty"`
	LandingTimeBasis  string   `json:"landing_time_basis,omitempty"`
	AtMissionSeconds  *float64 `json:"mission_seconds,omitempty"`
	FuelLB            *float64 `json:"fuel_lb,omitempty"`
	FuelOffsetSeconds *float64 `json:"fuel_offset_seconds,omitempty"`
	AltitudeFT        *float64 `json:"altitude_ft,omitempty"`
	AltitudeReference string   `json:"altitude_reference,omitempty"`
}

type NoteStore interface {
	Save(NoteRecord) error
	Query(sortieID string) ([]NoteRecord, error)
	Previous(sortieID string) ([]NoteRecord, error)
}
