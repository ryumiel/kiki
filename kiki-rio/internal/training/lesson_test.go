package training

import (
	"strings"
	"testing"
	"time"
)

var (
	material  = Snapshot{"revision A", "approved line", "final line"}
	now       = time.Unix(1000, 0)
	brief     = Decision{Action: Brief, Line: "lesson briefing"}
	clearance = Decision{Action: Clear, Line: material.Clearance}
	finish    = Decision{Action: Finish, Line: material.Completion}
)

func start(t *testing.T) (*Job, LessonID) {
	t.Helper()
	j := new(Job)
	id, ok := j.Start(Scope{1, 1}, material)
	if !ok {
		t.Fatal("Start failed")
	}
	if duplicate, ok := j.Start(Scope{1, 1}, material); ok || duplicate != id {
		t.Fatal("duplicate Start")
	}
	j.SelectVoice("A", 1)
	return j, id
}

func input(t *testing.T, j *Job, id LessonID, turn uint64) Playback {
	t.Helper()
	r := Request{id, turn, turn + 10}
	response, ok := j.Input(r, "same answer")
	if !ok {
		t.Fatal("rejected turn", turn)
	}
	if dup, ok := j.Input(r, "changed"); ok || dup != response {
		t.Fatal("duplicate turn")
	}
	return Playback{response, turn, 50, j.epoch, turn + 100}
}

func admitFinal(j *Job, p Playback, d Decision, at time.Time) bool {
	return j.AdmitFinal(p, DirectorResult{Response: p.Response, Decision: d, Success: true}, at)
}

