package kikiapp

import (
	_ "embed"
	"encoding/json"
	"fmt"
	"strings"
)

//go:embed core_interaction.txt
var coreInteractionText string

var coreInteractionPolicy = strings.ReplaceAll(strings.TrimRight(coreInteractionText, "\r\n"), "\r\n", "\n")

type DCSContext struct {
	Personal        bool
	Preferences     map[string]any
	Publication     *string
	CockpitIdentity map[string]any
	Actions         bool
	Routing         map[string]any
}

func DCSInstructions(turn DCSContext) string {
	policy := coreInteractionPolicy

	if turn.Personal {
		policy = PersonalInstructions
	}
	if turn.Preferences["user_profile"] != nil || turn.Preferences["ai_persona"] != nil {
		policy += "\n" + personalToolPolicy
	}
	for _, preference := range []struct{ key, title string }{{"user_profile", "User profile"}, {"ai_persona", "AI persona"}} {
		if value, _ := turn.Preferences[preference.key].(string); value != "" {
			policy += "\n" + preference.title + ":\n" + value
		}
	}

	switch {
	case turn.Publication != nil:
		policy += *turn.Publication + "\nUse the capture device for unspecified device requests. Use a different device only when explicitly named. Clarify ambiguous requests."
	case turn.CockpitIdentity != nil:
		raw, _ := json.Marshal(turn.CockpitIdentity)
		policy += "\nCurrent cockpit context identity: " + string(raw)
	default:
		policy += "\nCurrent cockpit context is unavailable."
	}
	// A client-supplied hint can inform a read-only conversation. Keep it
	// out of action-capable provider turns so the model cannot echo it into
	// a command as if the route had independently established the target.
	if turn.Actions || turn.Routing == nil {
		return policy
	}
	raw, _ := json.Marshal(turn.Routing)
	return policy + "\nUnverified routing hint for this read-only utterance: " + string(raw)
}

func MissionTransition(changes uint64) string {
	return fmt.Sprintf("DCS flight context update: %d mission or player transition(s) occurred since the previous conversation turn. Earlier flight observations and action results refer to earlier flight contexts. Use fresh Core queries and current pilot instructions for the current context.", changes)
}

func AllowReadContinuation(reason any, sequence, limit uint8) bool {
	return reason != "read_budget_exceeded" && sequence < limit
}
