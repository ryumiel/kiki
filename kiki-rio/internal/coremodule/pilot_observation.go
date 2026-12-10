package coremodule

import (
	"encoding/json"
	"math"
	"strings"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/voiceruntime"
)

func DecodeBinding(value any) (Binding, bool) {
	var binding Binding
	raw, err := json.Marshal(value)
	if err != nil || json.Unmarshal(raw, &binding) != nil || !binding.Matches(binding) {
		return Binding{}, false
	}
	return binding, true
}

func (p *PilotPolicy) AcceptPilotObservation(store NoteStore, binding Binding, value any, notices NoticeSink) error {
	raw, err := json.Marshal(value)
	if err != nil {
		return err
	}
	var observation PilotAlertObservation
	if err := json.Unmarshal(raw, &observation); err != nil {
		return err
	}
	p.ApplyPilotObservation(store, binding, &observation, notices)
	return nil
}

func (p *PilotPolicy) ApplyPilotObservation(store NoteStore, binding Binding, observation *PilotAlertObservation, notices NoticeSink) {
	p.ObserveCondition(ProjectPilotAlert(observation, binding), notices)
	p.ObserveNote(store, ProjectCoreNote(observation.NoteObservation, binding), notices)
}

func (p *PilotPolicy) ReconcileCondition(binding Binding, unavailable, publication bool, notices NoticeSink) {
	if !binding.Matches(binding) {
		p.ObserveCondition(ConditionalObservation{Unavailable: unavailable}, notices)
		return
	}
	if p.LastConditional != nil && !p.LastConditional.Binding.Matches(binding) {
		p.ObserveCondition(ConditionalObservation{}, notices)
		return
	}
	if publication {
		for _, alert := range p.ConditionalAlerts {
			if !alert.Binding.Matches(binding) {
				p.ObserveCondition(ConditionalObservation{}, notices)
				return
			}
		}
	}
}

func (p *PilotPolicy) ReconcileNote(store NoteStore, binding Binding, unavailable bool, notices NoticeSink) {
	if !binding.Matches(binding) || p.NoteBinding.Matches(p.NoteBinding) && !p.NoteBinding.Matches(binding) {
		p.ObserveNote(store, FlightNoteObservation{Unavailable: unavailable}, notices)
	}
}

func ProjectCoreNote(o *NoteObservation, binding Binding) FlightNoteObservation {
	result := FlightNoteObservation{Binding: binding}
	if o == nil {
		result.Unavailable = true
		return result
	}
	result.SortieID, result.ElapsedSeconds, result.AltitudeFT, result.FuelLB =
		o.SortieID, o.ElapsedSeconds, o.AltitudeFT, o.FuelLB
	result.Airborne = o.Airborne
	if o.Landing != nil {
		result.Landing = &LandingObservation{EventID: o.Landing.EventID, TimeBasis: o.Landing.TimeBasis,
			ElapsedSeconds: o.Landing.ElapsedSeconds, FuelLB: o.Landing.FuelLB,
			FuelSampleElapsedSeconds: o.Landing.FuelSampleElapsedSeconds}
	}
	return result
}

func ProjectPilotAlert(o *PilotAlertObservation, binding Binding) ConditionalObservation {
	result := ConditionalObservation{Binding: binding}
	if o == nil {
		return result
	}
	result.CurrentDestinationID = o.CurrentDestinationID
	result.OmittedCount = o.OmittedCount
	result.FuelLB = o.FuelLB
	result.WarningStates = o.WarningStates
	for _, destination := range o.Destinations {
		if destination.ID == "" {
			continue
		}
		var ETASeconds *float64
		if destination.ETAMinutes != nil && !math.IsNaN(*destination.ETAMinutes) &&
			!math.IsInf(*destination.ETAMinutes, 0) && *destination.ETAMinutes >= 0 {
			seconds := *destination.ETAMinutes * 60
			ETASeconds = &seconds
		}
		result.Destinations = append(result.Destinations, ConditionalDestination{
			ID: destination.ID, Label: destination.Label, ETASeconds: ETASeconds,
		})
	}
	return result
}

func validCoreNoteObservation(value any) bool {
	if value == nil {
		return true
	}
	note, ok := value.(map[string]any)
	if !ok || !voiceruntime.Fields(note, "sortie_id elapsed_seconds altitude_ft fuel_lb airborne landing", "") {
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
	return ok && voiceruntime.Fields(landing, "event_id time_basis elapsed_seconds fuel_lb fuel_sample_elapsed_seconds", "") &&
		landing["time_basis"] == "first_post_wow_sample" &&
		activityText(landing["event_id"]) && optionalFiniteNonnegative(landing["elapsed_seconds"]) &&
		optionalFiniteNonnegative(landing["fuel_lb"]) && optionalFiniteNonnegative(landing["fuel_sample_elapsed_seconds"])
}

func ValidPilotAlertObservation(value any) bool {
	m, ok := value.(map[string]any)
	if !ok || !voiceruntime.Fields(object(m), "current_destination_id omitted_count destinations fuel_lb warning_states", "note_observation") {
		return false
	}
	if m["current_destination_id"] != nil && !activityText(m["current_destination_id"]) {
		return false
	}
	if !validOmittedCount(m["omitted_count"]) {
		return false
	}
	items, ok := m["destinations"].([]any)
	if !ok || len(items) > 264 {
		return false
	}
	for _, item := range items {
		dest, ok := item.(map[string]any)
		if !ok || !voiceruntime.Fields(object(dest), "id label eta_minutes", "") || !activityText(dest["id"]) {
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

func activityText(v any) bool {
	s, ok := v.(string)
	return ok && s != "" && utf8.RuneCountInString(s) <= 128 && !strings.ContainsRune(s, 0)
}

func validOmittedCount(value any) bool {
	number, ok := value.(float64)
	return ok && number == math.Trunc(number) && number >= 0 && number <= 2147483647
}
