package conditions

import "github.com/ryumiel/kiki/kiki-rio/internal/voiceruntime"

type object = map[string]any

var Tools = []object{
	voiceruntime.FunctionDescriptor("set_condition_alert", "Ask Rio to notify the pilot when the specified destination ETA or fuel threshold is reached, or when a new warning appears. threshold means seconds for ETA and pounds for fuel. For an ETA alert, omit destination_id to use the currently selected destination, or supply an exact Core destination ID. To replace an alert, supply its alert_id.", object{
		"kind":           object{"type": "string", "enum": []string{"eta", "fuel", "warning"}},
		"destination_id": object{"type": "string", "minLength": 1, "maxLength": 128},
		"threshold":      object{"type": "number", "minimum": 0},
		"alert_id":       object{"type": "string", "minLength": 1, "maxLength": 128},
	}, "kind"),
	voiceruntime.FunctionDescriptor("cancel_condition_alert", "Cancel a Rio alert by its alert ID.", object{
		"alert_id": object{"type": "string", "minLength": 1, "maxLength": 128},
	}, "alert_id"),
}

func IsTool(name string) bool {
	return name == "set_condition_alert" || name == "cancel_condition_alert"
}

// WatchedDestinations supplies IDs for checking membership on a fresh Snapshot.
func (e *Evaluator) WatchedDestinations() []string {
	var ids []string
	for _, w := range e.active {
		if w.kind == "eta" && !w.matched {
			ids = append(ids, w.target)
		}
	}
	return ids
}
