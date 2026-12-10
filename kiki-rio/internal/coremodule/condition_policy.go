package coremodule

import (
	"math"
	"strings"

	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
	"github.com/ryumiel/kiki/kiki-rio/internal/voiceruntime"
)

type ConditionalDestination struct {
	ID, Label  string
	ETASeconds *float64
}

type ConditionalObservation struct {
	Binding              Binding
	Destinations         []ConditionalDestination
	CurrentDestinationID *string
	OmittedCount         int
	Unavailable          bool
	FuelLB               *float64
	WarningStates        map[string]bool
}

type ConditionalAlert struct {
	ID, Kind, Destination string
	threshold             float64
	Binding               Binding
	KnownWarnings         map[string]bool
}

var ConditionalAlertTools = []object{
	voiceruntime.FunctionDescriptor("set_condition_alert", "Ask Rio to notify the pilot when the specified destination ETA or fuel threshold is reached, or when a new warning appears. threshold means seconds for ETA and pounds for fuel. For an ETA alert, omit destination_id to use the currently selected destination, or supply an exact Core destination ID. To replace an alert, supply its alert_id.", object{
		"kind":           enum("eta", "fuel", "warning"),
		"destination_id": object{"type": "string", "minLength": 1, "maxLength": 128},
		"threshold":      object{"type": "number", "minimum": 0},
		"alert_id":       object{"type": "string", "minLength": 1, "maxLength": 128},
	}, "kind"),
	voiceruntime.FunctionDescriptor("cancel_condition_alert", "Cancel a Rio alert by its alert ID.", object{
		"alert_id": object{"type": "string", "minLength": 1, "maxLength": 128},
	}, "alert_id"),
}

func IsConditionalTool(name string) bool {
	return name == "set_condition_alert" || name == "cancel_condition_alert"
}

func (p *PilotPolicy) HandleConditionalAlert(name string, args object, newID func() string, notices NoticeSink) object {
	if name == "cancel_condition_alert" {
		id, ok := args["alert_id"].(string)
		if !ok || id == "" || !voiceruntime.Fields(args, "alert_id", "") {
			return object{"result": "invalid"}
		}
		if _, exists := p.ConditionalAlerts[id]; !exists {
			return object{"result": "not_found"}
		}
		delete(p.ConditionalAlerts, id)
		notices.DiscardNotices(ConditionNotice, id)
		return object{"result": "ok", "alert_id": id}
	}
	if name != "set_condition_alert" || !voiceruntime.Fields(args, "kind", "destination_id threshold alert_id") {
		return object{"result": "invalid"}
	}
	kind, _ := args["kind"].(string)
	id, hasID := args["alert_id"].(string)
	if _, supplied := args["alert_id"]; supplied && (!hasID || id == "" || len(id) > 128) {
		return object{"result": "invalid"}
	}
	if p.LastConditional == nil || !p.LastConditional.Binding.Matches(p.LastConditional.Binding) {
		return object{"result": "unavailable"}
	}
	destination, hasDestination := args["destination_id"].(string)
	if _, supplied := args["destination_id"]; supplied && !hasDestination {
		return object{"result": "invalid"}
	}
	if kind == "eta" && !hasDestination && p.LastConditional.CurrentDestinationID != nil {
		destination, hasDestination = *p.LastConditional.CurrentDestinationID, true
	}
	threshold, hasThreshold := args["threshold"].(float64)
	if _, supplied := args["threshold"]; supplied && !hasThreshold {
		return object{"result": "invalid"}
	}
	switch kind {
	case "eta":
		if !hasDestination || destination == "" || len(destination) > 128 || !hasThreshold || threshold < 0 || math.IsNaN(threshold) || math.IsInf(threshold, 0) {
			return object{"result": "invalid"}
		}
		var matches []ConditionalDestination
		for _, candidate := range p.LastConditional.Destinations {
			if candidate.ID == destination {
				matches = []ConditionalDestination{candidate}
				break
			}
			if strings.EqualFold(strings.TrimSpace(candidate.Label), strings.TrimSpace(destination)) && candidate.Label != "" {
				matches = append(matches, candidate)
			}
		}
		if len(matches) != 1 {
			alternatives := make([]object, 0, len(matches))
			for _, candidate := range matches {
				alternatives = append(alternatives, object{"id": candidate.ID, "label": candidate.Label})
			}
			if len(matches) == 0 {
				return object{"result": "unknown_destination", "omitted_count": p.LastConditional.OmittedCount}
			}
			return object{"result": "ambiguous_destination", "alternatives": alternatives}
		}
		destination = matches[0].ID
	case "fuel":
		if hasDestination || !hasThreshold || threshold < 0 || math.IsNaN(threshold) || math.IsInf(threshold, 0) {
			return object{"result": "invalid"}
		}
	case "warning":
		if hasDestination || hasThreshold {
			return object{"result": "invalid"}
		}
	default:
		return object{"result": "invalid"}
	}
	if hasID {
		if _, exists := p.ConditionalAlerts[id]; !exists {
			return object{"result": "not_found"}
		}
		notices.DiscardNotices(ConditionNotice, id)
	} else {
		id = newID()
	}
	if p.ConditionalAlerts == nil {
		p.ConditionalAlerts = make(map[string]*ConditionalAlert)
	}
	alert := &ConditionalAlert{ID: id, Kind: kind, Destination: destination, threshold: threshold, Binding: p.LastConditional.Binding}
	p.ConditionalAlerts[id] = alert
	p.evaluateConditionalAlert(alert, *p.LastConditional, notices)
	return object{"result": "ok", "alert_id": id}
}

