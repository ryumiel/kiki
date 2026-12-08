package voice

import (
	"context"
	"testing"
)

func checklistStatus(session, step string, index float64) object {
	return object{"status": "active", "session_id": session, "checklist_id": "CHK.TEST", "current_step": step, "step_index": index}
}

func TestChecklistNarrationResumesOnlyTheSameCoreItem(t *testing.T) {
	op := &voiceOperation{ctx: context.Background()}
	s := &voiceService{operation: op, generation: &generation{token: 1}}
	execute := &dcsToolCall{Name: "execute_checklist"}
	query := &dcsToolCall{Name: "query_checklist_status"}
	initial := checklistStatus("session-1", "Test item", 0)
	s.recordChecklistStatus(op, execute, object{"outcome": "executed", "checklist": initial})
	if result := s.handleChecklistNarration(op, "pause_checklist_narration", object{}); result["result"] != "paused" {
		t.Fatal(result)
	}
	if result := s.handleChecklistNarration(op, "resume_checklist_narration", object{}); result["result"] != "needs_checklist_status" {
		t.Fatal(result)
	}
	s.recordChecklistStatus(op, query, object{"outcome": "executed", "data": initial})
	if result := s.handleChecklistNarration(op, "resume_checklist_narration", object{}); result["result"] != "resumed" || result["current_step"] != "Test item" {
		t.Fatal(result)
	}
	if result := s.handleChecklistNarration(op, "resume_checklist_narration", object{}); result["result"] != "not_paused" {
		t.Fatal(result)
	}
}

func TestChecklistNarrationRejectsChangedSessionOrItem(t *testing.T) {
	for _, replacement := range []object{
		checklistStatus("session-2", "Test item", 0),
		checklistStatus("session-1", "Next item", 1),
		{"status": "completed"},
	} {
		op := &voiceOperation{ctx: context.Background()}
		s := &voiceService{operation: op, generation: &generation{token: 1}}
		s.recordChecklistStatus(op, &dcsToolCall{Name: "execute_checklist"}, object{"outcome": "executed", "checklist": checklistStatus("session-1", "Test item", 0)})
		s.handleChecklistNarration(op, "pause_checklist_narration", object{})
		s.recordChecklistStatus(op, &dcsToolCall{Name: "query_checklist_status"}, replacement)
		if result := s.handleChecklistNarration(op, "resume_checklist_narration", object{}); result["result"] != "checklist_changed" {
			t.Fatalf("replacement %v returned %v", replacement, result)
		}
	}
}

func TestChecklistNarrationUnavailableReadDoesNotAuthorizeResume(t *testing.T) {
	op := &voiceOperation{ctx: context.Background()}
	s := &voiceService{operation: op, generation: &generation{token: 1}}
	s.recordChecklistStatus(op, &dcsToolCall{Name: "execute_checklist"}, object{"outcome": "executed", "data": object{"checklist": checklistStatus("session", "Test item", 0)}})
	s.handleChecklistNarration(op, "pause_checklist_narration", object{})
	s.recordChecklistStatus(op, &dcsToolCall{Name: "query_checklist_status"}, object{"outcome": "unavailable"})
	if result := s.handleChecklistNarration(op, "resume_checklist_narration", object{}); result["result"] != "needs_checklist_status" {
		t.Fatal(result)
	}
}

func TestChecklistResumeRejectsEarlierTurnVerification(t *testing.T) {
	op := &voiceOperation{ctx: context.Background()}
	s := &voiceService{operation: op, generation: &generation{token: 1}}
	item := checklistStatus("session", "Test item", 0)
	s.recordChecklistStatus(op, &dcsToolCall{Name: "execute_checklist"}, object{"outcome": "executed", "checklist": item})
	s.handleChecklistNarration(op, "pause_checklist_narration", object{})
	s.recordChecklistStatus(op, &dcsToolCall{Name: "query_checklist_status"}, item)
	s.generation = &generation{token: 2}
	if got := s.handleChecklistNarration(op, "resume_checklist_narration", object{}); got["result"] != "needs_checklist_status" {
		t.Fatal(got)
	}
}
