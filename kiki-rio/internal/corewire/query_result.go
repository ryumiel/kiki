package corewire

import (
	"math"
	"slices"
	"strings"
	"time"
)

// ValidQueryResult checks the public result after transport proof validation.
// The captured descriptor selects clock validation even for provider aliases.
func ValidQueryResult(descriptor, output map[string]any) bool {
	data, ok := output["data"].(map[string]any)
	if !ok || data == nil || len(output) != 2 {
		return false
	}
	clock := descriptor["purpose"] == "mission_time" || descriptor["id"] == "query_mission_time"
	switch output["status"] {
	case "stale", "unavailable":
		return len(data) == 0
	case "current":
		if len(data) == 0 || clock && len(data) != 5 {
			return false
		}
	case "partial":
		if len(data) == 0 || clock && len(data) >= 5 {
			return false
		}
	default:
		return false
	}
	if !clock {
		id, _ := descriptor["id"].(string)
		allowed := strings.Fields(queryKeys[id])
		for key := range data {
			if len(allowed) > 0 && !slices.Contains(allowed, key) {
				return false
			}
		}
		return true
	}
	for key, value := range data {
		layout := "15:04:05"
		switch key {
		case "elapsed":
			seconds, ok := value.(float64)
			if !ok || seconds < 0 || math.IsInf(seconds, 0) || math.IsNaN(seconds) {
				return false
			}
			continue
		case "local_date", "zulu_date":
			layout = "2006-01-02"
		case "local", "zulu":
		default:
			return false
		}
		text, ok := value.(string)
		if parsed, err := time.Parse(layout, text); !ok || err != nil || parsed.Format(layout) != text {
			return false
		}
	}
	return true
}

// Use the publication ID of the capability, never the provider's alias.
const pageKeys = "kind limitations omitted_count next_cursor "

var queryKeys = map[string]string{
	"query_flight_state":          "readings summary",
	"query_checklist_status":      "status session_id checklist_id current_step step_index",
	"query_cockpit":               pageKeys + "aircraft_id profile_revision readings candidates",
	"query_navigation":            pageKeys + "ownship references geometry",
	"query_mission":               pageKeys + "mission_id reference_revision section title theatre multiplayer briefing_available details_available meaning excerpt byte_offset excerpt_complete",
	"query_radio_history":         pageKeys + "records core_instance_id high_watermark oldest_retained_sequence evaluated_mono_ms coverage",
	"query_f14_display_status":    "wcs tid scan",
	"query_f14_stores":            "stations cannon_shells",
	"list_f14_navigation_points":  "availability cockpit_readout_availability slots",
	"query_f14_navigation_status": "ins jester_entry steering",
}