func (p *PilotPolicy) ObserveCondition(event ConditionalObservation, notices NoticeSink) {
	if event.Unavailable {
		p.LastConditional = nil
		return
	}
	if !event.Binding.Matches(event.Binding) {
		for id := range p.ConditionalAlerts {
			notices.DiscardNotices(ConditionNotice, id)
		}
		clear(p.ConditionalAlerts)
		p.LastConditional = nil
		p.ConditionalBinding = Binding{}
		return
	}
	if p.ConditionalBinding.Instance != "" && !p.ConditionalBinding.Matches(event.Binding) {
		for id := range p.ConditionalAlerts {
			notices.DiscardNotices(ConditionNotice, id)
		}
		clear(p.ConditionalAlerts)
	}
	p.ConditionalBinding = event.Binding
	copy := event
	p.LastConditional = &copy
	for _, alert := range p.ConditionalAlerts {
		p.evaluateConditionalAlert(alert, event, notices)
	}
}

func (p *PilotPolicy) evaluateConditionalAlert(alert *ConditionalAlert, event ConditionalObservation, notices NoticeSink) {
	if !alert.Binding.Matches(event.Binding) {
		return
	}
	message := ""
	switch alert.Kind {
	case "eta":
		for _, destination := range event.Destinations {
			if destination.ID == alert.Destination {
				message = kikiapp.ETAAnnouncement(destination.ID, destination.Label, destination.ETASeconds, alert.threshold)
				if message != "" {
					break
				}
			}
		}
	case "fuel":
		message = kikiapp.FuelAnnouncement(event.FuelLB, alert.threshold)
	case "warning":
		message = kikiapp.WarningAnnouncement(&alert.KnownWarnings, event.WarningStates)
	}
	if message == "" {
		return
	}
	notices.QueueNotice(Notice{Group: ConditionNotice, ID: alert.ID, Text: message})
	if alert.Kind != "warning" {
		// Keep the completed alert until speech is delivered or explicitly canceled.
		alert.Kind = "completed"
	}
}

// NoticeDelivered removes a completed one-shot alert after its notice is selected for output.
func (p *PilotPolicy) NoticeDelivered(group, id string) {
	if alert := p.ConditionalAlerts[id]; group == ConditionNotice && alert != nil && alert.Kind == "completed" {
		delete(p.ConditionalAlerts, id)
	}
}
