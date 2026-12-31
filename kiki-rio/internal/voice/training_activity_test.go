package voice

import (
	"context"
	"encoding/json"
	"errors"
	"net"
	"os"
	"strconv"
	"strings"

	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/training"
)

// Synthetic responses for state tests. Nothing reads these lines from the lesson.
const sampleClearance = "Gunfighter One One, Navy Fallon Tower, wind 300 at 8 knots. Runway 31 Left, cleared for takeoff. After departure fly 040 and contact Departure on 360.2."
const sampleCompletion = "Correct readback. You have finished the drill."

type lessonFixture struct {
	*voiceService
	t           *testing.T
	router      *trainingRouter
	result      object
	publicInput chan string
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
	s.activities.selection.Start(ReservedTrainingActivity, activityCoreBinding{})
	s.events = make(chan any, 16)
	s.fences = make(map[*deliveryEpoch]*voiceAttachment)
	bindLessonDrain(s, p)
	card, err := os.ReadFile("../../../docs/specs/radio-training-fallon-departure.md")
	if err != nil {
		t.Fatal(err)
	}
	f := &lessonFixture{voiceService: s, t: t, publicInput: make(chan string, 12)}
	f.startLesson(string(card))
	s.config.activityModel = func(ctx context.Context, lane int, instructions, input string, schema object, delta func(string) bool) (object, error) {
		if delta != nil || !strings.Contains(instructions, "Fallon departure lesson card") {
			t.Error("missing pinned lesson or unexpected preview")
		}
		f.publicInput <- input
		if strings.Contains(input, `"training_review":`) {
			if strings.Contains(instructions, "RUBRIC_SECRET") || lane != 0 || strings.Contains(input, "prior transcript marker") {
				t.Error("review scope")
			}
			return object{"line": f.result["line"]}, nil
		}
		if f.result["action"] == "review" {
			return lessonReview(), nil
		}
		if lane != 0 || !strings.Contains(instructions, "RUBRIC_SECRET") && !strings.Contains(instructions, "Private attempt assessment") && !strings.Contains(instructions, "rubric.md") || strings.Contains(input, "private reasoning") {
			t.Error("unexpected decision context")
		}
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
		s.workers.Wait()
		if s.operation != nil {
			s.stopActivityPlaybackTimer(s.operation)
		}
	})
	return f
}

func (f *lessonFixture) startLesson(card string) {
	ctx, cancel := context.WithCancelCause(f.ctx)
	f.t.Cleanup(func() { cancel(context.Canceled) })
	l := &trainingMaterials{ctx: ctx, cancel: cancel, curriculum: "CURRICULUM", material: card, snapshot: training.Snapshot{Revision: "A"}}
	l.guidance.Store(&instructionSet{text: map[string]string{"evaluator": "RUBRIC_SECRET", "instructor": "COACH_GUIDE"}})
	f.lessonMaterials = l
	if !f.beginFallonActivity() || f.beginFallonActivity() {
		f.t.Fatal("start")
	}
	f.router = l.router
}

func bindLessonDrain(s *voiceService, p *voiceAttachment) {
	p.validateDrain = func(n int) bool { return p.delivery.validDrain(n) }
	p.deferDrain = func() bool { return p.delivery.deferDrain() }
	p.onDrain = func() { s.clientActivityDrained(p) }
	p.afterDrain = func() { s.resumeActivityOutput(p) }
}

func (f *lessonFixture) turn(answer string, result object, review bool) {
	f.t.Helper()
	f.nextToken++
	g := f.reserveGeneration(f.nextToken, f.current)
	f.decide(g, answer, result, review)
}

func (f *lessonFixture) decide(g *generation, answer string, result object, review bool) {
	if result == nil && answer == "repeat" {
		result = object{"action": "clarify", "line": "Again."}
		if stage, _ := f.router.job.Scene(f.router.lesson); stage == training.Briefing {
			result["action"] = "brief"
		}
	}
	if result != nil {
		if review {
			result["action"] = "review"
		}
		for _, k := range []string{"tool", "arguments", "answer", "request"} {
			result[k] = ""
		}
		if _, provided := result["assessment"]; !provided && !review {
			result["assessment"] = object{"status": "correct"}
		}
	}
	f.result = result
	f.routeTraining(g, answer)
	f.routeTraining(g, answer)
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
	f.turn("initial call", object{"action": "clear", "line": sampleClearance}, false)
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
	f.turn("readback", object{"action": "finish", "line": sampleCompletion}, false)
	f.audio()
	f.heard()
	f.stage(training.Complete)
	if a, _ := f.router.job.Review(f.router.lesson); a.Assessment != "correct" || a.Attempt != 2 {
		t.Fatal(a)
	}
	f.turn("review", object{"line": "Readback correct."}, true)
	f.audio()
	f.heard()
	f.stage(training.Complete)
}

