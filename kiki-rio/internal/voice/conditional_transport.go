package voice

import (
	"encoding/json"
	"math"
	"unicode/utf8"
)

// A new publication takes effect before its first observation. Retire alerts
// bound to the prior mission or player before any queued speech can start.
func (s *voiceService) reconcileConditionalPublication(op *voiceOperation, mission object, unavailable bool) {
	if mission == nil {
		s.onConditionalObservation(conditionalObservation{operation: op, unavailable: unavailable})
		return
	}
	raw, err := json.Marshal(mission)
	var binding coreBinding
	if err != nil || json.Unmarshal(raw, &binding) != nil || !binding.matches(binding) {
		s.onConditionalObservation(conditionalObservation{operation: op})
		return
	}
	if op.lastConditional != nil && !op.lastConditional.binding.matches(binding) {
		s.onConditionalObservation(conditionalObservation{operation: op})
		return
	}
	for _, alert := range op.conditionalAlerts {
		if !alert.binding.matches(binding) {
			s.onConditionalObservation(conditionalObservation{operation: op})
			return
		}
	}
}

func (s *voiceService) reconcileNotePublication(op *voiceOperation, mission object, unavailable bool) {
	if mission == nil {
		s.onNoteObservation(noteObservation{operation: op, unavailable: unavailable})
		return
	}
	raw, err := json.Marshal(mission)
	var binding coreBinding
	if err != nil || json.Unmarshal(raw, &binding) != nil || !binding.matches(binding) ||
		(op.noteBinding.matches(op.noteBinding) && !op.noteBinding.matches(binding)) {
		s.onNoteObservation(noteObservation{operation: op})
	}
}

// pilotAlertObservation is a Core-produced, mission-bound observation.
type pilotAlertObservation struct {
	NoteObservation      *coreNoteObservation `json:"note_observation"`
	CurrentDestinationID *string              `json:"current_destination_id"`
	OmittedCount         int                  `json:"omitted_count"`
	Destinations         []struct {
		ID         string   `json:"id"`
		Label      string   `json:"label"`
		ETAMinutes *float64 `json:"eta_minutes"`
	} `json:"destinations"`
	FuelLB        *float64        `json:"fuel_lb"`
	WarningStates map[string]bool `json:"warning_states"`
}

type coreNoteObservation struct {
	SortieID       string   `json:"sortie_id"`
	ElapsedSeconds *float64 `json:"elapsed_seconds"`
	AltitudeFT     *float64 `json:"altitude_ft"`
	FuelLB         *float64 `json:"fuel_lb"`
	Airborne       *bool    `json:"airborne"`
	Landing        *struct {
		EventID                  string   `json:"event_id"`
		TimeBasis                string   `json:"time_basis"`
		ElapsedSeconds           *float64 `json:"elapsed_seconds"`
		FuelLB                   *float64 `json:"fuel_lb"`
		FuelSampleElapsedSeconds *float64 `json:"fuel_sample_elapsed_seconds"`
	} `json:"landing"`
}

func (o *coreNoteObservation) note(op *voiceOperation, binding coreBinding) noteObservation {
	result := noteObservation{operation: op, binding: binding}
	if o == nil {
		result.unavailable = true
		return result
	}
	result.sortieID, result.elapsedSeconds, result.altitudeFT, result.fuelLB =
		o.SortieID, o.ElapsedSeconds, o.AltitudeFT, o.FuelLB
	result.airborne = o.Airborne
	if o.Landing != nil {
		result.landing = &landingObservation{eventID: o.Landing.EventID, timeBasis: o.Landing.TimeBasis,
			elapsedSeconds: o.Landing.ElapsedSeconds, fuelLB: o.Landing.FuelLB,
			fuelSampleElapsedSeconds: o.Landing.FuelSampleElapsedSeconds}
	}
	return result
}

