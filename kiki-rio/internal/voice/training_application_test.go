package voice

import (
	"context"
	"net"
	"net/http"
	"net/http/httptest"
	"slices"
	"strconv"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"

	"github.com/ryumiel/kiki/kiki-rio/internal/voiceruntime"
)

func startTestTrainingOwner(service *voiceService, scene trainingWriter) *trainingOperationState {
	state := &trainingOperationState{scene: scene}
	service.operation.legacyTraining = state
	return state
}

// Instrumented implementations identify the writer that actually commits.
func TestTrainingWriterCutoverAndRollbackAtActivityBoundary(t *testing.T) {
	for _, order := range [][2]string{{"previous", "next"}, {"next", "previous"}} {
		t.Run(order[0]+"-to-"+order[1], func(t *testing.T) {
			p := &voiceAttachment{attachment: &attachment{}, epoch: &deliveryEpoch{}}
			s := &voiceService{config: serviceConfig{mode: "training"}, current: p}
			var commits []string
			requestWriter := func(name string) {
				s.config.trainingWriter = func() trainingWriter {
					return &observedTrainingWriter{trainingScene: newTrainingScene(), commit: func() {
						commits = append(commits, name)
					}}
				}
			}
			selectActivity := func(action string) {
				t.Helper()
				if got := s.applyActivity(p, object{"op": action, "activity": "flight_training"}); got != "ok" {
					t.Fatalf("%s activity returned %s", action, got)
				}
				if s.operation.currentTraining() != nil {
					t.Fatal("activity transition retained or created a drill scene")
				}
			}
			verified := voiceruntime.Playback{Complete: true, Verified: true, Samples: 2, ExpectedSamples: 2}
			start := func(id string) (*voiceOperation, *trainingOperationState) {
				t.Helper()
				ctx, cancel := context.WithCancel(context.Background())
				t.Cleanup(cancel)
				op := &voiceOperation{state: conversation{id: id}, ctx: ctx, cancel: cancel}
				s.operation = op
				if !s.startLegacyTraining(op) {
					t.Fatal("fixture has no Training writer")
				}
				return op, op.currentTraining()
			}
			bind := func(state *trainingOperationState, r trainingReservation, output int) trainingReservation {
				t.Helper()
				p.output = output
				bound, ok := state.bind(r, p, p.epoch)
				if !ok {
					t.Fatal("could not bind reservation")
				}
				return bound
			}
			playBrief := func(op *voiceOperation, state *trainingOperationState) {
				t.Helper()
				r, ok := state.brief(op, p, 1, trainingDirection{Action: trainingBrief, Speaker: trainingInstructor})
				if !ok || !op.legacyTrainingPlayed(p, p.epoch, bind(state, r, 1), verified, "") {
					t.Fatal("briefing did not commit")
				}
			}
			attempt := func(op *voiceOperation, state *trainingOperationState) (trainingReservation, trainingInput) {
				t.Helper()
				in := state.input(op, p, p.epoch, 2, "pilot", trainingLessonInitial)
				r, ok := state.direct(in, trainingDirection{Action: trainingClearance, Speaker: trainingTower, Dialogue: trainingLessonClearance})
				if !ok {
					t.Fatal("attempt did not reserve output")
				}
				return bind(state, r, 2), in
			}
			assess := func(in trainingInput, summary string) {
				s.onProvider(providerFact{module: &trainingAssessmentResult{
					job: trainingAssessmentJob{input: in, id: in.trainingTurn()}, summary: summary, result: "correct",
				}})
			}
			requestWriter(order[0])
			selectActivity("start")
			oldOp, old := start("old-operation")
			requestWriter(order[1])
			playBrief(oldOp, old)
			oldReceipt, oldInput := attempt(oldOp, old)
			s.end()

			retryOp, retry := start("retry-operation")
			playBrief(retryOp, retry)
			s.end()
			if !slices.Equal(commits, []string{order[0], order[0]}) {
				t.Fatalf("writer changed within the selected activity: %v", commits)
			}

			selectActivity("end")
			selectActivity("start")
			op, current := start("new-operation")
			playBrief(op, current)
			receipt, in := attempt(op, current)
			if receipt.Output != oldReceipt.Output || in.Peer != oldInput.Peer {
				t.Fatal("fixture must reuse the peer and output number")
			}
			assess(oldInput, "retired result")
			if current.latestAssessment != nil || current.scene.context().Attempt.State != trainingPending {
				t.Fatal("retired result reached the current attempt")
			}
			assess(in, "current result")
			if record := current.latestAssessment; record == nil || record.Summary != "current result" {
				t.Fatal("current result did not reach the current attempt")
			}
			if op.legacyTrainingPlayed(p, p.epoch, oldReceipt, verified, "") {
				t.Fatal("accepted a retired reservation on the same peer and output")
			}
			for _, bad := range []voiceruntime.Playback{
				{Verified: true, Samples: 2, ExpectedSamples: 2},
				{Complete: true, Samples: 2, ExpectedSamples: 2},
				{Complete: true, Verified: true, Samples: 1, ExpectedSamples: 2},
			} {
				if op.legacyTrainingPlayed(p, p.epoch, receipt, bad, "") {
					t.Fatalf("accepted invalid playback: %+v", bad)
				}
			}
			p.output++
			if op.legacyTrainingPlayed(p, p.epoch, receipt, verified, "") {
				t.Fatal("accepted playback for the wrong output")
			}
			p.output--
			if current.scene.context().Stage != trainingInitial ||
				!slices.Equal(commits, []string{order[0], order[0], order[1]}) {
				t.Fatalf("invalid playback committed progression: %v", commits)
			}
			if !op.legacyTrainingPlayed(p, p.epoch, receipt, verified, "") ||
				op.legacyTrainingPlayed(p, p.epoch, receipt, verified, "") ||
				current.scene.context().Stage != trainingReadback ||
				!slices.Equal(commits, []string{order[0], order[0], order[1], order[1]}) {
				t.Fatalf("expected one progression commit by the current writer: %v", commits)
			}
		})
	}
}

