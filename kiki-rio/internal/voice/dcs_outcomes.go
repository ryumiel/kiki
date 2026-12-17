package voice

import (
	"encoding/json"
	"slices"
	"time"
)

const maxDCSOutcomes = 128
const dcsOutcomeLifetime = time.Minute

type dcsOutcomeRecord struct {
	at              time.Time
	wire            object
	manualProtected bool
}

func (s *voiceService) expireOutcomes(now time.Time) {
	s.outcomes = slices.DeleteFunc(s.outcomes, func(record dcsOutcomeRecord) bool {
		return now.Sub(record.at) >= dcsOutcomeLifetime
	})
}

func (s *voiceService) settleDCSOutcome(event dcsToolResult) {
	if event.reserved {
		s.pendingOutcomes--
	}
	trace, _ := event.result["trace_id"].(string)
	intent, _ := event.result["intent"].(string)
	if intent == "" && event.call != nil {
		var arguments struct {
			Intent string `json:"intent"`
		}
		if json.Unmarshal([]byte(event.call.Arguments), &arguments) == nil {
			intent = arguments.Intent
		}
		if intent == "" {
			intent = event.call.Name
		}
	}
	if trace == "" || intent == "" {
		return
	}
	outcome, _ := event.result["outcome"].(string)
	if outcome == "blocked" {
		outcome = "rejected"
	}
	reason, _ := event.result["reason"].(string)
	if reason == "" {
		reason, _ = event.result["blocked_reason"].(string)
	}
	if !safeOutcomeReason(reason) {
		reason = outcome
	}
	record := object{"operation_id": event.operation.state.id, "trace_id": trace,
		"intent_id": intent, "result": outcome, "reason": reason}
	now := time.Now()
	s.expireOutcomes(now)
	origin := event.operation.origin
	manualProtected := origin != nil && origin.manualAuthenticated
	s.outcomes = append(s.outcomes, dcsOutcomeRecord{at: now, wire: record, manualProtected: manualProtected})
	if manualProtected && (origin.manualAuthority == nil || origin.manualAuthority.Err() != nil || s.current != origin) {
		return
	}
	if origin := event.operation.origin; origin != nil {
		if owned := supervisedVoiceOwner(origin.conn); owned != nil && owned.ctx.Err() != nil {
			return
		}
	}
	message := object{"type": "outcome", "record": record}
	conversation := event.operation.sharedID
	if event.generation != nil {
		conversation = event.generation.tools.Owner.Conversation()
	}
	if conversation != "" && conversation == s.shared.ID() {
		s.publishSharedRecord(message)
	}
	if p := s.current; p != nil && event.generation != nil && p == event.generation.origin && p.hello && !p.shared {
		if err := p.send(message); err != nil {
			s.detach(p)
		}
	}
}

func safeOutcomeReason(reason string) bool {
	if reason == "" || len(reason) > 128 {
		return false
	}
	for _, ch := range reason {
		if ch != '_' && (ch < 'a' || ch > 'z') && (ch < 'A' || ch > 'Z') && (ch < '0' || ch > '9') {
			return false
		}
	}
	return true
}

func (s *voiceService) outcomeSnapshot(c command, manualAuthenticated bool) object {
	s.expireOutcomes(time.Now())
	operation := c.data["operation_id"]
	records := []object{}
	for _, record := range s.outcomes {
		if record.wire["operation_id"] == operation && (!record.manualProtected || manualAuthenticated) {
			records = append(records, record.wire)
		}
	}
	retention := "not_retained"
	if len(records) > 0 {
		retention = "retained"
	}
	return object{"type": "outcomes_snapshot", "request_id": c.data["request_id"],
		"operation_id": operation, "retention": retention, "records": records}
}
