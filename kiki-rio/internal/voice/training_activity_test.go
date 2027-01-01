package voice

import (
	"context"
	"errors"
	"net"
	"os"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/training"
)

func TestOwnedConversationStart(t *testing.T) {
	g := newGitRequests(t)
	src := stationFiles(t, "equipment", "unused")
	gitDirectory(t, src)
	refs := []instructionRef{{Source: src.ID, Path: "guide/explain.md", Role: "assistant"}}
	grantInstructions(t, src, "training", refs...)
	policy := instructionPolicy
	policy.StaticDesignations = map[string][]instructionRef{"training": refs}
	pin := strings.Repeat("a", 40)
	g.Bind(src.Root, src.Branch)
	g.Tip(src.Root, src.Branch, pin, 1)
	reg, err := memory.Open(g.context(), memoryConfig(t, src), policy)
	if err != nil {
		t.Fatal(err)
	}
	g.Check()
	guide := gitDocument{"guide/explain.md", strings.Repeat("1", 40), "Explain the panel."}
	data := gitDocument{"panel/lamps.md", strings.Repeat("2", 40), "Amber: check filter."}
	def := gitDocument{"activity.yaml", strings.Repeat("3", 40), "instructions: [{path: guide/explain.md, role: assistant}]\nreferences: [panel/lamps.md]\n"}
	load := func(ctx context.Context, r *memory.Registry) (*conversationBundle, error) {
		return readActivityBundle(ctx, r, definitionBinding{"training", src.ID, def.path, refs})
	}
	s, selector := requestFixture(t)
	s.activities.selection.End("dcs")
	s.current, s.operation = nil, nil
	left, right := net.Pipe()
	defer right.Close()
	selector.conn = left
	s.memory, s.config = reg, activityOwnerFixtureConfig()
	s.config.conversationLoader = load
	installFixtureSession(&s.config)
	start := object{"op": "start", "activity": ReservedTrainingActivity}
	end := object{"op": "end", "activity": ReservedTrainingActivity}
	before := s.activities.selection
	expect := func() {
		g.Expect(src.Root, 1, "commit\n", "cat-file", "-t", pin)
		g.document(src.Root, pin, def)
		g.document(src.Root, pin, guide)
	}
	expect()
	g.Expect(src.Root, 1, "", "ls-tree", "-z", pin, "--", data.path)
	if s.applyActivity(selector, start) != "unavailable" || s.activities.selection != before || s.lessonMaterials != nil {
		t.Fatal("partial selection after missing reference")
	}
	g.Check()
	expect()
	g.document(src.Root, pin, data)
	s.config.trainingSession = func(*trainingMaterials) trainingSession { return nil }
	if s.applyActivity(selector, start) != "unavailable" || s.activities.selection != before || s.lessonMaterials != nil {
		t.Fatal("selection not restored when session binding failed")
	}
	g.Check()
	installFixtureSession(&s.config)
	begin := func(p *voiceAttachment) *trainingMaterials {
		t.Helper()
		expect()
		g.document(src.Root, pin, data)
		if got := s.applyActivity(p, start); got != "ok" {
			t.Fatal(got)
		}
		g.Check()
		l := s.lessonMaterials
		if !s.currentExercise(l) || l.session == nil || s.operation != nil || s.activities.client != nil ||
			l.snapshot.Revision != pin || l.output.Voices != nil || len(l.references) != 1 ||
			l.references[0] != (activityReference{data.path, data.text}) ||
			l.guidance.Load().compose("assistant", "") != "\n\n"+guide.text {
			t.Fatal("wrong binding, voice started, or client ownership installed")
		}
		return l
	}
	first := begin(selector)
	s.detach(selector)
	if !s.currentExercise(first) {
		t.Fatal("selector disconnect retired the Rio conversation")
	}
	if s.applyActivity(nil, end) != "ok" || first.ctx.Err() == nil || s.lessonMaterials != nil {
		t.Fatal("End retained the running instance")
	}
	second := begin(nil)
	if second == first || first.selectionRevision == second.selectionRevision || s.currentExercise(first) {
		t.Fatal("same revision reused a retired instance")
	}
	s.applyActivity(nil, end)
}

// Synthetic responses for state tests. Nothing reads these lines from the lesson.
const sampleClearance = "Gunfighter One One, Navy Fallon Tower, wind 300 at 8 knots. Runway 31 Left, cleared for takeoff. After departure fly 040 and contact Departure on 360.2."
const sampleCompletion = "Correct readback. You have finished the drill."

type lessonFixture struct {
	*voiceService
	t *testing.T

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
	s.config.activityModel = func(ctx context.Context, lane int, instructions, input string, schema object, delta func(string) bool) (object, error) {
		if delta != nil || !strings.Contains(instructions, "Fallon departure lesson card") {
			t.Error("missing pinned lesson or unexpected preview")
		}
		f.publicInput <- input
		if f.result == nil {
			return nil, errors.New("model unavailable")
		}
		return f.result, nil
	}
	installFixtureSession(&s.config)
	f.startLesson(string(card))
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
	l := &trainingMaterials{ctx: ctx, cancel: cancel, references: []activityReference{{"card.md", card}}, snapshot: training.Snapshot{Revision: "A"}}
	l.output = radioFixtureOutput()
	l.guidance.Store(&instructionSet{refs: []instructionRef{{Role: "instructor"}, {Role: "evaluator"}}, text: map[string]string{"evaluator": "RUBRIC_SECRET", "instructor": "COACH_GUIDE"}})
	f.lessonMaterials = l
	if !f.beginFallonActivity() || f.beginFallonActivity() {
		f.t.Fatal("start")
	}
}

