package voice

import (
	"encoding/json"
	"fmt"
	"math"
	"strings"
)

type landingObservation struct {
	eventID                  string
	timeBasis                string
	elapsedSeconds           *float64
	fuelLB                   *float64
	fuelSampleElapsedSeconds *float64
}

type noteObservation struct {
	operation                          *voiceOperation
	binding                            coreBinding
	sortieID                           string
	elapsedSeconds, altitudeFT, fuelLB *float64
	airborne                           *bool
	landing                            *landingObservation
	unavailable                        bool
}

type pendingLandingNote struct {
	sortieID  string
	noteID    string
	lastEvent string
	text      string
	quiet     bool
}

var flightNoteTools = []object{
	dcsTool("remember_flight_observation", "Remember the current flight altitude and fuel as a temporary comparison point for this conversation. Use only on explicit request.", object{}),
	dcsTool("read_remembered_flight", "Read the flight observation remembered in this conversation.", object{}),
	dcsTool("save_flight_note", "Save a durable pilot note for this sortie, including the current Core flight observation. Use kind bookmark when marking the present moment. Save only when the pilot explicitly requests retention.", object{
		"kind": enum("note", "bookmark"), "text": object{"type": "string", "maxLength": 1024}, "quiet": object{"type": "boolean"},
	}, "kind"),
	dcsTool("list_flight_notes", "List explicitly saved notes for the current sortie or the previous distinct sortie with saved records on this local pilot profile.", object{
		"sortie": enum("current", "previous"),
	}, "sortie"),
	dcsTool("record_landing_note", "Record the current sortie's landing time and fuel, or wait for the next landing when still airborne. Set quiet only when the pilot explicitly requests recording without a spoken confirmation.", object{
		"text": object{"type": "string", "maxLength": 1024}, "quiet": object{"type": "boolean"},
	}),
}

func isFlightNoteTool(name string) bool {
	switch name {
	case "remember_flight_observation", "read_remembered_flight", "save_flight_note", "list_flight_notes", "record_landing_note":
		return true
	default:
		return false
	}
}

func noteForCurrent(obs *noteObservation, kind, text string) noteRecord {
	return noteRecord{ID: newConversationID(), SortieID: obs.sortieID, MissionID: *obs.binding.Mission, Kind: kind, Text: text,
		AtMissionSeconds: obs.elapsedSeconds, AltitudeFT: obs.altitudeFT, FuelLB: obs.fuelLB, AltitudeReference: "barometric"}
}

func noteOutput(note noteRecord) object {
	raw, _ := json.Marshal(note)
	var out object
	_ = json.Unmarshal(raw, &out)
	return out
}

