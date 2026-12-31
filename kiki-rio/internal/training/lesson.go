// Package training admits finalized turns for one pinned exercise.
package training

import "strings"

type Snapshot struct{ Revision string }

// Exercise lives on Rio's service loop. Tokens increase across voice handoffs.
// Only the provider conversation retains dialogue.
type Exercise struct{ last uint64 }

func (e *Exercise) Admit(token uint64, text string) bool {
	if token <= e.last || strings.TrimSpace(text) == "" {
		return false
	}
	e.last = token
	return true
}