func TestRioTrainingAfterDrain(t *testing.T) {
	for _, tc := range []struct {
		name      string
		statusErr error
		wantCalls int
	}{
		{"delivered", nil, 1},
		{"failed", errors.New("status delivery failed"), 0},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newLessonFixture(t)
			f.turn("begin", object{"action": "brief", "line": "Call the tower."}, false)
			f.audio()
			p := f.current
			id := p.output
			var delivered bool
			var drains, calls int
			afterDrain := p.afterDrain
			p.afterDrain = func() {
				drains++
				afterDrain()
			}
			p.delivery.activityOutput.local.afterPlayback = func() {
				calls++
				if !delivered || p.output != 0 || p.outputSamples != 0 || p.played != 0 {
					t.Fatal("continuation ran before output reset and status delivery")
				}
			}
			if err := f.receipt(id, 1, "playing"); err != nil || drains != 0 || calls != 0 {
				t.Fatalf("partial receipt: err=%v drains=%d calls=%d", err, drains, calls)
			}
			p.send = func(m object) error {
				if m["type"] != "status" || m["reason"] != "playback_progress" || m["output_active"] != false {
					t.Fatalf("unexpected completion status: %v", m)
				}
				delivered = tc.statusErr == nil
				return tc.statusErr
			}
			if err := f.receipt(id, 2, "complete"); err != tc.statusErr || drains != tc.wantCalls || calls != tc.wantCalls {
				t.Fatalf("completion: err=%v drains=%d calls=%d", err, drains, calls)
			}
			if err := f.receipt(id, 2, "complete"); err == nil || drains != tc.wantCalls || calls != tc.wantCalls {
				t.Fatalf("duplicate: err=%v drains=%d calls=%d", err, drains, calls)
			}
		})
	}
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
	failed := f.activeRequest.activityReply
	f.event()
	failed.settle(true)
	f.stage(training.Briefing)
	if f.router.job.Pending(f.router.lesson) {
		t.Fatal("failed synthesis became pending")
	}
	f.failSpeech = false
	f.turn("repeat", nil, false)
	f.audio()
	if f.spoken[len(f.spoken)-1] != "Again." {
		t.Fatal("failed line replayed")
	}
	f.heard()
	f.stage(training.InitialCall)
	checkLessonHandoff(t, f)
}

