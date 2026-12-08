package voice

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"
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

func TestDirectResumeQualifiesChecklistReadAndSpeech(t *testing.T) {
	mission := "mission"
	baseline := coreContext{Observation: "obs", Binding: coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}}
	baseline.Lifecycle.Status = "active"
	var available atomic.Bool
	endpoint := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !available.Load() {
			http.Error(w, "offline", http.StatusServiceUnavailable)
			return
		}
		json.NewEncoder(w).Encode(baseline)
	}))
	defer endpoint.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(endpoint.URL, "http"), endpoint.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	for _, fresh := range []bool{false, true} {
		available.Store(fresh)
		ctx := t.Context()
		call := &dcsToolCall{Name: "query_checklist_status", Arguments: "{}", CallID: "resume-read", coreDescriptor: object{"readOnly": true}}
		status := checklistStatus("checklist", "Test item", 0)
		turn := &dcsTurn{ctx: ctx, route: route, readResults: map[string]ownedDCSRead{call.CallID: {name: call.Name, arguments: "{}", deadline: time.Now().Add(time.Second), result: status, observation: &dcsObservation{ctx: baseline}}}}
		op := &voiceOperation{ctx: ctx}
		g := &generation{dcs: turn, checklistStatusCall: call}
		service := &voiceService{ctx: ctx, operation: op, events: make(chan any, 1)}
		service.dispatchDCSTool(g, call)
		service.workers.Wait()
		result := (<-service.events).(dcsToolResult).result
		if !fresh {
			if result["outcome"] != "unavailable" || result["current_step"] != nil {
				t.Fatalf("stale read released: %v", result)
			}
			continue
		}
		if result["current_step"] != "Test item" || turn.observed.Load() == nil {
			t.Fatalf("read observation lost: %v", result)
		}
		available.Store(false)
		withdrawn := false
		checkRealtimeDCSObservation(realtimeCreate{dcs: turn, rioResult: true}, providerFact{}, func(f providerFact) bool { withdrawn = f.kind == factDCSObservationWithdrawn; return true })
		if !withdrawn {
			t.Fatal("resumed speech outlived its Core observation")
		}
	}
}