func hear(t *testing.T, j *Job, p Playback, d Decision, want Stage) {
	t.Helper()
	if !admitFinal(j, p, d, now) {
		t.Fatal("admission", p)
	}
	if j.Apply(p, Terminal, d, now) != Waiting || j.active.stage != p.Stage {
		t.Fatal("terminal alone advanced")
	}
	if j.Apply(p, FullPlayback, Decision{}, now) != Heard || j.active.stage != want {
		t.Fatal("missing transition", want)
	}
	if j.Apply(p, FullPlayback, Decision{}, now) != Ignored || j.Apply(p, Terminal, d, now) != Ignored {
		t.Fatal("duplicate credit")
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
	if admitFinal(j, first, finish, now) || admitFinal(j, first, Decision{Action: Clear, Line: "approved"}, now) {
		t.Fatal("skipped stage or approved partial line")
	}
	hear(t, j, first, Decision{Action: Clarify, Line: "Please repeat."}, InitialCall)
	retry := input(t, j, id, 3)
	if retry.Attempt != 2 || !j.Assess(first.Response, "late") || j.Assess(first.Response, "overwrite") {
		t.Fatal("attempt isolation")
	}
	if a, _ := j.Review(id); a.Assessment != "" || a.Answer != "same answer" || a.Material != material || a.Stage != InitialCall {
		t.Fatal(a)
	}
	hear(t, j, retry, clearance, Readback)
	last := input(t, j, id, 4)
	if admitFinal(j, last, Decision{Action: Finish, Line: "final"}, now) {
		t.Fatal("partial completion")
	}
	hear(t, j, last, finish, Complete)
	if _, ok := j.Input(Request{id, 5, 15}, "again"); ok || !j.Assess(last.Response, "feedback") {
		t.Fatal("completion lost review")
	}
	if a, ok := j.Review(id); !ok || a.Attempt != 3 || a.Assessment != "feedback" || a.Stage != Readback {
		t.Fatal(a)
	}
}

func TestBoundPlayback(t *testing.T) {
	j, id := start(t)
	p := input(t, j, id, 1)
	if !admitFinal(j, p, brief, now) {
		t.Fatal("brief")
	}
	for _, change := range []func(*Playback){
		func(q *Playback) { q.Lesson = LessonID{} }, func(q *Playback) { q.ID++ }, func(q *Playback) { q.Stage++ },
		func(q *Playback) { q.Attempt++ }, func(q *Playback) { q.Reservation++ }, func(q *Playback) { q.Operation++ },
		func(q *Playback) { q.Epoch++ }, func(q *Playback) { q.Turn++ }, func(q *Playback) { q.Output++ },
	} {
		q := p
		change(&q)
		if j.Apply(q, FullPlayback, Decision{}, now) != Ignored || j.Apply(q, Terminal, brief, now) != Ignored {
			t.Fatal("unbound fact", q)
		}
	}
	for range 2 {
		if j.Apply(p, FullPlayback, Decision{}, now) != Waiting || j.active.stage != Briefing {
			t.Fatal("playback alone advanced")
		}
	}
	if j.Apply(p, Terminal, brief, now) != Heard || j.active.stage != InitialCall {
		t.Fatal("reordered facts lost")
	}
}

func TestVoiceHandoff(t *testing.T) {
	j, id := start(t)
	j.SelectVoice("B", 2)
	j.Disconnect("A", 1)
	hear(t, j, input(t, j, id, 1), brief, InitialCall)
	old := input(t, j, id, 2)
	if !admitFinal(j, old, clearance, now) || j.Apply(old, Terminal, clearance, now) != Waiting || !j.Assess(old.Response, "retained") {
		t.Fatal("clearance")
	}
	j.Disconnect("B", 2)
	later := now.Add(24 * time.Hour)
	if j.Apply(old, Deadline, Decision{}, later) != Ignored || j.Apply(old, FullPlayback, Decision{}, later) != Ignored || admitFinal(j, old, clearance, later) {
		t.Fatal("offline playback")
	}
	if _, ok := j.Input(Request{id, 3, 13}, "repeat"); ok {
		t.Fatal("offline input")
	}
	j.SelectVoice("C", 3)
	if j.active.delivery != nil || j.active.stage != InitialCall {
		t.Fatal("automatic replay")
	}
	repeat := input(t, j, id, 3)
	if a, _ := j.Review(id); a.Assessment != "retained" || a.Material != material || repeat.Attempt != old.Attempt || len(j.active.attempts) != 1 {
		t.Fatal("graded repeat")
	}
	reused := repeat
	reused.Reservation = old.Reservation
	if admitFinal(j, reused, clearance, later) || !admitFinal(j, repeat, clearance, later) {
		t.Fatal("reservation reuse")
	}
	if j.Apply(old, FullPlayback, Decision{}, later) != Ignored || j.Apply(repeat, FullPlayback, Decision{}, later) != Waiting {
		t.Fatal("stale credit")
	}
	if j.Apply(repeat, Terminal, clearance, later) != Heard || j.active.stage != Readback {
		t.Fatal("repeat lost")
	}
	last := input(t, j, id, 4)
	if !admitFinal(j, last, finish, later) || j.Apply(old, FullPlayback, Decision{}, later) != Ignored || j.Apply(repeat, FullPlayback, Decision{}, later) != Ignored || j.Apply(last, Terminal, finish, later) != Waiting {
		t.Fatal("credit leaked")
	}
	j.Apply(last, Interrupted, Decision{}, later)
	if j.active.stage != Readback || j.Apply(last, FullPlayback, Decision{}, later) != Ignored {
		t.Fatal("interrupted completion")
	}
}

func TestRetireOffline(t *testing.T) {
	for _, reason := range []string{"end", "restart conversation", "end job", "restart Rio", "revoke instruction"} {
		t.Run(reason, func(t *testing.T) {
			j, id := start(t)
			hear(t, j, input(t, j, id, 1), brief, InitialCall)
			old := input(t, j, id, 2)
			if !admitFinal(j, old, clearance, now) {
				t.Fatal("clearance")
			}
			j.Disconnect("A", 1)
			scope := Scope{1, 2}
			switch reason {
			case "end", "revoke instruction":
				if !j.End(id) {
					t.Fatal("end")
				}
			case "restart conversation":
				j.RestartConversation()
				scope = Scope{2, 1}
			case "end job", "restart Rio":
				j.Close()
				if _, ok := j.Start(scope, material); ok {
					t.Fatal("closed job")
				}
				j = new(Job)
				scope = Scope{1, 1}
			}
			j.SelectVoice("A", 2)
			if j.active != nil || j.Assess(old.Response, "late") {
				t.Fatal("restored")
			}
			next, ok := j.Start(scope, material)
			if !ok || next == id || j.End(id) {
				t.Fatal("fresh start")
			}
			hear(t, j, input(t, j, next, 1), brief, InitialCall)
			current := input(t, j, next, 2)
			if !admitFinal(j, current, clearance, now) || j.Assess(old.Response, "late") || j.Apply(old, FullPlayback, Decision{}, now) != Ignored || j.active.stage != InitialCall {
				t.Fatal("stale result")
			}
		})
	}
}

func TestFailure(t *testing.T) {
	for _, fact := range []Fact{ServiceFailed, Deadline, Terminal} {
		j, id := start(t)
		hear(t, j, input(t, j, id, 1), brief, InitialCall)
		p := input(t, j, id, 2)
		preview := Decision{Action: Clarify, Line: "please repeat."}
		if !j.AdmitPreview(p, preview, now) {
			t.Fatal("clarification")
		}
		at := now
		if fact == Deadline {
			at = now.Add(time.Minute)
		}
		if j.Apply(p, fact, Decision{Action: Clarify, Line: "changed"}, at) != Failed || j.active != nil {
			t.Fatal("failure lost", fact)
		}
		if _, ok := j.Start(Scope{1, 1}, material); ok {
			t.Fatal("replayed start")
		}
	}
}

func TestRetiredRequestAndInterruptedBrief(t *testing.T) {
	j, id := start(t)
	old := input(t, j, id, 1)
	if !admitFinal(j, old, brief, now) {
		t.Fatal("brief")
	}
	j.Apply(old, Interrupted, Decision{}, now)
	stale := old
	stale.Reservation++
	if admitFinal(j, stale, brief, now) {
		t.Fatal("reused interrupted request")
	}
	next := input(t, j, id, 2)
	if next.Attempt != 0 || j.FailRequest(old.Response) != Ignored {
		t.Fatal("old request changed pending brief")
	}
	if j.FailRequest(next.Response) != Failed || j.active != nil {
		t.Fatal("lost model failure")
	}
}

func TestPreviewNeverEarnsCredit(t *testing.T) {
	j, id := start(t)
	hear(t, j, input(t, j, id, 1), brief, InitialCall)
	p := input(t, j, id, 2)
	preview := Decision{Action: Clarify, Line: "Please repeat."}
	final := Decision{Action: Clarify, Line: "Please repeat. Take your time."}
	for _, fragment := range []string{"Ple", "Please repeat", "Short.", "Check value 2.", "A complete line. trailing"} {
		if j.AdmitPreview(p, Decision{Action: Clarify, Line: fragment}, now) {
			t.Fatalf("admitted incomplete preview %q", fragment)
		}
	}
	if !j.AdmitPreview(p, preview, now) || j.Apply(p, PartialPlayback, Decision{}, now) != Ignored ||
		j.Apply(p, Terminal, final, now) != Waiting || j.Apply(p, FullPlayback, Decision{}, now) != Heard || j.active.stage != InitialCall {
		t.Fatal("preview credited or valid clarification lost")
	}
}

func TestFinalClarificationDoesNotRequirePreview(t *testing.T) {
	j, id := start(t)
	hear(t, j, input(t, j, id, 1), brief, InitialCall)
	p := input(t, j, id, 2)
	if !admitFinal(j, p, Decision{Action: Clarify, Line: "Again?"}, now) {
		t.Fatal("terminal admission")
	}
	if j.Apply(p, Terminal, Decision{Action: Clarify, Line: "Again?"}, now) != Waiting || j.Apply(p, FullPlayback, Decision{}, now) != Heard || j.active.stage != InitialCall {
		t.Fatal("clarification advanced")
	}
}

func TestClarificationLimit(t *testing.T) {
	for _, early := range []bool{false, true} {
		for _, size := range []int{1600, 1601} {
			j, id := start(t)
			hear(t, j, input(t, j, id, 1), brief, InitialCall)
			p := input(t, j, id, 2)
			preview := Decision{Action: Clarify, Line: "Please repeat."}
			final := Decision{Action: Clarify, Line: preview.Line + strings.Repeat("가", size-len(preview.Line))}
			if early {
				if !j.AdmitPreview(p, preview, now) {
					t.Fatal("preview")
				}
				got := j.Apply(p, Terminal, final, now)
				if size == 1601 {
					if got != Failed || j.active != nil {
						t.Error("oversized terminal after preview", got)
					}
					continue
				}
				if got != Waiting {
					t.Fatal("valid terminal", got)
				}
			} else {
				admitted := admitFinal(j, p, final, now)
				if size == 1601 {
					if admitted || j.active.delivery != nil {
						t.Error("oversized final reserved")
					}
					continue
				}
				if !admitted || j.Apply(p, Terminal, final, now) != Waiting {
					t.Fatal("valid final rejected")
				}
			}
			if j.Apply(p, FullPlayback, Decision{}, now) != Heard {
				t.Fatal("boundary playback")
			}
		}
	}
}

func TestFixedLinesCannotBePreviews(t *testing.T) {
	j, id := start(t)
	hear(t, j, input(t, j, id, 1), brief, InitialCall)
	for _, line := range []Decision{clearance, finish} {
		p := input(t, j, id, uint64(len(j.active.turns)+1))
		stale := p.Response
		stale.ID++
		if j.AdmitFinal(p, DirectorResult{Response: stale, Decision: line, Success: true}, now) || j.AdmitPreview(p, line, now) || j.AdmitFinal(p, DirectorResult{Response: p.Response, Decision: line}, now) || j.active.delivery != nil {
			t.Fatal("reserved before Director success", line)
		}
		next := Readback
		if line == finish {
			next = Complete
		}
		hear(t, j, p, line, next)
	}
}
