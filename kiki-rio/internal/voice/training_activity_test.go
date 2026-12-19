package voice

import (
	"context"
	"encoding/json"
	"errors"
	"net"
	"os"
	"strconv"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/training"
)

type lessonFixture struct {
	*voiceService
	t           *testing.T
	router      *trainingRouter
	result      object
	grades      atomic.Int32
	private     chan object
	publicInput chan string
	started     chan struct{}
	spoken      []string
	failSpeech  bool
}

func newLessonFixture(t *testing.T) *lessonFixture {
	s, p := requestFixture(t)
	s.operation.cancel = func() {}
	s.operation.provider = &responderProvider{}
	s.retiring = make(map[*voiceAttachment]struct{})
	p.voiceHandoff = true
	left, right := net.Pipe()
	p.conn = left
	t.Cleanup(func() { left.Close(); right.Close() })
	s.activities.selection.End("dcs")
	s.activities.selection.Start(LegacyTrainingActivity, activityCoreBinding{})
	s.events = make(chan any, 16)
	s.fences = make(map[*deliveryEpoch]*voiceAttachment)
	p.validateDrain = func(n int) bool { return p.delivery.validDrain(n) }
	p.deferDrain = func() bool { return p.delivery.deferDrain() }
	p.onDrain = func() { s.clientActivityDrained(p) }
	card, err := os.ReadFile("../../../docs/specs/radio-training-fallon-departure.md")
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancelCause(s.ctx)
	l := &trainingMaterials{ctx: ctx, cancel: cancel, curriculum: "CURRICULUM", material: string(card), snapshot: fallonSnapshot("A", string(card))}
	l.guidance.Store(&instructionSet{text: map[string]string{"evaluator": "RUBRIC_SECRET", "instructor": "COACH_GUIDE"}})
	s.lessonMaterials = l
	if !s.beginFallonActivity() || s.beginFallonActivity() {
		t.Fatal("start")
	}
	f := &lessonFixture{voiceService: s, t: t, router: l.router, private: make(chan object, 8), publicInput: make(chan string, 12), started: make(chan struct{}, 8)}
	s.config.activityModel = func(ctx context.Context, lane int, instructions, input string, schema object, delta func(string) bool) (object, error) {
		if delta != nil || !strings.Contains(instructions, "Fallon departure lesson card") {
			t.Error("missing pinned lesson or unexpected preview")
		}
		if lane == 1 {
			required, _ := schema["required"].([]string)
			if len(required) != 1 || required[0] != "status" {
				t.Error("assessment details must be optional")
			}
			if !strings.Contains(instructions, "RUBRIC_SECRET") && !strings.Contains(instructions, "Private attempt assessment") || strings.Contains(instructions, "COACH_GUIDE") {
				t.Error("private context")
			}
			f.grades.Add(1)
			f.started <- struct{}{}
			select {
			case result := <-f.private:
				if result == nil {
					return nil, errors.New("private provider unavailable")
				}
				return result, nil
			case <-ctx.Done():
				return nil, ctx.Err()
			}
		}
		if strings.Contains(instructions+input, "RUBRIC_SECRET") || strings.Contains(input, "private reasoning") {
			t.Error("private disclosure")
		}
		f.publicInput <- input
		if f.result == nil {
			return nil, errors.New("model unavailable")
		}
		return f.result, nil
	}
	s.config.activitySpeech = func(ctx context.Context, line string, slow bool) ([]byte, error) {
		if f.failSpeech {
			return nil, errors.New("voice unavailable")
		}
		f.spoken = append(f.spoken, line)
		return []byte{1, 2, 3, 4}, nil
	}
	t.Cleanup(func() {
		cancel(context.Canceled)
		s.workers.Wait()
		if s.operation != nil {
			s.stopActivityPlaybackTimer(s.operation)
		}
	})
	return f
}

func (f *lessonFixture) turn(answer string, result object, review bool) {
	f.t.Helper()
	f.result = result
	f.nextToken++
	g := f.reserveGeneration(f.nextToken, f.current)
	if !f.respondTraining(g, answer, review, nil) || f.respondTraining(g, answer, review, nil) {
		f.t.Fatal("turn admission")
	}
}

func (f *lessonFixture) event() {
	f.t.Helper()
	select {
	case ev := <-f.events:
		(&Transport{voiceService: f.voiceService}).Dispatch(ev)
	case <-time.After(5 * time.Second):
		f.t.Fatal("missing Activity event")
	}
}

func (f *lessonFixture) audio() {
	f.t.Helper()
	f.publishPCM()
	p := f.current
	if done := <-p.out; done.completed != p.delivery || !p.delivery.validFinal(p.outputSamples) {
		f.t.Fatal("completion")
	}
	p.delivery.complete.Store(true)
}