type observedTrainingWriter struct {
	*trainingScene
	commit func()
}

func (s *observedTrainingWriter) delivered(r trainingReservation, d trainingDelivery) bool {
	if !s.trainingScene.delivered(r, d) {
		return false
	}
	s.commit()
	return true
}

func TestTrainingDisconnectSeparatesVoicePauseFromDrillRetirement(t *testing.T) {
	for _, tc := range []struct {
		name         string
		dropObserver bool
		handoff      bool
		setup        bool
		briefing     bool
		retire       bool
	}{
		{name: "non-voice peer", dropObserver: true, handoff: true},
		{name: "recoverable voice pause", handoff: true},
		{name: "pending setup", handoff: true, setup: true, retire: true},
		{name: "active hosted briefing", handoff: true, briefing: true, retire: true},
		{name: "standalone disconnect", retire: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			serviceCtx, stopService := context.WithCancel(context.Background())
			defer stopService()
			s := &voiceService{ctx: serviceCtx, config: serviceConfig{mode: "training", trainingWriter: fixtureTrainingWriter},
				peers: make(map[*voiceAttachment]struct{}), retiring: make(map[*voiceAttachment]struct{}), events: make(chan any)}
			s.shared.open()
			makePeer := func(handoff bool) *voiceAttachment {
				host, client := net.Pipe()
				t.Cleanup(func() { host.Close(); client.Close() })
				p := &voiceAttachment{conn: host, epoch: &deliveryEpoch{}, out: make(chan deliveryItem, 8),
					attachment: &attachment{shared: handoff, voiceHandoff: handoff, hello: true,
						session: &s.state, send: func(object) error { return nil }}}
				s.peers[p] = struct{}{}
				return p
			}
			voice, observer := makePeer(tc.handoff), makePeer(tc.handoff)
			s.current = voice
			if tc.handoff {
				if got := s.applyActivity(voice, object{"op": "start", "activity": "flight_training"}); got != "ok" || s.operation.currentTraining() != nil {
					t.Fatalf("Enable result=%s scene=%v", got, s.operation.currentTraining())
				}
			}
			ctx, cancel := context.WithCancel(s.ctx)
			defer cancel()
			op := &voiceOperation{ctx: ctx, cancel: cancel, origin: voice, state: conversation{id: "old-op"},
				pendingRoleStart: tc.setup}
			if !tc.setup {
				op.provider = &responderProvider{}
			}
			if tc.briefing {
				op.briefing = &hostedBriefingStart{peer: voice, epoch: voice.epoch}
			}
			s.operation = op
			state := startTestTrainingOwner(s, newTrainingScene())
			original := state.scene.(*trainingScene)
			receipt, ok := state.brief(op, voice, 1, trainingDirection{Action: trainingBrief, Speaker: trainingInstructor})
			if !ok {
				t.Fatal("could not reserve the departing peer's output")
			}
			voice.output = 1
			receipt, ok = state.bind(receipt, voice, voice.epoch)
			if !ok {
				t.Fatal("could not bind the departing peer's output")
			}
			// The generation has finished, while transport still awaits playback.
			voice.delivery = &deliveryState{role: true, roleEpoch: voice.epoch, trainingReservation: &receipt}
			voice.delivery.complete.Store(true)
			op.roleDeadline = make(chan time.Time, 1)
			deadlineStopped := false
			op.stopRoleDeadline = func() { deadlineStopped = true }
			if tc.dropObserver {
				s.detach(observer)
				if s.current != voice || s.voicePaused || op.currentTraining() != state || voice.epoch.revoked.Load() || deadlineStopped {
					t.Fatal("non-voice disconnect changed the live drill")
				}
				s.end()
				return
			}
			s.detach(voice)
			if op.roleDeadline != nil || !deadlineStopped {
				t.Fatal("departed voice retained a qualified-playback deadline")
			}
			if s.current != nil || s.voicePaused != tc.handoff || (s.operation == nil) != tc.retire {
				t.Fatalf("after detach: voice=%v paused=%v retired=%v", s.current, s.voicePaused, s.operation == nil)
			}
			evidence := voiceruntime.Playback{Complete: true, Verified: true, Samples: 1, ExpectedSamples: 1}
			if op.legacyTrainingPlayed(voice, voice.epoch, receipt, evidence, "") {
				t.Fatal("departed peer committed its output")
			}
			if !tc.handoff {
				if s.operation.currentTraining() != nil || s.selectedTrainingWriter != nil {
					t.Fatal("standalone disconnect retained Training authority")
				}
				return
			}
			delete(s.retiring, voice) // Simulate the departing writer's completion.
			if err := s.selectVoice(observer, command{data: object{"request_id": float64(1),
				"conversation_id": s.shared.id, "voice_revision": strconv.FormatUint(s.voiceRevision, 10)}}); err != nil || s.current != observer {
				t.Fatalf("explicit selection after pause failed: %v", err)
			}
			if !tc.retire {
				if op.currentTraining() != state || original.owner.Peer == receipt.ID.Peer {
					t.Fatal("recoverable pause failed to preserve and transfer the scene")
				}
				s.end()
				return
			}
			if s.operation.currentTraining() != nil || ctx.Err() == nil || s.activities.selection.id != LegacyTrainingActivity {
				t.Fatal("retired drill retained scene authority or discarded its activity")
			}
			s.config.openRole = func(ctx context.Context) (trainingRoleVoice, error) {
				<-ctx.Done()
				return nil, ctx.Err()
			}
			if err := s.beginVoiceOperation(observer, command{}, conversation{id: "fresh-op"}, nil); err != nil {
				t.Fatal(err)
			}
			fresh := s.operation.currentTraining()
			if fresh == nil || fresh == state || fresh.scene.context().Pending != trainingBrief {
				t.Fatal("fresh Start did not allocate a new scene under the same selection")
			}
			s.end()
			stopService()
			s.workers.Wait()
		})
	}
}

