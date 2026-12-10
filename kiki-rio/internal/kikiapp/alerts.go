package kikiapp

import (
	"fmt"
	"slices"
	"strings"
)

func ETAAnnouncement(id, label string, seconds *float64, threshold float64) string {
	if !thresholdReached(seconds, threshold) {
		return ""
	}
	if label == "" {
		label = id
	}
	return fmt.Sprintf("Estimated time to %s is about %.1f minutes.", label, *seconds/60)
}

func FuelAnnouncement(pounds *float64, threshold float64) string {
	if !thresholdReached(pounds, threshold) {
		return ""
	}
	return fmt.Sprintf("Fuel is %.0f pounds, at or below your requested threshold.", *pounds)
}

func thresholdReached(value *float64, threshold float64) bool {
	return value != nil && *value >= 0 && *value <= threshold
}

// WarningAnnouncement applies a partial observation to this alert's baseline.
// A warning becomes eligible only when a known inactive value turns active.
func WarningAnnouncement(knownWarnings *map[string]bool, states map[string]bool) string {
	if len(states) == 0 {
		return ""
	}
	if *knownWarnings == nil {
		*knownWarnings = make(map[string]bool)
	}
	var activated []string
	for warning, active := range states {
		previous, known := (*knownWarnings)[warning]
		if known && !previous && active {
			activated = append(activated, warning)
		}
		(*knownWarnings)[warning] = active
	}
	if len(activated) == 0 {
		return ""
	}
	slices.Sort(activated)
	return "New warning: " + strings.Join(activated, ", ") + "."
}