func (f *lessonFixture) publishPCM() {
	f.t.Helper()
	for f.generation != nil {
		f.event()
	}
	p := f.current
	if p.output == 0 || p.delivery == nil || len(p.out) < 2 {
		f.t.Fatal("missing speech")
	}
	item := <-p.out
	if item.pcm == nil {
		f.t.Fatal("missing audio")
	}
	left, right := net.Pipe()
	defer left.Close()
	defer right.Close()
	c := &memoryTranscriptConn{Conn: left}
	if err := writeAudio(c, item.epoch, item.pcm); err != nil || p.delivery.sent != 2 {
		f.t.Fatal("write", err)
	}

}

func (f *lessonFixture) receipt(output, n int, state string) error {
	p := f.current
	return p.handle(command{kind: "playback", data: object{"operation_id": p.id(), "output_id": float64(output), "played_samples": float64(n), "state": state}})
}

func (f *lessonFixture) heard() {
	f.t.Helper()
	if err := f.receipt(f.current.output, 2, "complete"); err != nil {
		f.t.Fatal(err)
	}
}

func (f *lessonFixture) stage(want training.Stage) {
	f.t.Helper()
	if stage, ok := f.router.job.Scene(f.router.lesson); !ok || stage != want {
		f.t.Fatal("stage", stage, ok, want)
	}
}

func (f *lessonFixture) brief() {
	f.turn("begin", object{"action": "brief", "line": "Call the tower."}, false)
	f.audio()
	f.heard()
	f.stage(training.InitialCall)
}

func TestRioTrainingProgress(t *testing.T) {
	f := newLessonFixture(t)
	f.brief()
	f.turn("initial call", object{"action": "clear", "line": f.lessonMaterials.snapshot.Clearance}, false)
	f.audio()
	f.stage(training.InitialCall)
	id := f.current.output
	if f.receipt(id+1, 2, "complete") == nil || f.receipt(id, 1, "playing") != nil {
		t.Fatal("invalid receipt")
	}
	f.stage(training.InitialCall)
	f.heard()
	if f.receipt(id, 2, "complete") == nil {
		t.Fatal("duplicate")
	}
	f.stage(training.Readback)
	f.turn("readback", object{"action": "finish", "line": f.lessonMaterials.snapshot.Completion}, false)
	f.audio()
	f.heard()
	f.stage(training.Complete)
	f.private <- object{"status": "correct"}
	f.private <- object{"status": "correct"}
	f.event()
	f.event()
	if a, _ := f.router.job.Review(f.router.lesson); a.Assessment != "correct" || a.Attempt != 2 || f.grades.Load() != 2 {
		t.Fatal(a)
	}
	f.turn("review", object{"line": "Readback correct."}, true)
	f.audio()
	f.heard()
	f.stage(training.Complete)
}

func TestRioTrainingRetry(t *testing.T) {
	f := newLessonFixture(t)
	for _, result := range []object{nil, {"action": "clear", "line": "wrong"}, {"action": "brief", "line": "begin", "extra": true}} {
		f.turn("begin", result, false)
		f.event()
		f.stage(training.Briefing)
		if f.generation != nil || f.current.output != 0 {
			t.Fatal("failed model earned output")
		}
	}
	f.failSpeech = true
	f.turn("begin", object{"action": "brief", "line": "begin"}, false)
	f.event()
	f.event()
	f.stage(training.Briefing)
	f.failSpeech = false
	f.turn("repeat", nil, false)
	f.audio()
	f.heard()
	f.stage(training.InitialCall)
	checkLessonHandoff(t, f, false)
}

func TestRioTrainingCompletedGradeHandoff(t *testing.T) {
	f := newLessonFixture(t)
	f.brief()
	checkLessonHandoff(t, f, true)
}

func checkLessonHandoff(t *testing.T, f *lessonFixture, completed bool) {
	t.Helper()
	f.turn("call", object{"action": "clear", "line": f.lessonMaterials.snapshot.Clearance}, false)
	f.audio()
	select {
	case <-f.started:
	case <-time.After(5 * time.Second):
		t.Fatal("private model not started")
	}
	if completed {
		f.private <- object{"status": "correct"}
		f.event()
	}
	p := f.current
	old := p.output
	if err := f.receipt(old, 1, "playing"); err != nil {
		t.Fatal(err)
	}
	f.detach(p)
	(&Transport{voiceService: f.voiceService}).Dispatch(writerEnd{peer: p})
	if f.current != nil || !f.voicePaused {
		t.Fatal("disconnect should pause")
	}
	_, next := requestFixture(t)
	next.session = &f.operation.state
	next.voiceHandoff = true
	next.validateDrain = func(n int) bool { return next.delivery.validDrain(n) }
	next.deferDrain = func() bool { return next.delivery.deferDrain() }
	next.onDrain = func() { f.clientActivityDrained(next) }
	f.peers[next] = struct{}{}
	err := f.selectVoice(next, command{data: object{"request_id": float64(1), "conversation_id": f.shared.ID(), "voice_revision": strconv.FormatUint(f.voiceRevision, 10)}})
	if err != nil || f.current != next || next.output != 0 {
		t.Fatal("voice handoff", err)
	}
	next.ready = true
	f.turn("repeat", nil, false)
	f.audio()
	if f.receipt(old, 2, "complete") == nil {
		t.Fatal("old output")
	}
	f.stage(training.InitialCall)
	f.heard()
	f.stage(training.Readback)
	want := "correct"
	if !completed {
		f.private <- object{"status": "correct"}
		f.event()
		want = "unavailable"
	}
	if a, _ := f.router.job.Review(f.router.lesson); a.Attempt != 1 || a.Assessment != want || f.grades.Load() != 1 {
		t.Fatal("repeat grading", a)
	}
}

