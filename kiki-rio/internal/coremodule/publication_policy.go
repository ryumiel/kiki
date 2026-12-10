package coremodule

import "time"

func LegacyPublicationHint(purpose any, name string) string {
	switch purpose {
	case "mission_time":
		return "\nUse " + name + " for mission time and unspecified time in this mission."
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
	if descriptor["purpose"] == "mission_time" {
		return publishedClockOutput(data)
	}
	return data
}

func publishedClockOutput(output object) object {
	switch output["status"] {
	case "current":
		display, ok := output["display"].(string)
		if parsed, err := time.Parse("15:04:05", display); ok && len(output) == 2 && err == nil && parsed.Format("15:04:05") == display {
			return output
		}

	case "stale", "unavailable":
		if len(output) == 1 {
			return output
		}
	}
	return object{"status": "unavailable"}
}