func TestTrainingVoiceDisconnectRecoversOnlyOutstandingDirectorWork(t *testing.T) {
	for _, tc := range []struct {
		name    string
		draft   bool
		settled bool
		submit  bool
		recover bool
	}{
		{name: "waiting for transcription"},
		{name: "submitted final", submit: true, recover: true},
		{name: "submitted draft", draft: true, recover: true},
		{name: "completed draft", draft: true, settled: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			testTrainingVoiceDisconnectDirector(t, tc.draft, tc.settled, tc.submit, tc.recover)
		})
	}
}

func testTrainingVoiceDisconnectDirector(t *testing.T, draft, settled, submit, recover bool) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	director := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		conn, err := websocket.Accept(w, r, nil)
		if err == nil {
			defer conn.CloseNow()
			conn.Read(ctx)
		}
	}))
	defer director.Close()
	conn, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(director.URL, "http"), nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.CloseNow()
	provider := &trainingProvider{director: conn, directorRecovery: make(chan struct{}, 1), inputs: make(chan trainingInput, 1)}
	provider.installDirectorRecovery(func(context.Context) (*websocket.Conn, error) {
		return nil, nil // Dispatch the recovery completion below.
	})
	s := &voiceService{ctx: ctx, config: serviceConfig{mode: "training"},
		peers: make(map[*voiceAttachment]struct{}), retiring: make(map[*voiceAttachment]struct{})}
	s.shared.open()
	host, client := net.Pipe()
	defer client.Close()
	voice := &voiceAttachment{conn: host, epoch: &deliveryEpoch{}, out: make(chan deliveryItem, 4),
		attachment: &attachment{shared: true, voiceHandoff: true, hello: true, send: func(object) error { return nil }}}
	next := &voiceAttachment{epoch: &deliveryEpoch{}, out: make(chan deliveryItem, 4),
		attachment: &attachment{shared: true, voiceHandoff: true, hello: true, send: func(object) error { return nil }}}
	s.peers[voice], s.peers[next] = struct{}{}, struct{}{}
	op := &voiceOperation{state: conversation{id: "active-drill"}, ctx: ctx, cancel: cancel, origin: voice, provider: provider}
	s.current, s.operation = voice, op
	state := startTestTrainingOwner(s, newTrainingScene())
	s.reserveGeneration(1, voice)
	final := state.input(op, voice, voice.epoch, 1, "pilot", trainingLessonInitial)
	if submit {
		s.sendTrainingInput(provider, final)
	}
	if draft {
		fence := new(atomic.Bool)
		op.draft = &trainingDraftState{turn: 1, epoch: voice.epoch, fence: fence}
		if settled {
			op.draft.result = &trainingDirectorResult{input: final}
		} else {
			work := final
			work.Draft, work.DraftFence = true, fence
			if !provider.acceptTrainingInput(work) {
				t.Fatal("could not queue the speculative request")
			}
		}
	}

	s.detach(voice)
	if (len(provider.directorRecovery) != 0) != recover || s.generation != nil ||
		op.currentTraining() != state || !s.voicePaused || op.directorRecovering != recover || op.draft != nil {
		t.Fatal("disconnect failed to preserve the drill and cancel only outstanding work")
	}
	delete(s.retiring, voice)
	if s.admissionBlocked() != recover {
		t.Fatal("voice selection should wait only for actual Director recovery")
	}
	if recover {
		<-provider.directorRecovery
		s.onProvider(providerFact{module: trainingDirectorRecovered{}})
	}
	if err := s.selectVoice(next, command{data: object{"request_id": float64(1),
		"conversation_id": s.shared.id, "voice_revision": strconv.FormatUint(s.voiceRevision, 10)}}); err != nil ||
		s.current != next || op.currentTraining() != state {
		t.Fatalf("successor did not resume the same Training scene: %v", err)
	}
}