func bindLessonDrain(s *voiceService, p *voiceAttachment) {
	p.validateDrain = func(n int) bool { return p.delivery.validDrain(n) }
	p.deferDrain = func() bool { return p.delivery.deferDrain() }
	p.onDrain = func() { s.clientActivityDrained(p) }
}

func (f *lessonFixture) turn(answer string, result object) {
	f.t.Helper()
	f.nextToken++
	g := f.reserveGeneration(f.nextToken, f.current)
	f.decide(g, answer, result)
}

func (f *lessonFixture) decide(g *generation, answer string, result object) {
	if f.lessonMaterials.session == nil {
		// Loader tests can transfer a pin from a service without a model.
		f.lessonMaterials.session = f.config.trainingSession(f.lessonMaterials)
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

func (f *lessonFixture) brief() {
	f.turn("begin", lessonResult("instructor", "Call the tower."))
	f.audio()
	f.heard()
}

func TestRioTrainingHandoff(t *testing.T) {
	f := newLessonFixture(t)
	f.brief()
	f.turn("call", lessonResult("tower", sampleClearance))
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
	f.turn("Repeat the entire clearance", lessonResult("tower", "A different reminder."))
	f.audio()
	if f.spoken[len(f.spoken)-1] != "A different reminder." {
		t.Fatal("replayed interrupted audio")
	}
	replay := f.current.output
	if f.receipt(old, 2, "complete") == nil {
		t.Fatal("old output")
	}

	f.heard()
	if f.receipt(replay, 2, "complete") == nil {
		t.Fatal("duplicate replay receipt")
	}

	f.turn("Repeat it again", lessonResult("tower", "General reminder."))
	f.audio()
	f.heard()
	if f.spoken[len(f.spoken)-1] != "General reminder." {
		t.Fatal("missing reminder")
	}
}

func TestRioTrainingDeadline(t *testing.T) {
	f := newLessonFixture(t)
	f.turn("begin", lessonResult("instructor", "Call the tower."))
	f.audio()
	old := f.current
	if f.operation.activityPlaybackDeadline == nil {
		t.Fatal("missing common deadline")
	}
	(&Transport{voiceService: f.voiceService}).Dispatch(playbackElapsed)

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
	f.turn("repeat", lessonResult("instructor", "Fresh briefing."))
	f.audio()
	f.heard()
}

func TestRioTrainingEnd(t *testing.T) {
	for _, end := range []string{"explicit", "restart", "withdraw"} {
		t.Run(end, func(t *testing.T) {
			f := newLessonFixture(t)
			f.brief()
			f.turn("answer", lessonResult("tower", sampleClearance))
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
			if f.trainingActive() {
				t.Fatal("retired exercise revived")
			}
		})
	}
}

func TestRioTrainingExerciseIdentity(t *testing.T) {
	f := newLessonFixture(t)
	l := f.lessonMaterials
	f.startLesson(l.references[0].Text)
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
	f.turn("begin", lessonResult("instructor", "old"))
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
	f.startLesson(old.references[0].Text)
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
	f.turn("begin", lessonResult("instructor", "fresh"))
	fresh := f.generation
	(&Transport{voiceService: f.voiceService}).Dispatch(late)
	if !f.currentRequest(fresh) || f.current.output != 0 || len(f.current.out) != 0 || len(f.shared.Snapshot()) != 0 {
		t.Fatal("retired synthesis reached the new exercise")
	}

	f.audio()
	f.heard()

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
			f.turn("first", lessonResult("instructor", "Again."))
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
			if len(f.publicInput) != 1 || len(f.activities.localModels) != 0 {
				t.Fatal("retired decision entered lesson")
			}
			f.turn("fresh", lessonResult("tower", sampleClearance))
			if old.Live() || !f.currentExercise(exercise) || f.activeRequest.exercise != exercise ||
				f.activeRequest.Conversation() != f.shared.ID() || (old.Conversation() != f.shared.ID()) != (mode == "renew") {
				t.Fatal("wrong exercise or conversation after retirement")
			}
			f.audio()
			f.heard()
		})
	}
}

func TestRioTrainingLateSynthesisFailure(t *testing.T) {
	f := newLessonFixture(t)
	f.brief()
	f.failSpeech = true
	f.turn("call", lessonResult("tower", sampleClearance))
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
	f.turn("repeat the clearance", lessonResult("tower", "Reminder."))
	(&Transport{voiceService: f.voiceService}).Dispatch(late)
	f.audio()
	if f.spoken[len(f.spoken)-1] != "Reminder." {
		t.Fatal("stale failure affected fresh response")
	}

	f.heard()
}

func TestRioTrainingCanceledBrief(t *testing.T) {
	f := newLessonFixture(t)
	f.turn("begin", lessonResult("instructor", "old"))
	var old any
	select {
	case old = <-f.events:
	case <-time.After(5 * time.Second):
		t.Fatal("no reply")
	}
	f.transitionConversation(renewConversation)
	f.turn("begin", lessonResult("instructor", "current"))
	(&Transport{voiceService: f.voiceService}).Dispatch(old)
	f.audio()
	f.heard()
	if len(f.spoken) != 1 || f.spoken[0] != "current" {
		t.Fatal(f.spoken)
	}
}
