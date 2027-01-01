package voice

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

func TestTrainingPrimaryPendingRegistration(t *testing.T) {
	for _, phase := range []string{"transcript", "setup", "message", "response"} {
		for _, change := range []string{"unchanged", "disabled", "cancelled"} {
			t.Run(phase+"/"+change, func(t *testing.T) {
				f := newLessonFixture(t)
				f.endFallonActivity()
				src := fallonSource(t)
				f.memory = memoryFixture(t, src)
				agent := &primaryScript{setupFixture: newSetupFixture(t, setupFixtureOptions{})}
				f.config.trainingSession = func(l *trainingMaterials) trainingSession {
					return l.newPrimary(agent.setup.openTrainingPrimary)
				}
				lesson, err := f.startFallon(f.ctx)
				if err != nil || !f.beginFallonActivity() {
					t.Fatal("start", err)
				}
				t.Cleanup(func() { f.endFallonActivity() })
				path := f.memory.Path()
				replace := func() {
					src.Disabled = change == "disabled"
					raw, err := json.Marshal(object{"sources": []*memory.Source{src}})
					if err != nil {
						t.Fatal(err)
					}
					memoryWrite(t, path+".next", string(raw))
					if err := os.Rename(path+".next", path); err != nil {
						t.Fatal(err)
					}
				}
				f.nextToken++
				g := f.reserveGeneration(f.nextToken, f.current)
				if phase == "transcript" {
					replace()
				}
				f.decide(g, "Why?", nil)
				var resp object
				startResponse := func() {
					command := agent.wsCommand("response.create")
					resp = object{"id": "response", "metadata": command["response"].(object)["metadata"]}
					agent.provider(object{"type": "response.created", "response": resp})
				}
				finish := func() {
					agent.sendOrderedResult(resp, "before", primaryCall("final_line", `{"speaker_role":"instructor","line":"For separation."}`))
					f.event()
				}
				if phase == "transcript" {
					if len(lesson.guidance.held) != 1 || !f.currentRequest(g) || len(f.activities.localModels) != 0 {
						t.Fatal("final transcript lost or dispatched during registration")
					}
				} else {
					agent.commands = make(chan object, 32)
					agent.watch(agent.peers)
					session := agent.wsCommand("session.update")["session"]
					ack := func() { agent.provider(object{"type": "session.updated", "session": session}) }
					if phase != "setup" {
						ack()
						ack = agent.receiveMessage("user", "Why?")
					}
					if phase == "response" {
						ack()
						startResponse()
						replace()
						finish()
						if len(lesson.guidance.held) != 1 || len(f.current.out) != 0 || len(f.spoken) != 0 {
							t.Fatal("result not held for loader")
						}
					} else {
						replace()
						ack()
						select {
						case lesson.guidance.current.Load().changed <- struct{}{}:
						case <-f.events:
							t.Fatal("worker abandoned pending grant")
						case <-agent.commands:
							t.Fatal("worker dispatched before grant confirmation")
						case <-time.After(5 * time.Second):
							t.Fatal("worker did not await grant")
						}
					}
				}
				if change == "cancelled" {
					f.cancelRequest()
				}
				next, err := reloadMemory(f.ctx, path, f.memory)
				if err != nil {
					t.Fatal(err)
				}
				f.installMemoryRegistry(next)
				if change != "unchanged" {
					f.workers.Wait()
					if phase == "transcript" && agent.upgradeCount.Load() != 0 || len(agent.commands) != 0 || len(f.spoken) != 0 || len(f.current.out) != 0 || len(lesson.guidance.held) != 0 ||
						change == "disabled" && f.trainingActive() {
						t.Fatal("released a retired decision")
					}
					return
				}
				if phase == "transcript" {
					agent.connect()
				}
				if phase == "setup" || phase == "transcript" {
					agent.message("user", "Why?")
				}
				if phase != "response" {
					startResponse()
					finish()
				}
				if f.generation == nil {
					t.Fatal("lost completed decision after same-grant rebind")
				}
				f.audio()
				f.heard()
				agent.assistant("instructor", "For separation.")
				if len(f.spoken) != 1 || len(agent.history) != 2 || agent.upgradeCount.Load() != 1 {
					t.Fatal("reply did not resume exactly once")
				}
			})
		}
	}
}