func validCoreNoteObservation(value any) bool {
	if value == nil {
		return true
	}
	note, ok := value.(map[string]any)
	if !ok || !fields(note, "sortie_id elapsed_seconds altitude_ft fuel_lb airborne landing", "") {
		return false
	}
	sortie, ok := note["sortie_id"].(string)
	if !ok || sortie == "" || utf8.RuneCountInString(sortie) > 256 {
		return false
	}
	if !optionalFiniteNonnegative(note["elapsed_seconds"]) || !optionalFiniteNonnegative(note["fuel_lb"]) {
		return false
	}
	if v := note["altitude_ft"]; v != nil {
		n, valid := v.(float64)
		if !valid || math.IsNaN(n) || math.IsInf(n, 0) {
			return false
		}
	}
	if v := note["airborne"]; v != nil {
		if _, valid := v.(bool); !valid {
			return false
		}
	}
	if note["landing"] == nil {
		return true
	}
	landing, ok := note["landing"].(map[string]any)
	return ok && fields(landing, "event_id time_basis elapsed_seconds fuel_lb fuel_sample_elapsed_seconds", "") &&
		landing["time_basis"] == "first_post_wow_sample" &&
		activityText(landing["event_id"]) && optionalFiniteNonnegative(landing["elapsed_seconds"]) &&
		optionalFiniteNonnegative(landing["fuel_lb"]) && optionalFiniteNonnegative(landing["fuel_sample_elapsed_seconds"])
}

func (o *pilotAlertObservation) conditional(op *voiceOperation, binding coreBinding) conditionalObservation {
	result := conditionalObservation{operation: op, binding: binding}
	if o == nil {
		return result
	}
	result.currentDestinationID = o.CurrentDestinationID
	result.omittedCount = o.OmittedCount
	result.fuelLB = o.FuelLB
	result.warningStates = o.WarningStates
	for _, destination := range o.Destinations {
		if destination.ID == "" {
			continue
		}
		var etaSeconds *float64
		if destination.ETAMinutes != nil && !math.IsNaN(*destination.ETAMinutes) &&
			!math.IsInf(*destination.ETAMinutes, 0) && *destination.ETAMinutes >= 0 {
			seconds := *destination.ETAMinutes * 60
			etaSeconds = &seconds
		}
		result.destinations = append(result.destinations, conditionalDestination{
			id: destination.ID, label: destination.Label, etaSeconds: etaSeconds,
		})
	}
	return result
}
func validPilotAlertObservation(value any) bool {
	m, ok := value.(map[string]any)
	if !ok || !fields(object(m), "current_destination_id omitted_count destinations fuel_lb warning_states", "note_observation") {
		return false
	}
	if m["current_destination_id"] != nil && !activityText(m["current_destination_id"]) {
		return false
	}
	if !integer(m["omitted_count"], 0, maxID) {
		return false
	}
	items, ok := m["destinations"].([]any)
	if !ok || len(items) > 264 {
		return false
	}
	for _, item := range items {
		dest, ok := item.(map[string]any)
		if !ok || !fields(object(dest), "id label eta_minutes", "") || !activityText(dest["id"]) {
			return false
		}
		label, ok := dest["label"].(string)
		if !ok || utf8.RuneCountInString(label) > 128 {
			return false
		}
		if !optionalFiniteNonnegative(dest["eta_minutes"]) {
			return false
		}
	}
	if !optionalFiniteNonnegative(m["fuel_lb"]) {
		return false
	}
	if !validCoreNoteObservation(m["note_observation"]) {
		return false
	}
	if m["warning_states"] != nil {
		states, ok := m["warning_states"].(map[string]any)
		if !ok || len(states) > 128 {
			return false
		}
		for id, state := range states {
			_, valid := state.(bool)
			if !activityText(id) || !valid {
				return false
			}
		}
	}
	return true
}

func optionalFiniteNonnegative(value any) bool {
	if value == nil {
		return true
	}
	number, ok := value.(float64)
	return ok && !math.IsNaN(number) && !math.IsInf(number, 0) && number >= 0
}
