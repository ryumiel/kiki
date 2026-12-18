package lifecycle

import (
	"maps"
	"slices"
	"time"
)

type memoryOutcome struct {
	ID   string `json:"id"`
	Code string `json:"code"`
}

type memoryReport struct {
	Type     string          `json:"type"`
	Version  int             `json:"version"`
	Instance string          `json:"instance"`
	State    string          `json:"state"`
	Results  []memoryOutcome `json:"results"`
}

// Store only registration IDs and closed outcome codes, never Git diagnostics.
func (s *service) recordMemoryStartup(results map[string]string) {
	rows := make([]memoryOutcome, 0, len(results))
	for _, id := range slices.Sorted(maps.Keys(results)) {
		code := results[id]
		switch code {
		case "local_only", "sync_failed", "origin_unavailable", "diverged", "local_ahead",
			"up_to_date", "pulled", "branch_mismatch", "dirty_checkout", "checkout_blocked",
			"held", "timeout", "cancelled", "unavailable":
		default:
			code = "unavailable"
		}
		rows = append(rows, memoryOutcome{id, code})
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.memoryStartup == nil {
		s.memoryStartup = rows
	}
}

func (s *service) sendMemoryStartup(c stream) {
	s.mu.Lock()
	rows, ready := s.memoryStartup, s.state == "ready"
	s.mu.Unlock()
	if !ready || c.SetDeadline(time.Now().Add(messageTimeout)) != nil {
		return
	}
	reply := memoryReport{"memorystartup", wireVersion, s.instance, "complete", []memoryOutcome{}}
	if rows == nil {
		reply.State = "pending"
	} else {
		// At most 64 ASCII bytes per ID. Even a full page fits one frame.
		const page = 512
		for len(rows) > page {
			reply.State, reply.Results = "more", rows[:page]
			if writeFrame(c, reply) != nil {
				return
			}
			rows = rows[page:]
		}
		reply.State, reply.Results = "complete", rows
	}
	_ = writeFrame(c, reply)
}