func TestRioTrainingDeadline(t *testing.T) {
	f := newLessonFixture(t)
	f.turn("begin", object{"action": "brief", "line": "Call the tower."}, false)
	f.audio()
	old := f.current
	if f.operation.activityPlaybackDeadline == nil {
		t.Fatal("missing common deadline")
	}
	(&Transport{voiceService: f.voiceService}).Dispatch(playbackElapsed)
	f.stage(training.Briefing)
	if f.operation != nil || old.output != 0 {
		t.Fatal("old operation survived")
	}
	fence := <-old.out
	if fence.fence == nil || !f.admissionBlocked() {
		t.Fatal("missing retirement fence")
	}
	(&Transport{voiceService: f.voiceService}).Dispatch(writerFence{fence.fence})
	// Reconnect with a new common operation and media epoch in this job.
	s, p := requestFixture(t)
	f.operation = s.operation
	f.operation.sharedID = f.shared.ID()
	f.operation.cancel = func() {}
	f.current = p
	f.peers[p] = struct{}{}
	p.onDrain = func() { f.clientActivityDrained(p) }
	p.validateDrain = func(n int) bool { return p.delivery.validDrain(n) }
	p.deferDrain = func() bool { return p.delivery.deferDrain() }
	f.turn("repeat", nil, false)
	f.audio()
	f.heard()
	f.stage(training.InitialCall)
}

func TestRioTrainingEnd(t *testing.T) {
	for _, end := range []string{"explicit", "restart", "withdraw"} {
		t.Run(end, func(t *testing.T) {
			f := newLessonFixture(t)
			f.brief()
			f.turn("answer", object{"action": "clear", "line": f.lessonMaterials.snapshot.Clearance}, false)
			f.audio()
			p := f.current
			switch end {
			case "explicit":
				if f.applyActivity(nil, object{"op": "end", "activity": LegacyTrainingActivity}) != "ok" {
					t.Fatal("end")
				}
			case "restart":
				f.resetActivities()
			case "withdraw":
				f.withdrawLesson(f.lessonMaterials, errInstructionPermission)
			}
			f.private <- object{"status": "correct"}
			f.event()
			p.played = 2
			f.clientActivityDrained(p)
			if _, ok := f.router.job.Scene(f.router.lesson); ok {
				t.Fatal("revived")
			}
			if _, ok := f.router.job.Review(f.router.lesson); ok {
				t.Fatal("late grade")
			}
		})
	}
}

func TestRioTrainingDispatchRetirement(t *testing.T) {
	for _, mode := range []string{"public", "renew"} {
		t.Run(mode, func(t *testing.T) {
			f := newLessonFixture(t)
			f.brief()
			ready, release := make(chan struct{}, 2), make(chan struct{})
			f.config.beforeActivityDispatch = func() {
				ready <- struct{}{}
				select {
				case <-release:
				case <-t.Context().Done():
				}
			}
			f.turn("first", object{"action": "clarify", "line": "Again."}, false)
			waitForFrontendSignal(t, ready, "first model")
			waitForFrontendSignal(t, ready, "second model")
			f.config.beforeActivityDispatch = nil
			want, calls := "correct", int32(1)
			if mode == "renew" {
				f.transitionConversation(renewConversation)
				want, calls = "unavailable", 0
			} else {
				f.cancelRequest()
				f.private <- object{"status": "correct"}
			}
			close(release)
			f.event()
			f.event()
			if a, _ := f.router.job.Review(f.router.lesson); a.Attempt != 1 || a.Assessment != want ||
				len(f.publicInput) != 1 || f.grades.Load() != calls || len(f.activities.localModels) != 0 {
				t.Fatal("retired model or lost assessment", a, f.grades.Load())
			}
			f.turn("fresh", object{"action": "clear", "line": f.lessonMaterials.snapshot.Clearance}, false)
			f.audio()
			f.heard()
			f.private <- object{"status": "correct"}
			f.event()
			if a, _ := f.router.job.Review(f.router.lesson); a.Attempt != 2 || a.Assessment != "correct" || f.grades.Load() != calls+1 {
				t.Fatal("new assessment", a)
			}
		})
	}
}

