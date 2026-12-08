package voice

import (
	"fmt"
	"math"
	"slices"
	"strings"
)

type conditionalDestination struct {
	id, label  string
	etaSeconds *float64
}

type conditionalObservation struct {
	operation            *voiceOperation
	binding              coreBinding
	destinations         []conditionalDestination
	currentDestinationID *string
	omittedCount         int
	unavailable          bool
	fuelLB               *float64
	warnings             []string
	warningStates        map[string]bool
}

type conditionalAlert struct {
	id, kind, destination string
	threshold             float64
	binding               coreBinding
	knownWarnings         map[string]bool
	warningsComplete      bool
}

var conditionalAlertTools = []object{
	dcsTool("set_condition_alert", "Ask Rio to notify the pilot when the specified destination ETA or fuel threshold is reached, or when a new warning appears. threshold means seconds for ETA and pounds for fuel. For an ETA alert, omit destination_id to use the currently selected destination, or supply an exact Core destination ID. To replace an alert, supply its alert_id.", object{
		"kind":           enum("eta", "fuel", "warning"),
		"destination_id": object{"type": "string", "minLength": 1, "maxLength": 128},
		"threshold":      object{"type": "number", "minimum": 0},
		"alert_id":       object{"type": "string", "minLength": 1, "maxLength": 128},
	}, "kind"),
	dcsTool("cancel_condition_alert", "Cancel a Rio alert by its alert ID.", object{
		"alert_id": object{"type": "string", "minLength": 1, "maxLength": 128},
	}, "alert_id"),
}

func isConditionalTool(name string) bool {
	return name == "set_condition_alert" || name == "cancel_condition_alert"
}

func isRioLocalTool(name string) bool {
	return isRealTimerTool(name) || isConditionalTool(name)
}

func (s *voiceService) handleConditionalAlert(op *voiceOperation, name string, args object) object {
	if op == nil || s.operation != op || op.ctx.Err() != nil {
		return object{"result": "unavailable"}
	}
	if name == "cancel_condition_alert" {
		id, ok := args["alert_id"].(string)
		if !ok || id == "" || !fields(args, "alert_id", "") {
			return object{"result": "invalid"}
		}
		if _, exists := op.conditionalAlerts[id]; !exists {
			return object{"result": "not_found"}
		}
		delete(op.conditionalAlerts, id)
		op.discardConditionalSpeech(id)
		return object{"result": "ok", "alert_id": id}
	}
	if name != "set_condition_alert" || !fields(args, "kind", "destination_id threshold alert_id") {
		return object{"result": "invalid"}
	}
	kind, _ := args["kind"].(string)
	id, hasID := args["alert_id"].(string)
	if _, supplied := args["alert_id"]; supplied && (!hasID || id == "" || len(id) > 128) {
		return object{"result": "invalid"}
	}
	if op.lastConditional == nil || !op.lastConditional.binding.matches(op.lastConditional.binding) {
		return object{"result": "unavailable"}
	}
	destination, hasDestination := args["destination_id"].(string)
	if _, supplied := args["destination_id"]; supplied && !hasDestination {
		return object{"result": "invalid"}
	}
	if kind == "eta" && !hasDestination && op.lastConditional.currentDestinationID != nil {
		destination, hasDestination = *op.lastConditional.currentDestinationID, true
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
		var matches []conditionalDestination
		for _, candidate := range op.lastConditional.destinations {
			if candidate.id == destination {
				matches = []conditionalDestination{candidate}
				break
			}
			if strings.EqualFold(strings.TrimSpace(candidate.label), strings.TrimSpace(destination)) && candidate.label != "" {
				matches = append(matches, candidate)
			}
		}
		if len(matches) != 1 {
			alternatives := make([]object, 0, len(matches))
			for _, candidate := range matches {
				alternatives = append(alternatives, object{"id": candidate.id, "label": candidate.label})
			}
			if len(matches) == 0 {
				return object{"result": "unknown_destination", "omitted_count": op.lastConditional.omittedCount}
			}
			return object{"result": "ambiguous_destination", "alternatives": alternatives}
		}
		destination = matches[0].id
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
		if _, exists := op.conditionalAlerts[id]; !exists {
			return object{"result": "not_found"}
		}
		op.discardConditionalSpeech(id)
	} else {
		id = newConversationID()
	}
	if op.conditionalAlerts == nil {
		op.conditionalAlerts = make(map[string]*conditionalAlert)
	}
	alert := &conditionalAlert{id: id, kind: kind, destination: destination, threshold: threshold, binding: op.lastConditional.binding}
	op.conditionalAlerts[id] = alert
	s.evaluateConditionalAlert(op, alert, *op.lastConditional)
	return object{"result": "ok", "alert_id": id}
}