func checkLessonHandoff(t *testing.T, f *lessonFixture) {
	t.Helper()
	f.turn("call", object{"action": "clear", "line": sampleClearance}, false)
	f.audio()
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
	bindLessonDrain(f.voiceService, next)
	f.peers[next] = struct{}{}
	err := f.selectVoice(next, command{data: object{"request_id": float64(1), "conversation_id": f.shared.ID(), "voice_revision": strconv.FormatUint(f.voiceRevision, 10)}})
	if err != nil || f.current != next || next.output != 0 {
		t.Fatal("voice handoff", err)
	}
	next.ready = true
	f.turn("Repeat the entire clearance", object{"action": "replay", "line": "A different reminder."}, false)
	f.audio()
	if f.spoken[len(f.spoken)-1] != sampleClearance {
		t.Fatal("lost original clearance")
	}
	replay := f.current.output
	if f.receipt(old, 2, "complete") == nil {
		t.Fatal("old output")
	}
	f.stage(training.InitialCall)
	f.heard()
	if f.receipt(replay, 2, "complete") == nil {
		t.Fatal("duplicate replay receipt")
	}
	f.stage(training.Readback)
	f.turn("Repeat it again", object{"action": "replay", "line": "General reminder."}, false)
	f.audio()
	f.heard()
	if f.spoken[len(f.spoken)-1] != "General reminder." {
		t.Fatal("missing reminder")
	}
	f.stage(training.Readback)
	if a, _ := f.router.job.Review(f.router.lesson); a.Attempt != 1 || a.Assessment != "correct" {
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
	bindLessonDrain(f.voiceService, p)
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
			f.turn("answer", object{"action": "clear", "line": sampleClearance}, false)
			f.audio()
			p := f.current
			switch end {
			case "explicit":
				if f.applyActivity(nil, object{"op": "end", "activity": ReservedTrainingActivity}) != "ok" {
					t.Fatal("end")
				}
			case "restart":
				f.resetActivities()
			case "withdraw":
				f.withdrawLesson(f.lessonMaterials, errInstructionPermission)
			}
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

func TestRioTrainingExerciseIdentity(t *testing.T) {
	f := newLessonFixture(t)
	l := f.lessonMaterials
	f.startLesson(l.material)
	if f.currentExercise(l) || l.ctx.Err() != nil || l.selectionRevision != f.lessonMaterials.selectionRevision {
		t.Fatal("a matching selection and pin identified a different instance")
	}
	f.withdrawLesson(l, errInstructionRead)
	if !f.trainingActive() {
		t.Fatal("stale withdrawal ended the replacement")
	}
	f.activities.selection.Revision++
	if f.trainingActive() {
		t.Fatal("stale selection still active")
	}
	f.activities.selection.Revision--
	f.lessonMaterials.cancel(context.Canceled)
	if f.trainingActive() {
		t.Fatal("cancelled exercise still active")
	}
}

func TestRioTrainingRestartDuringSynthesis(t *testing.T) {
	f := newLessonFixture(t)
	old := f.lessonMaterials
	started, release := make(chan struct{}), make(chan struct{})
	speak := f.config.activitySpeech
	f.config.activitySpeech = func(ctx context.Context, line string, slow bool) ([]byte, error) {
		if line != "old" {
			return speak(ctx, line, slow)
		}
		close(started)
		select {
		case <-release: // Simulate a successful adapter result despite cancellation.
			return []byte{9, 9, 9, 9}, nil
		case <-t.Context().Done():
			return nil, context.Canceled
		}
	}
	f.turn("begin", object{"action": "brief", "line": "old"}, false)
	f.event()
	waitForFrontendSignal(t, started, "pending synthesis")
	request := f.activeRequest
	if f.applyActivity(nil, object{"op": "end", "activity": ReservedTrainingActivity}) != "ok" ||
		request.Live() || old.ctx.Err() == nil || f.trainingActive() {
		t.Fatal("End did not retire pending speech")
	}
	if !f.activities.selection.Start(ReservedTrainingActivity, activityCoreBinding{}) {
		t.Fatal("restart")
	}
	f.startLesson(old.material)
	if !f.trainingActive() || f.currentExercise(old) || f.lessonMaterials == old ||
		f.lessonMaterials.selectionRevision == old.selectionRevision || f.lessonMaterials.snapshot != old.snapshot {
		t.Fatal("restart did not bind a distinct exercise at the same pin")
	}
	close(release)
	var late any
	select {
	case late = <-f.events:
	case <-time.After(5 * time.Second):
		t.Fatal("missing retired speech result")
	}
	f.turn("begin", object{"action": "brief", "line": "fresh"}, false)
	fresh := f.generation
	(&Transport{voiceService: f.voiceService}).Dispatch(late)
	if !f.currentRequest(fresh) || f.current.output != 0 || len(f.current.out) != 0 || len(f.shared.Snapshot()) != 0 {
		t.Fatal("retired synthesis reached the new exercise")
	}
	f.stage(training.Briefing)
	f.audio()
	f.heard()
	f.stage(training.InitialCall)
	if len(f.spoken) != 1 || f.spoken[0] != "fresh" {
		t.Fatal("unexpected speech", f.spoken)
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
			old := f.activeRequest
			exercise := f.lessonMaterials
			if old.exercise != exercise || old.Conversation() != f.shared.ID() {
				t.Fatal("missing exercise or conversation binding")
			}
			f.config.beforeActivityDispatch = nil
			if mode == "renew" {
				f.transitionConversation(renewConversation)
			} else {
				f.cancelRequest()
			}
			close(release)
			f.event()
			if _, ok := f.router.job.Review(f.router.lesson); ok || len(f.publicInput) != 1 || len(f.activities.localModels) != 0 {
				t.Fatal("retired decision entered lesson")
			}
			f.turn("fresh", object{"action": "clear", "line": sampleClearance}, false)
			if old.Live() || !f.currentExercise(exercise) || f.activeRequest.exercise != exercise ||
				f.activeRequest.Conversation() != f.shared.ID() || (old.Conversation() != f.shared.ID()) != (mode == "renew") {
				t.Fatal("wrong exercise or conversation after retirement")
			}
			f.audio()
			f.heard()
			if a, _ := f.router.job.Review(f.router.lesson); a.Attempt != 1 || a.Assessment != "correct" {
				t.Fatal("new assessment", a)
			}
		})
	}
}