func TestTrainingMaterials(t *testing.T) {
	g := newGitRequests(t)
	ctx := g.context()
	src := &memory.Source{SourceRef: &sources.SourceRef{ID: "fallon", Activity: "training", Kind: "git", Root: t.TempDir(), Branch: "main"}}
	gitDirectory(t, src)
	root := src.Root
	pin := strings.Repeat("a", 40)
	name := memoryConfig(t, src)
	open := func() *memory.Registry { return g.openSources(name, map[string]string{src.ID: pin}) }
	s := &voiceService{ctx: ctx, memory: open()}
	s.shared.Open()

	// Use the shipped files as the Git responses. Keep the expected paths
	// independent of the declaration and require only one read of common.md.
	const material = "lessons/intro/material.md"
	const rubric = "assessment/rubric.md"
	paths := []string{"activity.yaml", "common.md", "instructor.md", "lessons/intro/guidance.md", rubric, "curriculum.md", material}
	docs := map[string]gitDocument{}
	for i, path := range paths {
		file := filepath.Join("../../training/fallon", path)
		if path == material {
			file = "../../../docs/specs/radio-training-fallon-departure.md"
		}
		data, err := os.ReadFile(file)
		if err != nil {
			t.Fatal(err)
		}
		docs[path] = gitDocument{path, strings.Repeat(string(rune('1'+i)), 40), string(data)}
	}
	expectLoad := func() {
		t.Helper()
		g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
		for _, path := range paths {
			doc, ok := docs[path]
			if !ok {
				g.Expect(root, 1, "", "ls-tree", "-z", pin, "--", path)
				return
			}
			g.document(root, pin, doc)
		}
	}
	refuse := func(reason error) {
		t.Helper()
		if l, err := s.startFallon(ctx); l != nil || !errors.Is(err, reason) {
			t.Fatalf("unexpected admission or reason %v", err)
		}
	}
	start := func() *trainingMaterials {
		t.Helper()
		expectLoad()
		l, err := s.startFallon(ctx)
		if err != nil {
			t.Fatal(err)
		}
		return l
	}
	refuse(errInstructionPermission)
	grantInstructions(t, src, "training", fallonInstructions()...)
	replace := func() {
		t.Helper()
		raw, err := json.Marshal(object{"sources": []*memory.Source{src}})
		if err != nil {
			t.Fatal(err)
		}
		g.Check()
		memoryWrite(t, name+".next", string(raw))
		if err := os.Rename(name+".next", name); err != nil {
			t.Fatal(err)
		}
	}
	install := func(afterAcceptance func()) {
		t.Helper()
		replace()
		if active := s.lessonMaterials; active != nil {
			// A request races the watcher. Neither old nor new grants may be assumed.
			if in, err := active.input(); err == nil || in != (trainingInput{}) {
				t.Fatal("role input released before registry installation")
			}
			if active.ctx.Err() != nil {
				t.Error("lesson retired before checking the replacement registry")
			}
		}
		if !src.Disabled {
			g.Bind(root, src.Branch)
			if src.Branch != s.memory.Sources[0].Branch {
				g.Tip(root, src.Branch, pin, 1)
			}
		}
		next, err := reloadMemory(ctx, name, s.memory)
		if err != nil {
			t.Fatal(err)
		}
		if !next.IsCurrent() {
			t.Fatal("registry stale before service-loop acceptance")
		}
		if afterAcceptance != nil {
			afterAcceptance()
			if next.IsCurrent() {
				t.Fatal("replacement did not supersede accepted registry")
			}
		}
		s.installMemoryRegistry(next)
		g.Check()
	}
	reload := func() { install(nil) }
	reload()
	checkExcluded := func() {
		t.Helper()
		for _, ref := range fallonInstructions() {
			if !s.memory.Excluded(ref.Source, ref.Path) {
				t.Fatal("visible instruction", ref.Path)
			}
		}
	}
	checkExcluded()
	// Charge every assigned role, including both copies of common.md.
	total := len(docs["common.md"].text)
	for _, doc := range docs {
		total += len(doc.text)
	}
	s.memory.Limits.Output = total - 1
	expectLoad()
	if l, err := s.startFallon(ctx); l != nil || !errors.Is(err, errInstructionRead) {
		t.Error("admitted lesson above the combined byte limit")
	}
	s.memory.Limits.Output = total
	// The loader must use the local lesson while startup observes the
	// remote, and retain it after learning that the remote tip differs.
	const dest = "https://example.invalid/training"
	g.Origin(root, dest, 1)
	done := g.transfers(s.memory.Sources[0], listOrigin(dest, strings.Repeat("b", 40)))
	probe, entered, release := stallStartup(t, s.memory.StartGit)
	s.memory.StartGit = probe
	report := make(chan map[string]string, 1)
	checkRemote := s.memory.StartupCheck()
	go func() { report <- checkRemote(ctx) }()
	waitForFrontendSignal(t, entered, "no startup observation")
	a := start()
	s.activities.selection.Start(ReservedTrainingActivity, activityCoreBinding{})
	if !s.beginFallonActivity() || a.snapshot.Revision != pin {
		t.Fatal("local lesson unavailable during discovery")
	}
	g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
	director, err := a.input()
	if err != nil || director.instructions == "" || !strings.Contains(director.referenceData, "Radio practice") || !strings.Contains(director.referenceData, "Fallon departure lesson card") {
		t.Fatal("missing first lesson", err)
	}
	close(release)
	if got := <-report; got[src.ID] != "remote_differs" || s.memory.Sources[0].Baseline() != pin {
		t.Fatal(got)
	}
	done()
	g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
	if next, err := a.input(); err != nil || next != director || a.ctx.Err() != nil {
		t.Fatal("remote observation replaced or retired the lesson", err)
	}
	reload()
	g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
	if _, err := a.input(); err != nil {
		t.Fatal("unchanged grants lost the lesson", err)
	}
	// Reload the actual registration while the common media and response
	// callbacks still refer to the lesson admitted during remote discovery.
	f := newLessonFixture(t)
	oldService := s
	s = f.voiceService
	s.endFallonActivity()
	s.activities.selection = oldService.activities.selection
	s.memory, s.lessonMaterials = oldService.memory, a

	clock := newInterruptionClock()
	s.config.activityPlaybackNow = clock.now
	g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
	// Freeze both adapters just before claiming their leases. Replace the
	// registration, then let the workers observe the unresolved binding.
	ready, resume := make(chan struct{}, 2), make(chan struct{})
	unblock := sync.OnceFunc(func() { close(resume) })
	defer unblock()
	s.config.beforeActivityDispatch = func() {
		ready <- struct{}{}
		<-resume
	}
	awaitBinding := func() {
		t.Helper()
		// A wake without replacement must still leave the claim pending.
		select {
		case a.guidance.current.Load().changed <- struct{}{}:
		case <-s.events:
			t.Fatal("dispatch finished before registry decision")
		case <-time.After(5 * time.Second):
			t.Fatal("dispatch did not wait for the loader")
		}
	}
	f.turn("begin", lessonResult("instructor", "Call the tower."))
	waitForFrontendSignal(t, ready, "missing briefing")
	resume <- struct{}{}
	f.event()
	waitForFrontendSignal(t, ready, "missing synthesis")
	replace()
	resume <- struct{}{}
	awaitBinding()
	reload()
	f.audio()
	f.heard()

	g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
	f.turn("call", lessonResult("tower", sampleClearance))
	waitForFrontendSignal(t, ready, "missing first model")

	replace()
	unblock()
	awaitBinding()
	s.config.beforeActivityDispatch = nil
	reload()
	f.audio()
	reload()
	// Both the clearance and its receipt are final before the next PTT.
	// A pending registry decision must not turn that receipt into a retry.
	peer := f.current
	admit, busy, interrupt := peer.admit, peer.busy, peer.interrupt
	peer.admit = func(c command) bool { return s.admitInput(peer, c) }
	peer.busy = s.admissionBlocked
	peer.interrupt = func(c command) (bool, error) { return s.handleInterruption(peer, c) }
	clearance, delivery, original := peer.output, peer.delivery, s.activeRequest
	replace()
	f.heard()
	if !delivery.activityPlayed || peer.output != 0 || s.operation.activityPlaybackDeadline != nil {
		t.Fatal("clearance did not drain")
	}

	if err := peer.handle(command{kind: "utterance_start", data: object{
		"operation_id": peer.id(), "request_id": float64(35), "utterance_id": float64(2),
		"interruption": object{"kind": "none"},
	}}); err != nil || s.input == nil || original.Live() {
		t.Fatal("next capture not admitted", err)
	}

	reload()
	if err := f.receipt(clearance, 2, "complete"); err != nil {
		t.Fatal("retired receipt should be ignored", err)
	}
	peer.admit, peer.busy, peer.interrupt = admit, busy, interrupt
	if s.operation.activityPlaybackDeadline != nil {
		t.Error("valid playback lost or deadline left active after rebind")
	}
	if len(f.publicInput) != 2 || len(f.spoken) != 2 {
		t.Error("response left pending after rebind")
	}
	clock.nanos.Add(int64(61 * time.Second))
	if s.activityPlaybackTimedOut() {
		t.Fatal("completed clearance can still time out")
	}
	// This time both outcomes arrive before the replacement is installed.
	g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
	// Supply the finalized answer on that same input admission.
	readback := s.generationFor(s.input.request)
	s.input, peer.input = nil, 0
	f.decide(readback, "confirmed readback", lessonResult("instructor", sampleCompletion))
	f.audio()
	replace()
	f.heard()

	reload()
	if len(f.spoken) != 3 || f.spoken[2] != sampleCompletion {
		t.Fatal("lost deferred response")
	}
	g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
	f.turn("help", lessonResult("instructor", "Try again."))
	f.publishPCM()
	p := f.current
	output := p.output
	// Claims blocked on this same loader must not survive cancellation,
	// an expired adapter context or actual withdrawal.
	replace()
	blocked := func() (*clientActivityModelLease, <-chan bool) {
		t.Helper()
		job := clientActivityJob{local: &activityReply{ctx: a.ctx, guidance: &a.guidance}, media: clientActivityMedia{peer: p, epoch: p.epoch}}
		s.leaseActivityModel(&job, a.ctx, f.nextToken)
		result := make(chan bool, 1)
		go func() { result <- s.claimClientActivityJob(job.modelLease.ctx, job) }()
		awaitBinding()
		return job.modelLease, result
	}
	noClaim := func(lease *clientActivityModelLease, result <-chan bool) {
		t.Helper()
		ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
		defer cancel()
		if awaitTestValue(t, ctx, result) || lease.dispatch.started() {
			t.Fatal("retired work reached the adapter")
		}
	}
	canceled, canceledClaim := blocked()
	canceled.cancel()
	noClaim(canceled, canceledClaim)
	expired, cancel := context.WithDeadline(a.ctx, time.Now().Add(-time.Second))
	defer cancel()
	job := clientActivityJob{local: &activityReply{ctx: a.ctx, guidance: &a.guidance}, media: clientActivityMedia{peer: p, epoch: p.epoch}}
	s.leaseActivityModel(&job, a.ctx, f.nextToken)
	defer job.modelLease.cancel()
	if s.claimClientActivityJob(expired, job) || job.modelLease.dispatch.started() {
		t.Fatal("expired adapter claimed")
	}
	withdrawn, withdrawnClaim := blocked()
	src.Disabled = true
	reload()
	noClaim(withdrawn, withdrawnClaim)
	withdrawn.cancel()
	if p.output != 0 || s.operation.activityPlaybackDeadline != nil {
		t.Error("withdrawal left published output and timer active")
	}
	aborted := false
	for len(p.out) > 0 {
		item := <-p.out
		if item.message["type"] == "output_abort" && item.message["output_id"] == output {
			aborted = true
		}
	}
	if !aborted {
		t.Error("no abort after withdrawal")
	}
	if f.receipt(output, 2, "complete") == nil {
		t.Error("accepted withdrawn receipt")
	}
	oldService.memory, oldService.lessonMaterials = s.memory, s.lessonMaterials
	s = oldService
	if !errors.Is(context.Cause(a.ctx), errInstructionPermission) {
		t.Fatal("disabled source did not cancel pending work")
	}
	refuse(errInstructionPermission)
	src.Disabled = false
	reload()
	if _, err := a.input(); err == nil {
		t.Fatal("restoring access revived the old lesson")
	}
	// A failed registration can produce a current registry with an
	// unavailable source. This is a final decision for the active lesson.
	unavailable := start()
	replace()
	g.Repository(root, 1)
	g.Expect(root, 1, "", "check-ref-format", "refs/heads/"+src.Branch).StartErr = errors.New("Git unavailable")
	partial, err := reloadMemory(ctx, name, s.memory)
	if err != nil || !partial.IsCurrent() {
		t.Fatal("expected a current partial registry", err)
	}
	s.installMemoryRegistry(partial)
	if !errors.Is(context.Cause(unavailable.ctx), errInstructionPermission) || s.lessonMaterials != nil {
		t.Fatal("unavailable source did not cancel pending work")
	}
	refuse(errInstructionPermission)
	reload()
	if in, err := unavailable.input(); !errors.Is(err, errInstructionPermission) || in != (trainingInput{}) {
		t.Fatal("healthy registration revived the previous response", err)
	}

	// A lesson that has ended must not release a late response.
	parent, stop := context.WithCancel(ctx)
	expectLoad()
	stopped, err := s.startFallon(parent)
	stop()
	if err != nil {
		t.Fatal(err)
	}
	if in, err := stopped.input(); !errors.Is(err, context.Canceled) || in != (trainingInput{}) {
		t.Fatal("ended lesson released a response", err)
	}

	// A current registration can lose its checkout before the commit
	// check. Exercise the same admission and End path for both failures.
	for _, loss := range []string{"commit", "missing", "replaced"} {
		lost := start()
		active := newLessonFixture(t)
		active.endFallonActivity()
		active.memory, active.lessonMaterials = s.memory, lost
		if !active.beginFallonActivity() {
			t.Fatal("cannot activate pinned lesson")
		}
		active.nextToken++
		gen := active.reserveGeneration(active.nextToken, active.current)
		original := filepath.Join(t.TempDir(), "original")
		if loss == "commit" {
			g.Expect(root, 1, "", "cat-file", "-t", pin).Result.ExitCode = 1
		} else {
			if err := os.Rename(root, original); err != nil {
				t.Fatal(err)
			}
			if loss == "replaced" {
				gitDirectory(t, src)
			}
			expired, cancel := context.WithDeadline(ctx, time.Now().Add(-time.Second))
			err := lost.guidance.Load().verifyRequired(expired)
			cancel()
			if !errors.Is(err, errInstructionPermission) || lost.ctx.Err() != nil || !active.memory.IsCurrent() {
				t.Fatal("expired check retired the lesson", loss, err)
			}
		}
		active.routeTraining(gen, "begin")
		if !errors.Is(context.Cause(lost.ctx), errInstructionRead) ||
			active.activities.selection.ID != "" || active.activeRequest != nil || active.lessonMaterials != nil {
			t.Fatal("unavailable pin left the Activity or request active", loss)
		}
		if active.applyActivity(active.current, object{"op": "start", "activity": "dcs"}) == "already_selected" {
			t.Fatal("lost lesson blocked the next Start", loss)
		}
		if loss == "replaced" {
			if err := os.Rename(root, filepath.Join(t.TempDir(), "replacement")); err != nil {
				t.Fatal(err)
			}
		}
		if loss != "commit" {
			if err := os.Rename(original, root); err != nil {
				t.Fatal(err)
			}
		}
		if in, err := lost.input(); !errors.Is(err, errInstructionRead) || in != (trainingInput{}) {
			t.Fatal("restored checkout revived the old response", loss, err)
		}
		expectLoad()
		fresh, err := active.startFallon(ctx)
		if err != nil || !active.activities.selection.Start(ReservedTrainingActivity, activityCoreBinding{}) ||
			!active.beginFallonActivity() || fresh == lost {
			t.Fatal("fresh lesson unavailable after recovery", loss, err)
		}
		active.endFallonActivity()
	}

	// Observe checkout loss after dispatch, on the service loop. A stale
	// result has no authority to end a lesson, even when the pin is gone.
	for _, phase := range []string{"model", "speech", "played", "response", "canceled", "previous", "restored"} {
		active := newLessonFixture(t)
		active.endFallonActivity()
		lesson := start()
		active.memory, active.lessonMaterials = s.memory, lesson
		if !active.beginFallonActivity() {
			t.Fatal("cannot start", phase)
		}

		g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
		if phase == "response" {
			active.brief()
			g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
			active.turn("call", lessonResult("tower", sampleClearance))
		} else {
			active.turn("begin", lessonResult("instructor", "Begin."))
		}
		var result any
		if phase == "played" {
			active.audio()
		} else {
			if phase == "speech" {
				active.event()
			}
			wait, cancel := context.WithTimeout(t.Context(), 5*time.Second)
			result = awaitTestValue(t, wait, active.events)
			cancel()
		}
		switch phase {
		case "canceled":
			active.cancelRequest()
		case "previous":
			active.applyActivity(nil, object{"op": "end", "activity": ReservedTrainingActivity})
			lesson = start()
			active.lessonMaterials = lesson
			if !active.activities.selection.Start(ReservedTrainingActivity, activityCoreBinding{}) || !active.beginFallonActivity() {
				t.Fatal("replacement lesson")
			}
		}
		original := filepath.Join(t.TempDir(), "original")
		if err := os.Rename(root, original); err != nil {
			t.Fatal(err)
		}
		restore := func() {
			t.Helper()
			if err := os.Rename(original, root); err != nil {
				t.Fatal(err)
			}
		}
		if phase == "restored" {
			restore()
		}
		if phase == "played" {
			active.heard()
		} else {
			(&Transport{voiceService: active.voiceService}).Dispatch(result)
		}
		if phase != "restored" {
			restore()
		}
		switch phase {
		case "canceled", "previous":
			g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
			active.brief()
		case "restored":
			active.audio()
			active.heard()

		default:
			if !errors.Is(context.Cause(lesson.ctx), errInstructionRead) || active.activities.selection.ID != "" ||
				active.lessonMaterials != nil || active.activeRequest != nil || active.current.output != 0 {
				t.Fatal("observed source loss did not retire the lesson", phase)
			}
		}
		active.endFallonActivity()
	}

	// The writer can be the first observer of lost materials. Move the
	// checkout after the first frame and dispatch the observation only
	// after restoring it. A retired output cannot end another admission.
	for _, phase := range []string{"completion", "pcm", "canceled", "replaced", "new", "pending"} {
		lesson := start()
		active := newLessonFixture(t)
		active.endFallonActivity()
		active.memory, active.lessonMaterials = s.memory, lesson
		if !active.beginFallonActivity() {
			t.Fatal(phase)
		}

		if phase == "pcm" {
			active.config.activitySpeech = func(context.Context, string, bool) ([]byte, error) {
				return append([]byte{1, 2}, make([]byte, 2*maxFrame)...), nil
			}
		}
		g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
		active.turn("begin", lessonResult("instructor", "Begin."))
		active.event()
		active.event()
		p := active.current
		d := p.delivery
		original := filepath.Join(t.TempDir(), "original")
		conn := &memoryTranscriptConn{Conn: p.conn, onWrite: func() {
			if phase == "pending" {
				replace()
			} else if err := os.Rename(root, original); err != nil {
				t.Fatal(err)
			}
		}}
		p.conn = conn
		if phase == "pcm" {
			// Withhold output_done so only the second PCM frame can
			// report the loss after the first frame is written.
			audio, done := <-p.out, <-p.out
			if audio.pcm == nil || done.completed != d {
				t.Fatal("missing two-frame speech or completion")
			}
			p.out <- audio
		}
		close(p.out)
		if err := active.writeDelivery(p); err != nil {
			t.Fatal(err)
		}
		p.out = make(chan deliveryItem, 16)
		if !d.published.Load() || strings.Contains(conn.written.String(), "output_done") || strings.Count(conn.written.String(), "output_audio") != 1 {
			t.Fatal("unexpected frame sequence", phase)
		}
		if phase == "pending" {
			if len(active.events) != 0 {
				t.Fatal("pending registration reported loss")
			}
			reload()
			active.endFallonActivity()
			continue
		}
		if err := os.Rename(original, root); err != nil {
			t.Fatal(err)
		}
		if len(active.events) != 1 {
			t.Fatal("expected one writer observation", phase, len(active.events))
		}
		switch phase {
		case "canceled":
			active.cancelRequest()
		case "replaced":
			active.withdrawDCSOutput(p)
		case "new":
			active.applyActivity(nil, object{"op": "end", "activity": ReservedTrainingActivity})
			lesson = start()
			active.lessonMaterials = lesson
			if !active.activities.selection.Start(ReservedTrainingActivity, activityCoreBinding{}) || !active.beginFallonActivity() {
				t.Fatal("new lesson")
			}
		}
		for len(active.events) > 0 {
			active.event()
		}
		if phase == "completion" || phase == "pcm" {
			if !errors.Is(context.Cause(lesson.ctx), errInstructionRead) || active.activities.selection.ID != "" ||
				active.activeRequest != nil || p.output != 0 || active.operation != nil && active.operation.activityPlaybackDeadline != nil {
				t.Fatal("writer did not retire lost output", phase)
			}
		} else if lesson.ctx.Err() != nil || active.lessonMaterials != lesson {
			t.Fatal("retired output canceled a live lesson", phase)
		}
		active.endFallonActivity()
	}

	// The new branch has its own grants. Rebinding the old pin must fail.
	lesson := start()
	src.Branch = "second"
	src.InstructionTargets = nil
	grantInstructions(t, src, "training", fallonInstructions()...)
	reload()
	if in, err := lesson.input(); !errors.Is(err, errInstructionPermission) || in != (trainingInput{}) || s.lessonMaterials != nil {
		t.Fatal("lesson survived a branch change", err)
	}
	// A process restart must restore the same private designations.
	s.memory = open()
	checkExcluded()
	a = start()
	publish := func(next string) {
		t.Helper()
		g.Check()
		pin = next
		if !s.memory.Sources[0].FixtureAdopt(pin) {
			t.Fatal("cannot publish revision")
		}
	}
	if !s.beginFallonActivity() {
		t.Fatal("start A")
	}
	first := pin
	for i, path := range []string{material, "common.md", "instructor.md", "lessons/intro/guidance.md", rubric} {
		text := "# RevisionBravo " + path + "\n"
		if path == material {
			text += docs[path].text
		}
		docs[path] = gitDocument{path, strings.Repeat(string(rune('a'+i)), 40), text}
	}
	publish(strings.Repeat("b", 40))
	second := pin
	// Supersede a granting registry between acceptance and rebinding.
	// Access stays fenced until the next installation, but A must survive.
	install(replace)
	if in, err := a.input(); !errors.Is(err, errInstructionPermission) || in != (trainingInput{}) {
		t.Fatal("superseded installation released evaluator input", err)
	}
	if a.ctx.Err() != nil || s.lessonMaterials != a {
		t.Fatal("superseded installation retired lesson A", context.Cause(a.ctx))
	}
	reload()
	checkExcluded()
	// Enumerate every private path, but permit blob reads only for ordinary material.
	g.search(root, pin, true, gitDocument{path: rubric}, gitDocument{path: "common.md"}, docs["curriculum.md"], gitDocument{path: "instructor.md"}, gitDocument{path: "lessons/intro/guidance.md"}, docs[material])
	lookup := s.memory.Lookup("training")
	out := lookup.Read(ctx, memoryQuery("memory_search", "{\"query\":\"RevisionBravo\"}"))
	hits, _ := out["matches"].([]memory.Hit)
	if !lookup.VerifyReply(ctx, out, nil) || out["partial"] == true || len(hits) != 1 || hits[0].Path != material || hits[0].Version != pin {
		t.Fatal("ordinary lookup", out)
	}
	g.Check()
	check := func(l *trainingMaterials, rev, common, guide, brief, private, facts string) {
		t.Helper()
		g.Expect(root, 1, "commit\n", "cat-file", "-t", rev)
		in, err := l.input()
		if err != nil || !strings.Contains(in.referenceData, facts) {
			t.Fatal("lesson input", err)
		}
		for _, part := range []string{common, guide, brief, private} {
			if !strings.Contains(in.instructions, part) {
				t.Fatal("missing approved instructions")
			}
		}
	}
	check(a, first, "Radio practice roles", "Fallon coaching", "Flight Instructor", "Private coaching examples", "Fallon departure lesson card")
	if a.snapshot.Revision != first || strings.Contains(a.references[1].Text, "RevisionBravo") {
		t.Fatal("A changed")
	}
	// A failed replacement must leave a live conversation in A intact.
	owner := newLessonFixture(t)
	owner.endFallonActivity()
	owner.activities.selection = s.activities.selection
	owner.memory, owner.lessonMaterials = s.memory, a
	g.Expect(root, 1, "commit\n", "cat-file", "-t", first)
	owner.brief()
	g.Expect(root, 1, "commit\n", "cat-file", "-t", first)
	owner.turn("call", lessonResult("tower", sampleClearance))
	owner.audio()
	owner.heard()
	history := owner.shared.Snapshot()
	if len(history) != 2 || history[0].payload["text"] != "Call the tower." || history[1].payload["text"] != sampleClearance {
		t.Fatal("unexpected public history during replacement")
	}
	card := docs[material]
	for _, text := range []string{"   ", "\xff"} {
		bad := card
		bad.text = text
		docs[material] = bad
		expectLoad()
		refuse(errInstructionRead)
		if s.lessonMaterials != a || a.ctx.Err() != nil || a.snapshot.Revision != first {
			t.Fatal("failed Start displaced A")
		}

		if !owner.currentExercise(a) {
			t.Fatal("failed Start lost exercise")
		}
	}
	docs[material] = card
	b := start()
	if b.selectionRevision == 0 || b.snapshot.Revision != second || !strings.Contains(b.references[1].Text, "RevisionBravo") {
		t.Fatal("B not selected", b.snapshot)
	}
	if a.ctx.Err() == nil {
		t.Fatal("old lesson active")
	}
	check(b, second, "common.md", "guidance.md", "instructor.md", "rubric.md", "RevisionBravo")
	// Replace on the same service while A still owns the common voice
	// lane. A rejected B must leave even a queued completion intact.
	for _, phase := range []string{"speech", "pcm", "done", "invalid", "unchanged", "unrelated"} {
		f := newLessonFixture(t)
		f.memory = s.memory
		clock := newInterruptionClock()
		f.config.activityPlaybackNow = clock.now
		p, op, old := f.current, f.operation, f.lessonMaterials
		revision := f.activities.selection.Revision
		if phase == "unrelated" {
			f.nextToken++
			gen := f.reserveGeneration(f.nextToken, p)
			expectLoad()
			if _, err := f.startFallon(ctx); err != nil || !f.currentRequest(gen) {
				t.Fatal("unrelated request retired", err)
			}
			continue
		}
		f.turn("begin", lessonResult("instructor", "Start A."))
		switch phase {
		case "speech":
			f.event() // synthesis result has not reached the service loop
		case "done":
			f.audio()
		default:
			f.publishPCM()
		}
		oldID := p.output
		if phase != "unchanged" {
			if phase == "invalid" {
				bad := card
				bad.text = "   "
				docs[material] = bad
			}
			expectLoad()
			next, err := f.startFallon(ctx)
			docs[material] = card
			if phase == "invalid" {
				if !errors.Is(err, errInstructionRead) || next != nil || f.lessonMaterials != old || old.ctx.Err() != nil {
					t.Fatal("failed replacement disturbed A")
				}
			} else {
				if err != nil || next.selectionRevision == 0 || next.snapshot.Revision != second || old.ctx.Err() == nil {
					t.Fatal("failed to replace A", err)
				}
			}
		}
		if phase == "speech" {
			f.event() // late A synthesis
		}
		conn := &memoryTranscriptConn{Conn: p.conn}
		p.conn = conn
		close(p.out)
		if err := f.writeDelivery(p); err != nil {
			t.Fatal(err)
		}
		p.out = make(chan deliveryItem, 16)
		for len(f.events) > 0 {
			f.event()
		}
		wire := conn.written.String()
		if phase == "invalid" || phase == "unchanged" {
			if !strings.Contains(wire, "output_done") || strings.Contains(wire, "output_abort") {
				t.Fatal("lost A completion", phase, wire)
			}
			f.heard()

			continue
		}
		wantAbort := 0
		if oldID != 0 {
			wantAbort = 1
		}
		if strings.Contains(wire, "output_done") || strings.Count(wire, "output_abort") != wantAbort {
			t.Fatal("unexpected A retirement", phase, wire)
		}
		clock.nanos.Add(int64(61 * time.Second))
		if f.operation != op || f.current != p || f.activities.selection.Revision != revision || f.activeRequest != nil ||
			f.voiceSelectionBlock() != "" || op.activityPlaybackDeadline != nil || f.activityPlaybackTimedOut() {
			t.Fatal("A blocked B", phase)
		}

		g.Expect(root, 1, "commit\n", "cat-file", "-t", second)
		f.turn("begin", lessonResult("instructor", "Start B."))
		f.audio()
		id := p.output
		if oldID != 0 && f.receipt(oldID, 2, "complete") == nil {
			t.Fatal("late A receipt accepted")
		}

		f.heard()
		if f.receipt(id, 2, "complete") == nil {
			t.Fatal("duplicate B receipt accepted")
		}
	}
	// A worker can be between its last context check and dispatch.start.
	// The lease owner must already reject that claim when retirement returns.
	for _, phase := range []string{"replace", "end", "withdraw", "reject"} {
		f := newLessonFixture(t)
		f.memory = s.memory
		f.brief()
		ready, release := make(chan struct{}, 2), make(chan struct{})
		f.config.beforeActivityDispatch = func() {
			ready <- struct{}{}
			select {
			case <-release:
			case <-t.Context().Done():
			}
		}
		f.turn("call", lessonResult("tower", sampleClearance))
		waitForFrontendSignal(t, ready, "lesson model")

		f.config.beforeActivityDispatch = nil
		var pending []*clientActivityModelLease
		for lease := range f.activities.localModels {
			pending = append(pending, lease)
		}
		if len(pending) != 1 {
			t.Fatal("missing lesson lease")
		}
		other := clientActivityJob{media: clientActivityMedia{peer: f.current}}
		f.leaseActivityModel(&other, f.ctx, f.nextToken)
		f.activities.localModels[other.modelLease] = new(activityInstructions)
		switch phase {
		case "end":
			if f.applyActivity(nil, object{"op": "end", "activity": ReservedTrainingActivity}) != "ok" {
				t.Fatal("End")
			}
		case "withdraw":
			f.withdrawLesson(f.lessonMaterials, errInstructionPermission)
		case "replace":
			expectLoad()
			_, err := f.startFallon(ctx)
			if err != nil {
				t.Fatal(err)
			}

		case "reject":
			bad := card
			bad.text = "   "
			docs[material] = bad
			expectLoad()
			if _, err := f.startFallon(ctx); !errors.Is(err, errInstructionRead) {
				t.Fatal("accepted bad B")
			}
			docs[material] = card
		}
		if !other.modelLease.dispatch.start() {
			t.Fatal("unrelated lease retired", phase)
		}
		other.modelLease.cancel()
		delete(f.activities.localModels, other.modelLease)
		if phase != "reject" {
			for _, lease := range pending {
				if lease.dispatch.start() || lease.owner.Live() || lease.ctx.Err() == nil {
					t.Fatal("late claim after", phase)
				}
			}
		}
		close(release)
		if phase == "reject" {
			f.audio()
			f.heard()
			if len(f.spoken) != 2 || f.spoken[1] != sampleClearance {
				t.Fatal("lost original response")
			}
			continue
		}
		f.event()
		if len(f.activities.localModels) != 0 || len(f.publicInput) != 1 {
			t.Fatal("retired model entered adapter", phase)
		}
		if phase == "replace" && !f.trainingActive() {
			t.Fatal("retired model displaced replacement exercise")
		}
	}
	delete(docs, rubric)
	publish(strings.Repeat("c", 40))
	expectLoad()
	refuse(errInstructionRead)
	check(b, second, "common.md", "guidance.md", "instructor.md", "rubric.md", "RevisionBravo")
	targets := src.InstructionTargets
	src.InstructionTargets = targets[:len(targets)-1]
	// The common denial remains final even if the grant returns before installation.
	install(func() {
		src.InstructionTargets = targets
		replace()
	})
	checkExcluded()
	if !errors.Is(context.Cause(b.ctx), errInstructionPermission) {
		t.Fatal("rubric revocation did not cancel late response")
	}
	reload()
	if _, err := b.input(); !errors.Is(err, errInstructionPermission) {
		t.Fatal("restoring the rubric revived the canceled lesson")
	}
	src.AllowInstructions = false
	reload()
	checkExcluded()
	if _, err := b.input(); !errors.Is(err, errInstructionPermission) {
		t.Fatal("late response allowed after withdrawal")
	}
	refuse(errInstructionPermission)
	if len(s.shared.Snapshot()) != 0 {
		t.Fatal("lesson inputs entered shared history")
	}
}