func (s *voiceService) handleFlightNote(op *voiceOperation, name string, args object) object {
	if op == nil || s.operation != op || op.ctx.Err() != nil {
		return object{"result": "unavailable"}
	}
	if name == "read_remembered_flight" {
		if !fields(args, "", "") {
			return object{"result": "invalid"}
		}
		if op.rememberedFlight == nil {
			return object{"result": "not_found"}
		}
		result := object{"result": "ok", "note": noteOutput(*op.rememberedFlight)}
		if current := op.lastNoteObservation; current != nil && current.sortieID == op.rememberedFlight.SortieID {
			result["current"] = object{"mission_seconds": current.elapsedSeconds, "altitude_ft": current.altitudeFT,
				"altitude_reference": "barometric", "fuel_lb": current.fuelLB}
		}
		return result
	}
	obs := op.lastNoteObservation
	if obs == nil || obs.sortieID == "" || !obs.binding.Matches(obs.binding) {
		return object{"result": "unavailable"}
	}
	switch name {
	case "remember_flight_observation":
		if !fields(args, "", "") {
			return object{"result": "invalid"}
		}
		if obs.elapsedSeconds == nil || (obs.altitudeFT == nil && obs.fuelLB == nil) {
			return object{"result": "unavailable"}
		}
		note := noteForCurrent(obs, "observation", "")
		op.rememberedFlight = &note
		return object{"result": "ok", "note": noteOutput(note)}
	case "save_flight_note":
		if !fields(args, "kind", "text quiet") {
			return object{"result": "invalid"}
		}
		kind, _ := args["kind"].(string)
		text, ok := optionalNoteText(args)
		if (kind != "note" && kind != "bookmark") || !ok || obs.elapsedSeconds == nil {
			return object{"result": "invalid"}
		}
		quiet, hasQuiet := args["quiet"].(bool)
		if _, supplied := args["quiet"]; supplied && !hasQuiet {
			return object{"result": "invalid"}
		}
		note := noteForCurrent(obs, kind, text)
		if err := s.noteStore.Save(note); err != nil {
			return object{"result": "unavailable"}
		}
		return object{"result": "ok", "note": noteOutput(note), "quiet": quiet}
	case "list_flight_notes":
		if !fields(args, "sortie", "") {
			return object{"result": "invalid"}
		}
		sortie, _ := args["sortie"].(string)
		var notes []noteRecord
		var err error
		switch sortie {
		case "current":
			notes, err = s.noteStore.Query(obs.sortieID)
		case "previous":
			notes, err = s.noteStore.Previous(obs.sortieID)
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
		if !fields(args, "", "text quiet") {
			return object{"result": "invalid"}
		}
		text, ok := optionalNoteText(args)
		quiet, hasQuiet := args["quiet"].(bool)
		if _, supplied := args["quiet"]; !ok || supplied && !hasQuiet {
			return object{"result": "invalid"}
		}
		if obs.airborne == nil {
			return object{"result": "unavailable"}
		}
		pending := &pendingLandingNote{sortieID: obs.sortieID, noteID: newConversationID(), text: text, quiet: quiet}
		if obs.landing != nil {
			pending.lastEvent = obs.landing.eventID
		}
		if !*obs.airborne && obs.landing != nil {
			note, saved := s.saveLandingNote(obs, pending)
			if !saved {
				return object{"result": "unavailable"}
			}
			return object{"result": "ok", "note": noteOutput(note), "quiet": quiet}
		}
		op.pendingLandingNote = pending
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

func (s *voiceService) saveLandingNote(obs *noteObservation, pending *pendingLandingNote) (noteRecord, bool) {
	landing := obs.landing
	if landing == nil || landing.eventID == "" || landing.elapsedSeconds == nil || math.IsNaN(*landing.elapsedSeconds) ||
		(landing.fuelLB != nil && math.IsNaN(*landing.fuelLB)) {
		return noteRecord{}, false
	}
	note := noteRecord{ID: pending.noteID, SortieID: obs.sortieID, MissionID: *obs.binding.Mission, Kind: "landing", Text: pending.text,
		LandingEventID: landing.eventID, LandingTimeBasis: landing.timeBasis, AtMissionSeconds: landing.elapsedSeconds, FuelLB: landing.fuelLB}
	if landing.fuelSampleElapsedSeconds != nil {
		offset := *landing.fuelSampleElapsedSeconds - *landing.elapsedSeconds
		note.FuelOffsetSeconds = &offset
	}
	if err := s.noteStore.Save(note); err != nil {
		return noteRecord{}, false
	}
	return note, true
}

func (s *voiceService) onNoteObservation(event noteObservation) {
	op := s.operation
	if op == nil || event.operation != op {
		return
	}
	if event.unavailable {
		op.lastNoteObservation = nil
		return
	}
	if !event.binding.Matches(event.binding) || event.sortieID == "" {
		op.discardNoteSpeech()
		op.noteBinding = coreBinding{}
		op.lastNoteObservation = nil
		op.pendingLandingNote = nil
		op.rememberedFlight = nil
		return
	}
	if op.noteSortieID != "" && op.noteSortieID != event.sortieID {
		op.discardNoteSpeech()
		op.pendingLandingNote = nil
		op.rememberedFlight = nil
	}
	op.noteBinding = event.binding
	op.noteSortieID = event.sortieID
	copy := event
	op.lastNoteObservation = &copy
	pending := op.pendingLandingNote
	if pending == nil || pending.sortieID != event.sortieID || event.landing == nil || event.landing.eventID == pending.lastEvent {
		return
	}
	note, saved := s.saveLandingNote(&event, pending)
	if !saved {
		return
	}
	op.pendingLandingNote = nil
	if !pending.quiet {
		message := "Landing recorded. Fuel is unavailable."
		if note.FuelLB != nil {
			message = fmt.Sprintf("Landing recorded, fuel %.0f pounds.", *note.FuelLB)
		}
		if note.FuelOffsetSeconds != nil && *note.FuelOffsetSeconds != 0 {
			message += fmt.Sprintf(" Fuel sample offset %.1f seconds.", *note.FuelOffsetSeconds)
		}
		op.pendingTimerSpeech = append(op.pendingTimerSpeech, timerExpired{operation: op, timerID: note.ID, kind: "note", reminder: strings.TrimSpace(message)})
	}
}

func (op *voiceOperation) discardNoteSpeech() {
	pending := op.pendingTimerSpeech[:0]
	for _, event := range op.pendingTimerSpeech {
		if event.kind != "note" {
			pending = append(pending, event)
		}
	}
	op.pendingTimerSpeech = pending
}