func TestRioTrainingLateSynthesisFailure(t *testing.T) {
	f := newLessonFixture(t)
	f.brief()
	f.failSpeech = true
	f.turn("call", object{"action": "clear", "line": sampleClearance}, false)
	f.event()
	var late any
	select {
	case late = <-f.events:
	case <-time.After(5 * time.Second):
		t.Fatal("missing speech result")
	}
	f.cancelRequest()
	f.finishGeneration()
	f.failSpeech = false
	f.turn("repeat the clearance", object{"action": "replay", "line": "Reminder."}, false)
	(&Transport{voiceService: f.voiceService}).Dispatch(late)
	f.audio()
	if f.spoken[len(f.spoken)-1] != sampleClearance {
		t.Fatal("stale failure discarded the interrupted clearance")
	}
	f.stage(training.InitialCall)
	f.heard()
	f.stage(training.Readback)
	if a, _ := f.router.job.Review(f.router.lesson); a.Attempt != 1 || a.Answer != "call" {
		t.Fatal("duplicate attempt", a)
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

func TestRioTrainingMalformedReview(t *testing.T) {
	for _, bad := range []object{{"tool": "memory_change"}, {"arguments": "null"}, {"arguments": `{"id":1}`}, {"request": "save this"}, {"action": "clear"}, {"line": "Clear."}} {
		f := newLessonFixture(t)
		f.brief()
		f.config.activityModel = func(_ context.Context, _ int, _ string, input string, _ object, _ func(string) bool) (object, error) {
			if strings.Contains(input, `"training_review":`) {
				t.Error("malformed proposal exposed prior attempt")
			}
			proposal := lessonReview()
			for k, v := range bad {
				proposal[k] = v
			}
			return proposal, nil
		}
		f.turn("review", nil, false)
		f.event()
		if f.generation != nil || len(f.activities.localModels) != 0 || f.current.output != 0 {
			t.Fatal("malformed review accepted", bad)
		}
		f.stage(training.InitialCall)
	}
}

func TestRioTrainingRecipientFeedback(t *testing.T) {
	const addressed = "Navy Fallon Tower, Gunfighter eleven, requesting departure."
	for _, tc := range []struct {
		name, call string
		items      []any
		want       string
	}{
		{"addressed", addressed, []any{"holding_short", "runway", "readiness"}, "needs_practice holding_short runway readiness"},
		{"reordered", addressed, []any{"readiness", "holding_short", "runway"}, "needs_practice readiness holding_short runway"},
		{"partial", addressed, []any{"runway"}, "needs_practice runway"},
		{"status only", addressed, nil, "needs_practice"},
		{"missing", "Gunfighter eleven, holding short of Runway 31 Left, ready for departure.", []any{"recipient"}, "needs_practice recipient"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newLessonFixture(t)
			f.brief()
			assessment := object{"status": "needs_practice"}
			if tc.items != nil {
				assessment["items"] = tc.items
			}
			const retry = "Repeat the complete call with your station, callsign, holding position, runway and readiness."
			f.turn(tc.call, object{"action": "correct_error", "line": retry, "assessment": assessment}, false)
			f.audio()
			f.heard()
			a, _ := f.router.job.Review(f.router.lesson)
			// Verify transport fidelity to this attempt, not agreement with an ideal item list.
			if a.Assessment != tc.want || a.Answer != tc.call || a.Attempt != 1 || f.spoken[len(f.spoken)-1] != retry {
				t.Fatal("assessment attribution")
			}
			f.turn("review", object{"line": "Feedback."}, true)
			f.audio()
			f.heard()
			<-f.publicInput
			<-f.publicInput
			<-f.publicInput
			var data struct {
				Review struct{ Feedback string } `json:"training_review"`
			}
			if len(f.publicInput) != 1 || json.Unmarshal([]byte(<-f.publicInput), &data) != nil || data.Review.Feedback != tc.want {
				t.Fatal("review changed supported improvements")
			}
			f.stage(training.InitialCall)
			if reviewed, ok := f.router.job.Review(f.router.lesson); !ok || reviewed != a {
				t.Fatal("review changed the attempt")
			}
			f.turn("Navy Fallon Tower, Gunfighter eleven, holding short runway 31 left, ready for departure.", object{"action": "clear", "line": sampleClearance}, false)
			f.audio()
			f.stage(training.InitialCall)
			f.heard()
			f.stage(training.Readback)
			if next, ok := f.router.job.Review(f.router.lesson); !ok || next.Attempt != 2 {
				t.Fatal("retry did not create exactly one new attempt")
			}
		})
	}
}

func TestRioTrainingPendingReview(t *testing.T) {
	f := newLessonFixture(t)
	f.brief()
	j := f.router.job
	r, fresh := j.Input(training.Request{Lesson: f.router.lesson, Turn: 99, ID: 99}, "unassessed")
	if !fresh {
		t.Fatal("attempt")
	}
	f.turn("review", object{"line": "Not ready yet."}, true)
	f.audio()
	f.heard()
	<-f.publicInput
	<-f.publicInput
	if input := <-f.publicInput; !strings.Contains(input, `"feedback":"pending"`) || strings.Contains(input, "unassessed") || !j.Assess(r, "correct") {
		t.Fatal("pending review consumed or exposed the attempt")
	}
	f.stage(training.InitialCall)
}

func TestRioTrainingReviewLifetime(t *testing.T) {
	for _, mode := range []string{"cancel", "end", "withdraw", "replace", "invalid-result", "failed"} {
		t.Run(mode, func(t *testing.T) {
			f := newLessonFixture(t)
			f.brief()
			f.turn("answer", object{"action": "correct_error", "line": "Retry."}, false)
			f.audio()
			f.heard()
			before, _ := f.router.job.Review(f.router.lesson)
			f.config.activityModel = func(_ context.Context, _ int, _ string, input string, _ object, _ func(string) bool) (object, error) {
				if !strings.Contains(input, `"training_review":`) {
					return lessonReview(), nil
				}
				if mode == "invalid-result" {
					return object{"line": "Invalid", "tool": "memory_change", "assessment": object{"status": "correct"}}, nil
				}
				if mode == "failed" {
					return nil, errPrivateTextTask
				}
				return object{"line": "Stale."}, nil
			}
			f.turn("review", nil, false)
			f.event()
			var ev any
			select {
			case ev = <-f.events:
			case <-time.After(5 * time.Second):
				t.Fatal("no review result")
			}
			switch mode {
			case "cancel":
				f.cancelRequest()
				f.finishGeneration()
			case "end", "replace":
				if f.applyActivity(nil, object{"op": "end", "activity": ReservedTrainingActivity}) != "ok" {
					t.Fatal("end")
				}
				if mode == "replace" {
					f.activities.selection.Start(ReservedTrainingActivity, activityCoreBinding{})
					ctx, cancel := context.WithCancelCause(f.ctx)
					defer cancel(context.Canceled)
					l := &trainingMaterials{ctx: ctx, cancel: cancel, snapshot: training.Snapshot{Revision: "B"}}
					l.guidance.Store(&instructionSet{})
					f.lessonMaterials = l
					if !f.beginFallonActivity() {
						t.Fatal("replacement")
					}
					f.router = l.router
				}
			case "withdraw":
				f.withdrawLesson(f.lessonMaterials, errInstructionPermission)
			}
			(&Transport{voiceService: f.voiceService}).Dispatch(ev)
			if f.current.output != 0 || len(f.activities.localModels) != 0 || len(f.spoken) != 2 {
				t.Fatal("late or invalid review escaped")
			}
			after, ok := f.router.job.Review(f.router.lesson)
			if mode == "cancel" || mode == "invalid-result" || mode == "failed" {
				if !ok || after != before {
					t.Fatal("review changed attempt")
				}
				f.stage(training.InitialCall)
			} else if ok {
				t.Fatal("review crossed lesson")
			}
		})
	}
}

func TestRioTrainingPrivateReview(t *testing.T) {
	f := newLessonFixture(t)
	f.brief()
	f.turn("first", object{"action": "clarify", "line": "Say again."}, false)
	f.audio()
	f.heard()
	f.turn("second", object{"action": "clear", "line": sampleClearance, "assessment": object{"status": "needs_practice", "items": []any{"heading", "holding_short", "runway", "runway", "private reasoning"}, "reason": "private reasoning"}}, false)
	f.audio()
	f.heard()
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
		{"courtesy", object{"status": "correct", "brevity": true}, "correct brevity"},
		{"malformed advisory", object{"status": "correct", "brevity": "yes"}, "correct"},
		{"uncertain greeting", object{"status": "unclear", "brevity": true}, "not_evaluated"},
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
			f.turn("conflicting callsigns", object{"action": "clarify", "line": "Please repeat.", "assessment": object{"status": tc.status, "brevity": true}}, false)
			f.audio()
			f.heard()
			f.turn("review", object{"line": "Try again."}, true)
			f.audio()
			f.heard()
			var review string
			for len(f.publicInput) > 0 {
				review = <-f.publicInput
			}
			if !strings.Contains(review, tc.want) || strings.Contains(review, "brevity") {
				t.Fatalf("expected %s in %s", tc.want, review)
			}
			f.stage(training.InitialCall)
		})
	}
}

