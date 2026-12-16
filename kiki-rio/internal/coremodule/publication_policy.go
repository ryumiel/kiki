package coremodule

import "github.com/ryumiel/kiki/kiki-rio/internal/corewire"

func LegacyPublicationHint(purpose any, name string) string {
	switch purpose {
	case "mission_time":
		return "\nUse " + name + " for mission time and unspecified time in this mission. Report only verified clock values."
	case "flight_status":
		return "\nUse " + name + " for flight status and unspecified status in this mission."
	}
	return ""
}

func LegacyPublicationPurpose(value any) (string, bool) {
	purpose, ok := value.(string)
	return purpose, ok && (purpose == "mission_time" || purpose == "flight_status")
}

// ProjectRelayResult shapes the module output after shared receipt and proof
// validation. Preserve Core's explicit outcome alongside the relay outcome.
func ProjectRelayResult(descriptor, result, data object) object {
	if descriptor["readOnly"] != true {
		if outcome, ok := data["outcome"].(string); ok && (outcome == "blocked" || outcome == "queued" || outcome == "executed") {
			result["outcome"] = outcome
			if reason, ok := data["blocked_reason"].(string); ok {
				result["reason"] = reason
			}
			if id, ok := data["trace_id"].(string); ok && id != "" {
				result["trace_id"] = id
			}
		}
	}
	if descriptor["readOnly"] == true && !corewire.ValidQueryResult(descriptor, data) {
		return nil
	}
	return data
}