func (op *voiceOperation) discardConditionalSpeech(id string) {
	pending := op.pendingTimerSpeech[:0]
	for _, event := range op.pendingTimerSpeech {
		if event.kind != "condition" || event.timerID != id {
			pending = append(pending, event)
		}
	}
	op.pendingTimerSpeech = pending
}

func (s *voiceService) onConditionalObservation(event conditionalObservation) {
	op := s.operation
	if op == nil || event.operation != op {
		return
	}
	if event.unavailable {
		op.lastConditional = nil
		return
	}
	if !event.binding.matches(event.binding) {
		for id := range op.conditionalAlerts {
			op.discardConditionalSpeech(id)
		}
		clear(op.conditionalAlerts)
		op.lastConditional = nil
		op.conditionalBinding = coreBinding{}
		return
	}
	if op.conditionalBinding.Instance != "" && !op.conditionalBinding.matches(event.binding) {
		for id := range op.conditionalAlerts {
			op.discardConditionalSpeech(id)
		}
		clear(op.conditionalAlerts)
	}
	op.conditionalBinding = event.binding
	copy := event
	op.lastConditional = &copy
	for _, alert := range op.conditionalAlerts {
		s.evaluateConditionalAlert(op, alert, event)
	}
}

func (s *voiceService) evaluateConditionalAlert(op *voiceOperation, alert *conditionalAlert, event conditionalObservation) {
	if !alert.binding.matches(event.binding) {
		return
	}
	message := ""
	switch alert.kind {
	case "eta":
		for _, destination := range event.destinations {
			if destination.id == alert.destination && destination.etaSeconds != nil && *destination.etaSeconds <= alert.threshold && *destination.etaSeconds >= 0 && !math.IsNaN(*destination.etaSeconds) {
				label := destination.label
				if label == "" {
					label = destination.id
				}
				message = fmt.Sprintf("Estimated time to %s is about %.1f minutes.", label, *destination.etaSeconds/60)
				break
			}
		}
	case "fuel":
		if event.fuelLB != nil && *event.fuelLB <= alert.threshold && *event.fuelLB >= 0 && !math.IsNaN(*event.fuelLB) {
			message = fmt.Sprintf("Fuel is %.0f pounds, at or below your requested threshold.", *event.fuelLB)
		}
	case "warning":
		if event.warningStates == nil && event.warnings == nil {
			return
		}
		if alert.knownWarnings == nil {
			alert.knownWarnings = make(map[string]bool)
		}
		states := event.warningStates
		if states == nil {
			states = make(map[string]bool, len(alert.knownWarnings)+len(event.warnings))
			for id := range alert.knownWarnings {
				states[id] = false
			}
			for _, id := range event.warnings {
				states[id] = true
			}
		}
		var added []string
		for warning, active := range states {
			previous, known := alert.knownWarnings[warning]
			if !known && event.warningStates == nil && alert.warningsComplete {
				known = true
			}
			if known && !previous && active {
				added = append(added, warning)
			}
			alert.knownWarnings[warning] = active
		}
		if event.warningStates == nil {
			alert.warningsComplete = true
		}
		if len(added) != 0 {
			slices.Sort(added)
			message = "New warning: " + strings.Join(added, ", ") + "."
		}
	}
	if message == "" {
		return
	}
	op.pendingTimerSpeech = append(op.pendingTimerSpeech, timerExpired{operation: op, timerID: alert.id, kind: "condition", reminder: message})
	if alert.kind != "warning" {
		// Keep the completed alert until speech is delivered or explicitly canceled.
		alert.kind = "completed"
	}
}

func (t *dcsTurn) offersConditionAlerts() bool {
	if t == nil || t.commonOnly {
		return false
	}
	if t.catalog != nil {
		return t.catalog.mission
	}
	baseline := t.baseline.Load()
	return baseline != nil && baseline.usable()
}