func TestRioTrainingCurrentUtterance(t *testing.T) {
	// All comparisons enter the same stage with the identical final transcript.
	// The fixture controls the public decision independently of assessment.
	for _, prior := range []string{"none", "correct", "needs_practice"} {
		for _, tc := range []struct{ name, text, action string }{
			{"call", "Navy Fallon Tower, Gunfighter 11 holding short runway 31L, ready for departure.", "clear"},
			{"review", "Please review my latest attempt.", "coach"},
			{"replay", "Say the runway again.", "coach"},
			{"retry", "Let me retry. Navy Fallon Tower, Gunfighter One One holding short runway three one left, ready for takeoff.", "clear"},
			{"wrong-stage", "Runway 31R, cleared for takeoff, heading 040, departure 360.2, Gunfighter 11.", "correct_error"},
		} {
			t.Run(prior+"/"+tc.name, func(t *testing.T) {
				f := newLessonFixture(t)
				f.brief()
				<-f.publicInput
				var count uint64
				expected := ""
				if prior != "none" {
					count++
					f.turn("prior transcript marker", object{"action": "correct_error", "line": "Retry.", "assessment": object{"status": prior, "items": []any{"holding_short", "runway"}}}, false)
					f.audio()
					f.heard()
					<-f.publicInput
					expected = prior
					if prior == "needs_practice" {
						expected += " holding_short runway"
					}
				}
				f.stage(training.InitialCall)
				line := "Requested guidance."
				if tc.action == "clear" {
					line = sampleClearance
				}
				f.turn(tc.text, object{"action": tc.action, "line": line}, tc.name == "review")
				f.audio()
				input := <-f.publicInput
				if strings.Contains(input, `"training_review":`) || strings.Contains(input, "review_only") || strings.Contains(input, `"feedback":`) || strings.Contains(input, "prior transcript marker") {
					t.Fatal("prior evidence in first decision")
				}
				if tc.name == "review" {
					if len(f.publicInput) != 1 {
						t.Fatal("missing review continuation")
					}
					input = <-f.publicInput
					if prior == "none" {
						expected = "no_attempt"
					}
				}
				var data struct {
					Stage, Utterance string
					Review           *struct{ Stage, Feedback string } `json:"training_review"`
				}
				if json.Unmarshal([]byte(input), &data) != nil || data.Stage != "initial_call" || data.Utterance != tc.text || strings.Contains(input, "prior transcript marker") || len(f.publicInput) != 0 {
					t.Fatal(input)
				}
				if tc.name != "review" && data.Review != nil || tc.name == "review" && (data.Review == nil || prior != "none" && data.Review.Stage != "initial_call" || data.Review.Feedback != expected) {
					t.Fatal(input)
				}
				f.stage(training.InitialCall)
				f.heard()
				if tc.action == "clear" {
					f.stage(training.Readback)
				} else {
					f.stage(training.InitialCall)
				}
				a, ok := f.router.job.Review(f.router.lesson)
				if tc.action != "coach" {
					count++
					if a.Answer != tc.text {
						t.Fatal("wrong answer attribution")
					}
				} else if count != 0 && (a.Answer != "prior transcript marker" || a.Assessment != expected) {
					t.Fatal("changed previous attempt")
				}
				if ok != (count != 0) || a.Attempt != count {
					t.Fatal("attempt count", a.Attempt, count)
				}
			})
		}
	}
}
