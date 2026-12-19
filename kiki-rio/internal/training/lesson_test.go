package training

import (
	"strings"
	"testing"
)

var (
	material  = Snapshot{Revision: "revision A"}
	brief     = Decision{Action: Brief, Line: "lesson briefing"}
	clearance = Decision{Action: Clear, Line: "Cleared for departure."}
	finish    = Decision{Action: Finish, Line: "Correct readback. Training complete."}
)

func start(t *testing.T) (*Job, LessonID) {
	t.Helper()
	j := new(Job)
	id, ok := j.Start(Scope{"one", 1}, material)
	if !ok {
		t.Fatal("Start failed")
	}
	if duplicate, ok := j.Start(Scope{"one", 1}, material); ok || duplicate != id {
		t.Fatal("duplicate Start")
	}
	return j, id
}

func input(t *testing.T, j *Job, id LessonID, turn uint64) Response {
	t.Helper()
	r := Request{id, turn, turn + 10}
	response, ok := j.Input(r, "same answer")
	if !ok {
		t.Fatal("rejected turn", turn)
	}
	if dup, ok := j.Input(r, "changed"); ok || dup != response {
		t.Fatal("duplicate turn")
	}
	return response
}

func hear(t *testing.T, j *Job, r Response, d Decision, want Stage) {
	t.Helper()
	if j.Played(r) || !j.Final(r, d) || j.Final(r, d) || j.active.stage != r.Stage {
		t.Fatal("invalid final or premature advance")
	}
	other := r
	other.ID++
	if j.Played(other) || !j.Played(r) || j.active.stage != want || j.Played(r) || j.Final(r, d) {
		t.Fatal("incorrect playback credit", want)
	}
}

func TestLessonRetryAndReview(t *testing.T) {
	j, id := start(t)
	p := input(t, j, id, 1)
	if _, ok := j.Review(id); ok || p.Attempt != 0 {
		t.Fatal("graded before briefing")
	}
	hear(t, j, p, brief, InitialCall)
	first := input(t, j, id, 2)
	if j.Final(first, finish) || j.Final(first, Decision{Action: Clear, Line: "  "}) {
		t.Fatal("skipped stage or accepted blank speech")
	}
	hear(t, j, first, Decision{Action: Clarify, Line: "Please repeat."}, InitialCall)
	retry := input(t, j, id, 3)
	if retry.Attempt != 2 || !j.Assess(first, "late") || j.Assess(first, "overwrite") {
		t.Fatal("attempt isolation")
	}
	if a, _ := j.Review(id); a.Assessment != "" || a.Answer != "same answer" || a.Material != material || a.Stage != InitialCall {
		t.Fatal(a)
	}
	hear(t, j, retry, clearance, Readback)
	last := input(t, j, id, 4)
	if j.Final(last, Decision{Action: Finish, Line: ""}) {
		t.Fatal("empty completion")
	}
	hear(t, j, last, finish, Complete)
	if _, ok := j.Input(Request{id, 5, 15}, "again"); ok || !j.Assess(last, "feedback") {
		t.Fatal("completion lost review")
	}
	if a, ok := j.Review(id); !ok || a.Attempt != 3 || a.Assessment != "feedback" || a.Stage != Readback {
		t.Fatal(a)
	}
}

func TestRepeatAfterInterruption(t *testing.T) {
	j, id := start(t)
	for i, d := range []Decision{brief, clearance, finish} {
		d.Slow = true
		r := input(t, j, id, uint64(i*2+1))
		if j.Pending(id) || !j.Final(r, d) || !j.Interrupt(r) || j.Played(r) || !j.Pending(id) || j.Pending(LessonID{}) {
			t.Fatal("stale credit")
		}
		retry := input(t, j, id, r.Turn+1)
		if got, ok := j.Repeat(retry); !ok || got != d || retry.Attempt != r.Attempt || j.Played(r) || j.Interrupt(r) || j.Assess(retry, "duplicate") {
			t.Fatal("repeat lost original attempt")
		}
		hear(t, j, retry, d, Stage(i+1))
		if j.Pending(id) {
			t.Fatal("completed instruction still pending")
		}
	}
}

func TestRetireOffline(t *testing.T) {
	for _, end := range []string{"end", "restart", "close"} {
		j, id := start(t)
		hear(t, j, input(t, j, id, 1), brief, InitialCall)
		r := input(t, j, id, 2)
		if !j.Final(r, clearance) {
			t.Fatal("clearance")
		}
		switch end {
		case "end":
			j.End(id)
		case "restart":
			j.RestartConversation()
		case "close":
			j.Close()
		}
		if _, ok := j.Start(Scope{"one", 1}, material); ok {
			t.Fatal("replayed start")
		}
		next, ok := j.Start(Scope{"two", 1}, material)
		if ok != (end != "close") || next == id || j.Pending(id) || j.Pending(next) || j.Played(r) || j.Assess(r, "late") {
			t.Fatal("restored old lesson")
		}
	}
}

func TestMalformedInstructionRetry(t *testing.T) {
	for _, bad := range []string{"Runway\x00 Left", "\x00"} {
		j, id := start(t)
		for i, d := range []Decision{brief, clearance, finish} {
			r := input(t, j, id, uint64(2*i+1))
			malformed := d
			malformed.Line = bad
			if j.Final(r, malformed) || j.Pending(id) || !j.Interrupt(r) {
				t.Errorf("invalid instruction retained at stage %v, bytes %d", r.Stage, len(bad))
				break
			}
			hear(t, j, input(t, j, id, r.Turn+1), d, Stage(i+1))
		}
	}
}

func TestClarificationLimit(t *testing.T) {
	j, id := start(t)
	r := input(t, j, id, 1)
	if !j.Interrupt(r) || j.Final(r, brief) {
		t.Fatal("retired model result")
	}
	hear(t, j, input(t, j, id, 2), brief, InitialCall)
	r = input(t, j, id, 3)
	for _, line := range []string{" ", string([]byte{0xff}), strings.Repeat("가", 1601)} {
		if j.Final(r, Decision{Action: Clarify, Line: line}) {
			t.Fatal("malformed clarification")
		}
	}
	hear(t, j, r, Decision{Action: Clarify, Line: strings.Repeat("가", 1600)}, InitialCall)
}