func TestRioTrainingCanceledBrief(t *testing.T) {
	f := newLessonFixture(t)
	f.turn("begin", object{"action": "brief", "line": "old"}, false)
	var old any
	select {
	case old = <-f.events:
	case <-time.After(5 * time.Second):
		t.Fatal("no reply")
	}
	f.transitionConversation(renewConversation)
	f.turn("begin", object{"action": "brief", "line": "current"}, false)
	(&Transport{voiceService: f.voiceService}).Dispatch(old)
	f.audio()
	f.heard()
	if len(f.spoken) != 1 || f.spoken[0] != "current" {
		t.Fatal(f.spoken)
	}
	f.stage(training.InitialCall)
}

func TestRioTrainingPrivateReview(t *testing.T) {
	f := newLessonFixture(t)
	f.brief()
	f.turn("first", object{"action": "clarify", "line": "Say again."}, false)
	f.audio()
	f.heard()
	f.turn("second", object{"action": "clear", "line": f.lessonMaterials.snapshot.Clearance}, false)
	f.audio()
	f.heard()
	// Both evaluations finish only after the clearance has been heard.
	f.private <- object{"status": "needs_practice", "items": []any{"heading", "holding_short", "runway", "runway", "private reasoning"}, "reason": "private reasoning"}
	f.private <- object{"status": "needs_practice", "items": []any{"heading", "holding_short", "runway", "runway", "private reasoning"}, "reason": "private reasoning"}
	for i := 0; i < 2; i++ {
		f.event()
	}
	if a, _ := f.router.job.Review(f.router.lesson); a.Assessment != "needs_practice holding_short runway" || a.Answer != "second" {
		t.Fatal(a)
	}
	f.turn("review", object{"line": "Review your position and runway."}, true)
	f.audio()
	f.heard()
	var review string
	for len(f.publicInput) > 0 {
		review = <-f.publicInput
	}
	if !strings.Contains(review, "needs_practice holding_short runway") || strings.Contains(review, "heading") || !strings.Contains(review, "readback") || !strings.Contains(review, "initial_call") {
		t.Fatal(review)
	}
	for _, e := range f.shared.snapshot().history {
		b, _ := json.Marshal(e.wire("conversation_history"))
		if strings.Contains(string(b), "private reasoning") || strings.Contains(string(b), "RUBRIC_SECRET") {
			t.Fatal("private history")
		}
	}
}

func TestRioTrainingAssessment(t *testing.T) {
	for _, tc := range []struct {
		name   string
		result object
		want   string
	}{
		{"correct", object{"status": "correct"}, "correct"},
		{"no details", object{"status": "needs_practice"}, "needs_practice"},
		{"bad details", object{"status": "needs_practice", "items": "heading"}, "needs_practice"},
		{"single", object{"status": "needs_practice", "items": []any{"frequency"}}, "needs_practice frequency"},
		{"mixed", object{"status": "needs_practice", "items": []any{"runway", nil, object{"reason": "private"}, "readiness", "heading", "heading", "unknown"}}, "needs_practice runway heading"},
		{"contradiction", object{"status": "correct", "items": []any{"heading"}}, "correct"},
		{"unclear", object{"status": "unclear", "items": []any{"heading"}}, "not_evaluated"},
		{"invalid status", object{"status": "invalid", "items": []any{"heading"}}, "unavailable"},
		{"no result", nil, "unavailable"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if got := trainingFinding(training.Readback, tc.result); got != tc.want {
				t.Fatalf("got %q, want %q", got, tc.want)
			}
		})
	}
}

func TestRioTrainingUncertainty(t *testing.T) {
	for _, tc := range []struct{ status, want string }{{"unclear", "not_evaluated"}, {"", "unavailable"}} {
		t.Run(tc.want, func(t *testing.T) {
			f := newLessonFixture(t)
			f.brief()
			f.turn("conflicting callsigns", object{"action": "clarify", "line": "Please repeat."}, false)
			f.audio()
			f.heard()
			if tc.status == "" {
				f.private <- nil
			} else {
				f.private <- object{"status": tc.status}
			}
			f.event()
			f.turn("review", object{"line": "Try again."}, true)
			f.audio()
			f.heard()
			var review string
			for len(f.publicInput) > 0 {
				review = <-f.publicInput
			}
			if !strings.Contains(review, tc.want) {
				t.Fatalf("expected %s in %s", tc.want, review)
			}
			f.stage(training.InitialCall)
		})
	}
}
