package voice

import (
	"context"
	"encoding/json"
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

type testTrainingInputProvider struct {
	streamingProvider
	finals chan string
	drafts chan string
}

func (p *testTrainingInputProvider) acceptTrainingDraft(op *voiceOperation, peer *voiceAttachment, epoch *deliveryEpoch, turn uint64, item, text string) bool {
	if p.drafts != nil {
		p.drafts <- item + ":" + text
	}
	return true
}

func TestTrainingProvisionalInputStaysPrivateDuringCapture(t *testing.T) {
	testTrainingProvisional(t, false, false)
}
func TestTrainingProvisionalRejectsSilence(t *testing.T) { testTrainingProvisional(t, true, false) }
func TestTrainingProvisionalRejectsWrongContent(t *testing.T) {
	testTrainingProvisional(t, false, true)
}
func testTrainingProvisional(t *testing.T, silence, wrongContent bool) {
	drafts := make(chan string, 2)
	f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		setup := cfg.setup
		cfg.setup = func(ctx context.Context, prompts object) (streamingProvider, error) {
			p, err := setup(ctx, prompts)
			if err != nil {
				return nil, err
			}
			p.(*realtimeProvider).trainingInput = true
			return &testTrainingInputProvider{streamingProvider: p, drafts: drafts}, nil
		}
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) {
			return &closingTrainingRole{closed: make(chan struct{})}, nil
		}
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	requestTurn(p, op, 4, 1, false)
	pcm := testPCM(2400, 13)
	if silence {
		pcm = make([]byte, len(pcm))
	}
	for start := 0; start < len(pcm); start += maxFrame * 2 {
		sendInputFrame(p, op, 1, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
		f.wsCommand("input_audio_buffer.append")
	}
	index := 0
	if wrongContent {
		index = 1
	}
	f.provider(object{"type": "conversation.item.input_audio_transcription.delta", "item_id": "item-1", "content_index": index, "delta": "begin "})
	f.provider(object{"type": "conversation.item.input_audio_transcription.delta", "item_id": "item-1", "content_index": index, "delta": "the drill"})
	f.wsBarrier()
	heartbeat(p)
	if silence || wrongContent {
		select {
		case got := <-drafts:
			t.Fatalf("invalid provisional admitted: %s", got)
		default:
		}
		f.noCreate()
		return
	}
	select {
	case got := <-drafts:
		if got != "item-1:begin the drill" {
			t.Fatal(got)
		}
	case <-f.ctx.Done():
		t.Fatal("complete provisional draft not admitted")
	}
	f.noCreate()
}

func TestTrainingDraftMatchedFinalReusesDecision(t *testing.T) {
	testTrainingDraftDecision(t, false, false, false, false, false, false)
}
func TestTrainingDraftMismatchRecoversBeforeFreshDecision(t *testing.T) {
	testTrainingDraftDecision(t, true, false, false, false, false, false)
}
func TestTrainingDraftMismatchCancelsHeldResponse(t *testing.T) {
	testTrainingDraftDecision(t, true, true, false, false, false, false)
}
func TestTrainingDraftWrongItemRecoversBeforeFinal(t *testing.T) {
	testTrainingDraftDecision(t, false, false, true, false, false, false)
}
func TestTrainingDraftCorrectionCancelsBeforeRelease(t *testing.T) {
	testTrainingDraftDecision(t, true, true, false, true, false, false)
}
func TestTrainingMismatchThenPTTReusesHeldRecovery(t *testing.T) {
	testTrainingDraftDecision(t, true, true, false, false, true, false)
}
func TestTrainingShortInputRetiresHeldDraft(t *testing.T) {
	testTrainingDraftDecision(t, true, true, false, false, false, true)
}

func testTrainingDraftDecision(t *testing.T, mismatch, holdDraft, wrongItem, correctWhileHeld, interruptRecovery, shortDiscard bool) {
	requests := make(chan string, 3)
	drafts := make(chan struct{}, 1)
	recovered := make(chan struct{}, 1)
	cleared := make(chan struct{}, 1)
	canceled := make(chan struct{}, 1)
	recovering := make(chan struct{}, 2)
	releaseRecovery := make(chan struct{})
	defer close(releaseRecovery)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer c.CloseNow()
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		if r.URL.RawQuery == "instructor" {
			c.Read(ctx)
			return
		}
		for {
			_, raw, err := c.Read(ctx)
			if err != nil {
				return
			}
			var request object
			if json.Unmarshal(raw, &request) != nil {
				return
			}
			response := request["response"].(map[string]any)
			id := response["metadata"].(map[string]any)["request"]
			input := response["input"].([]any)[0].(map[string]any)["content"].([]any)[0].(map[string]any)["text"].(string)
			var host object
			if json.Unmarshal([]byte(input), &host) != nil {
				return
			}
			phase := host["phase"].(string)
			requests <- phase
			if holdDraft && phase == "speculative" {
				if _, _, err := c.Read(ctx); err != nil && ctx.Err() == nil {
					canceled <- struct{}{}
				}
				return
			}
			direction := object{"action": "clearance", "speaker": "tower", "slow": false, "context": "", "dialogue": trainingLessonClearance}
			if phase == "released" && mismatch {
				direction = object{"action": "clarify", "speaker": "tower", "slow": false, "context": "", "dialogue": "Gunfighter One One, repeat the complete initial call when ready."}
			}
			args, _ := json.Marshal(direction)
			for _, event := range []object{{"type": "response.created", "response": object{"id": "response-" + phase, "metadata": object{"request": id}}}, {"type": "response.done", "response": object{"id": "response-" + phase, "status": "completed", "metadata": object{"request": id}, "output": []object{{"type": "function_call", "id": "call-" + phase, "name": "radio_scene", "arguments": string(args)}}}}} {
				b, _ := json.Marshal(event)
				if c.Write(ctx, websocket.MessageText, b) != nil {
					return
				}
			}
		}
	}))
	defer server.Close()
	f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		cfg.afterProviderFact = func(f providerFact) {
			if shortDiscard && f.kind == factCleared {
				cleared <- struct{}{}
			}
			if _, ok := f.module.(trainingDirectorRecovered); ok {
				recovered <- struct{}{}
			}
			if _, ok := f.module.(*trainingDraftResult); ok {
				drafts <- struct{}{}
			}
		}
		cfg.trainingWriter = func() trainingWriter {
			scene := newTrainingScene()
			scene.pending = ""
			return scene
		}
		setup := cfg.setup
		cfg.setup = func(ctx context.Context, prompts object) (streamingProvider, error) {
			base, err := setup(ctx, prompts)
			if err != nil {
				return nil, err
			}
			sockets := map[string]*websocket.Conn{"transcription": base.(*realtimeProvider).conn}
			for _, role := range []string{"director", "instructor"} {
				c, _, e := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http")+"?"+role, nil)
				if e != nil {
					for _, socket := range sockets {
						socket.CloseNow()
					}
					return nil, e
				}
				sockets[role] = c
			}
			provider, e := newTrainingProvider(sockets)
			if e != nil {
				return nil, e
			}
			provider.installDirectorRecovery(func(ctx context.Context) (*websocket.Conn, error) {
				if interruptRecovery {
					recovering <- struct{}{}
					select {
					case <-releaseRecovery:
					case <-ctx.Done():
						return nil, ctx.Err()
					}
				}
				c, _, e := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http")+"?director", nil)
				return c, e
			})
			return provider, nil
		}
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) {
			return &closingTrainingRole{closed: make(chan struct{})}, nil
		}
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	pcm := testPCM(2400, 13)
	if shortDiscard {
		pcm = testPCM(1200, 13)
	}
	requestTurn(p, op, 4, 1, false)
	for start := 0; start < len(pcm); start += maxFrame * 2 {
		sendInputFrame(p, op, 1, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
		f.wsCommand("input_audio_buffer.append")
	}
	draftItem := "current"
	if wrongItem {
		draftItem = "old-item"
	}
	f.provider(object{"type": "conversation.item.input_audio_transcription.delta", "item_id": draftItem, "content_index": 0, "delta": trainingLessonInitial})
	select {
	case phase := <-requests:
		if phase != "speculative" {
			t.Fatal(phase)
		}
	case <-f.ctx.Done():
		t.Fatal("missing private draft")
	}
	if !holdDraft {
		select {
		case <-drafts:
		case <-f.ctx.Done():
			t.Fatal("draft did not finish")
		}
	}
	if correctWhileHeld {
		f.provider(object{"type": "conversation.item.input_audio_transcription.delta", "item_id": "current", "content_index": 0, "delta": " Correction, not ready."})
		f.wsBarrier()
		select {
		case <-canceled:
		case <-f.ctx.Done():
			t.Fatal("changed provisional did not cancel before release")
		}
	}
	heartbeat(p)
	f.noCreate()
	endInput(p, op, 5, 1, len(pcm)/2)
	if shortDiscard {
		reply := p.read("reply")
		if reply["result"] != "not_ready" {
			t.Fatal(reply)
		}
		select {
		case <-canceled:
		case <-f.ctx.Done():
			t.Fatal("discard did not retire draft")
		}
		f.wsCommand("input_audio_buffer.clear")
		f.provider(object{"type": "input_audio_buffer.cleared", "event_id": "clear-1"})
		select {
		case <-cleared:
		case <-f.ctx.Done():
			t.Fatal("input clear acknowledgement was not processed")
		}
		select {
		case <-recovered:
		case <-f.ctx.Done():
			t.Fatal("recovery did not complete")
		}
		pcm = testPCM(2400, 13)
		sendTurn(p, op, 6, 2, pcm)
		f.commit(pcm)
		f.provider(f.committed("successor"))
		p.reply(7)
		f.provider(pilotFinal("successor", "repeat the call"))
		expectPilotFinal(p, op, "repeat the call")
		p.status(op, false, true)
		p.read("output_audio")
		p.read("transcript")
		p.read("output_done")
		return
	}
	f.wsCommand("input_audio_buffer.commit")
	f.provider(f.committed("current"))
	p.reply(5)
	final := trainingLessonInitial
	if mismatch {
		final = "Navy Fallon Tower, Gunfighter One One, holding short of Runway Three One Left, not ready for departure."
	}
	f.provider(pilotFinal("current", final))
	expectPilotFinal(p, op, final)
	if interruptRecovery {
		select {
		case <-recovering:
		case <-f.ctx.Done():
			t.Fatal("recovery not started")
		}
		stopAndStart(p, op, 6, 2, noStopReport())
		heartbeat(p)
		select {
		case <-recovering:
			t.Fatal("second recovery")
		default:
		}
		releaseRecovery <- struct{}{}
		p.reply(6)
		p.status(op, true, false)
		for start := 0; start < len(pcm); start += maxFrame * 2 {
			sendInputFrame(p, op, 2, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
		}
		endInput(p, op, 7, 2, len(pcm)/2)
		f.commit(pcm)
		f.provider(f.committed("successor"))
		p.reply(7)
		f.provider(pilotFinal("successor", "repeat the call"))
		expectPilotFinal(p, op, "repeat the call")
		p.status(op, false, true)
		p.read("output_audio")
		p.read("transcript")
		p.read("output_done")
		return
	}
	if mismatch || wrongItem {
		select {
		case phase := <-requests:
			if phase != "released" {
				t.Fatal(phase)
			}
		case <-f.ctx.Done():
			t.Fatal("missing fresh decision after mismatch")
		}
		if holdDraft && !correctWhileHeld {
			select {
			case <-canceled:
			case <-f.ctx.Done():
				t.Fatal("stale draft was not canceled")
			}
		}
	}
	p.status(op, false, true)
	frame := p.read("output_audio")
	transcript := p.read("transcript")
	want := trainingLessonClearance
	if mismatch {
		want = "Gunfighter One One, repeat the complete initial call when ready."
	}
	if transcript["role"] != "tower" || transcript["text"] != want {
		t.Fatal(transcript)
	}
	p.read("output_done")
	if !mismatch && !wrongItem {
		heartbeat(p)
		select {
		case phase := <-requests:
			t.Fatalf("matched draft was not reused: %s", phase)
		default:
		}
	}
	p.send(object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "played_samples": 1, "state": "complete"})
	p.status(op, false, false)
}

func TestInstructorContextOmitsInternalIdentity(t *testing.T) {
	scene := trainingSceneContext{Stage: trainingReadback, Attempt: &trainingAttempt{ID: trainingTurnID{Operation: "private-operation", Peer: "private-pointer", Epoch: 41, Turn: 92}, Stage: trainingInitial, Transcript: "learner words", State: trainingAssessed, Advisory: []trainingAdvisory{{Item: "runway", Reference: "31 left", Matched: true}}}}
	raw, err := json.Marshal(instructorSceneContext(scene))
	if err != nil {
		t.Fatal(err)
	}
	for _, forbidden := range []string{"private-operation", "private-pointer", `"Epoch"`, `"Turn"`} {
		if strings.Contains(string(raw), forbidden) {
			t.Fatalf("internal identity leaked: %s", raw)
		}
	}
	if !strings.Contains(string(raw), "learner words") || !strings.Contains(string(raw), "31 left") {
		t.Fatalf("assessment evidence lost: %s", raw)
	}
}

func (p *testTrainingInputProvider) acceptTrainingFinal(op *voiceOperation, peer *voiceAttachment, epoch *deliveryEpoch, turn uint64, item, text string) bool {
	p.finals <- text
	return true
}

type trainingCommitFixtureProvider struct{ testTrainingInputProvider }

func (*trainingCommitFixtureProvider) close() {}

func TestTrainingCommitWithProvisionalFinalNearDeliveryCapacity(t *testing.T) {
	for _, tc := range []struct {
		name string
		free int
	}{
		{"reply fills queue", 1},
		{"reply and transcript fit", 2},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			server, client := net.Pipe()
			defer server.Close()
			defer client.Close()
			s := &voiceService{
				ctx: ctx, config: serviceConfig{mode: "training"}, state: conversation{id: "operation"},
				retiring: make(map[*voiceAttachment]struct{}),
			}
			p := &voiceAttachment{conn: server, epoch: &deliveryEpoch{}, out: make(chan deliveryItem, deliveryQueueSize)}
			p.attachment = &attachment{session: &s.state, ready: true, send: func(m object) error {
				return p.enqueue(deliveryItem{message: m})
			}}
			provider := &trainingCommitFixtureProvider{}
			provider.finals = make(chan string, 1)
			op := &voiceOperation{state: s.state, ctx: ctx, cancel: cancel, provider: provider, writes: make(chan providerAction, 1)}
			s.current, s.operation = p, op
			s.peers = map[*voiceAttachment]struct{}{p: {}}
			t.Cleanup(func() {
				s.end()
				s.workers.Wait()
			})
			filled := cap(p.out) - tc.free
			for i := 0; i < filled; i++ {
				p.out <- deliveryItem{message: object{"type": "heartbeat"}}
			}
			ack := command{kind: "utterance_end", data: object{"request_id": 5, "operation_id": s.state.id}}
			dispatch := new(providerDispatch)
			if !dispatch.start() {
				t.Fatal("commit was not dispatched")
			}
			s.input = &inputLease{
				token: 1, origin: p, epoch: p.epoch, transition: providerCommit, transitionDispatch: dispatch, reply: &ack,
			}
			const text = "begin the drill"
			s.receivePilotFinal(providerFact{kind: factPilotFinal, item: "pilot-1", text: text})
			if s.input.provisional["pilot-1"] != text {
				t.Fatal("final was not staged before commit acknowledgment")
			}
			s.acknowledgeInput(providerFact{kind: factCommitted, item: "pilot-1", action: providerActionID{kind: providerCommit, turn: 1}})

			for i := 0; i < filled; i++ {
				<-p.out
			}
			if reply := (<-p.out).message; reply["type"] != "reply" || reply["result"] != "ok" || reply["request_id"] != 5 {
				t.Fatalf("commit reply = %v", reply)
			}
			if tc.free == 1 {
				if s.current != nil || s.operation != nil || s.generation != nil || s.pilot != nil {
					t.Fatal("full transcript queue did not retire the attachment and operation")
				}
				if _, open := <-p.out; open {
					t.Fatal("delivery queue remained open after detach")
				}
				select {
				case final := <-provider.finals:
					t.Fatalf("retired final reached Training provider: %q", final)
				default:
				}
			} else {
				if s.current != p || s.operation != op || s.generation == nil {
					t.Fatal("available delivery slots did not preserve the operation")
				}
				select {
				case final := <-p.out:
					if m := final.message; m["type"] != "transcript" || m["speaker"] != "pilot" || m["text"] != text {
						t.Fatalf("pilot transcript = %v", m)
					}
				default:
					t.Fatal("pilot transcript was not queued")
				}
				select {
				case final := <-provider.finals:
					if final != text {
						t.Fatalf("Training final = %q", final)
					}
				default:
					t.Fatal("Training provider did not receive the final")
				}
			}
			select {
			case action := <-op.writes:
				t.Fatalf("unexpected new provider action: %v", action.kind)
			default:
			}
		})
	}
}

func TestTrainingCommittedFinalDoesNotCreateGeneralResponse(t *testing.T) {
	finals := make(chan string, 2)
	f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		setup := cfg.setup
		cfg.setup = func(ctx context.Context, prompts object) (streamingProvider, error) {
			p, err := setup(ctx, prompts)
			if err != nil {
				return nil, err
			}
			return &testTrainingInputProvider{streamingProvider: p, finals: finals}, nil
		}
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) {
			return &closingTrainingRole{closed: make(chan struct{})}, nil
		}
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	pcm := testPCM(2400, 13)
	sendTurn(p, op, 4, 1, pcm)
	f.commit(pcm)
	f.provider(pilotFinal("wrong", "stale"))
	f.provider(pilotFinal("current", "ready for departure"))
	f.wsBarrier()
	f.provider(f.committed("current"))
	p.reply(5)
	expectPilotFinal(p, op, "ready for departure")
	select {
	case got := <-finals:
		if got != "ready for departure" {
			t.Fatal(got)
		}
	case <-f.ctx.Done():
		t.Fatal("current final was not admitted")
	}
	f.provider(pilotFinal("current", "duplicate"))
	f.wsBarrier()
	heartbeat(p)
	f.noCreate()
	select {
	case got := <-finals:
		t.Fatalf("duplicate final admitted: %q", got)
	default:
	}
}

func TestTrainingSilenceIsClearedWithoutCommit(t *testing.T) {
	f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		setup := cfg.setup
		cfg.setup = func(ctx context.Context, prompts object) (streamingProvider, error) {
			p, err := setup(ctx, prompts)
			if err != nil {
				return nil, err
			}
			return &testTrainingInputProvider{streamingProvider: p, finals: make(chan string, 1)}, nil
		}
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) {
			return &closingTrainingRole{closed: make(chan struct{})}, nil
		}
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	requestTurn(p, op, 4, 1, false)
	pcm := make([]byte, 4800)
	for start := 0; start < len(pcm); start += maxFrame * 2 {
		sendInputFrame(p, op, 1, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
		f.wsCommand("input_audio_buffer.append")
	}
	endInput(p, op, 5, 1, len(pcm)/2)
	f.wsCommand("input_audio_buffer.clear")
}

func TestTrainingOwnedSocketsReceiveAssociatedFinalAndCloseOnDetach(t *testing.T) {
	testTrainingClearanceDelivery(t, false, false, nil)
}
func TestTrainingInterruptedClearanceRepeatsOnFreshTurn(t *testing.T) {
	testTrainingClearanceDelivery(t, true, false, nil)
}
func TestTrainingStaleSynthesisResumesDeferredSuccessor(t *testing.T) {
	testTrainingClearanceDelivery(t, false, true, nil)
}

type clearanceCutoffCase struct {
	deferred bool
	when     string
}

func TestTrainingTowerCutoffWithinOwnerEvent(t *testing.T) {
	for _, order := range []string{"direct", "deferred"} {
		for _, when := range []string{"before", "at", "split"} {
			t.Run(order+"_"+when, func(t *testing.T) {
				testTrainingClearanceDelivery(t, false, false, &clearanceCutoffCase{deferred: order == "deferred", when: when})
			})
		}
	}
}

type heldTrainingRole struct {
	entered chan struct{}
	release <-chan struct{}
	first   bool
}

func (r *heldTrainingRole) Synthesize(context.Context, string, bool) ([]byte, error) {
	if !r.first {
		r.first = true
		r.entered <- struct{}{}
		<-r.release
	}
	return []byte{1, 2}, nil
}
func (*heldTrainingRole) Close() {}
func TestTrainingInterruptedDeliveryProjectsClarificationAndCompletion(t *testing.T) {
	for _, action := range []trainingAction{trainingClarify, trainingFinish} {
		provider := &trainingProvider{}
		p := &voiceAttachment{attachment: &attachment{output: 1}, epoch: &deliveryEpoch{}}
		s := &voiceService{operation: &voiceOperation{provider: provider, state: conversation{id: "current"}}}
		state := startTestTrainingOwner(s, newTrainingScene())
		reservation := trainingReservation{ID: trainingTurnID{Operation: "current"}, Action: action}
		s.rememberTrainingInterruption(p, &deliveryState{
			roleEpoch: p.epoch, trainingReservation: &reservation, trainingText: "Complete intended wording.",
		}, 12, true)
		retired := &deliveryState{roleEpoch: &deliveryEpoch{}, trainingReservation: &reservation, trainingText: "Retired words."}
		s.rememberTrainingInterruption(p, retired, 30, true)
		reservation.ID.Operation = "retired"
		retired.roleEpoch = p.epoch
		s.rememberTrainingInterruption(p, retired, 30, true)
		raw, err := provider.directorRequest(trainingInput{Turn: 1, Item: "item", Text: "repeat", Interrupted: state.interrupted}, "request")
		if err != nil {
			t.Fatal(err)
		}
		var request object
		if json.Unmarshal(raw, &request) != nil {
			t.Fatal("invalid request")
		}
		response := request["response"].(map[string]any)
		text := response["input"].([]any)[0].(map[string]any)["content"].([]any)[0].(map[string]any)["text"].(string)
		var body object
		if json.Unmarshal([]byte(text), &body) != nil {
			t.Fatal("invalid context")
		}
		observation := body["interruptedDelivery"].(map[string]any)
		if observation["action"] != string(action) || observation["fullyHeard"] != false || observation["playedSamples"] != float64(12) || observation["intendedText"] != "Complete intended wording." {
			t.Fatal(observation)
		}
	}
}
func testTrainingClearanceDelivery(t *testing.T, interrupt, held bool, cutoff *clearanceCutoffCase) {
	closed := make(chan struct{}, 2)
	directions := make(chan *trainingDirectorResult, 2)
	drained := make(chan trainingSceneContext, 2)
	beforeDrain := make(chan trainingSceneContext, 1)
	directorContexts := make(chan object, 2)
	instructorWrites := make(chan []byte, 1)
	assessorStarted := make(chan struct{}, 1)
	roleEntered := make(chan struct{}, 1)
	roleRelease := make(chan struct{})
	defer close(roleRelease)
	clock := newInterruptionClock()
	var clockArmed, writerArmed atomic.Bool
	var clockReads atomic.Int32
	writerRelease, terminalWritten := make(chan struct{}), make(chan struct{})
	releaseWriter := sync.OnceFunc(func() { close(writerRelease) })
	writerFinalized := make(chan bool, 1)
	reportObserved := make(chan struct{}, 1)
	sceneObserved := make(chan trainingSceneContext, 1)
	var observedScene *trainingScene // used only by owner callbacks
	var wrap func(net.Listener) net.Listener
	if cutoff != nil && cutoff.deferred {
		wrap = func(l net.Listener) net.Listener {
			return timeoutProofListener{Listener: l, armed: &writerArmed, release: writerRelease, holdTerminal: true, terminalWritten: terminalWritten}
		}
	}
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer c.CloseNow()
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		if r.URL.RawQuery == "instructor" {
			_, raw, err := c.Read(ctx)
			if err == nil {
				instructorWrites <- raw
			}
			if err != nil && ctx.Err() == nil {
				closed <- struct{}{}
			}
			return
		}
		for {
			_, raw, err := c.Read(ctx)
			if err != nil {
				if ctx.Err() == nil {
					closed <- struct{}{}
				}
				return
			}
			var request object
			if json.Unmarshal(raw, &request) != nil {
				return
			}
			response := request["response"].(map[string]any)
			input := response["input"].([]any)[0].(map[string]any)["content"].([]any)[0].(map[string]any)["text"].(string)
			var directorContext object
			if json.Unmarshal([]byte(input), &directorContext) != nil {
				return
			}
			directorContexts <- directorContext
			requestID := response["metadata"].(map[string]any)["request"]
			responseID := "response-" + fmt.Sprint(requestID)
			for _, event := range []object{
				{"type": "response.created", "response": object{"id": responseID, "metadata": object{"request": requestID}}},
				{"type": "response.done", "response": object{"id": responseID, "status": "completed", "metadata": object{"request": requestID}, "output": []object{{"type": "function_call", "id": "call-" + fmt.Sprint(requestID), "name": "radio_scene", "arguments": `{"action":"clearance","speaker":"tower","slow":false,"context":"","dialogue":"Cleared for takeoff."}`}}}},
			} {
				b, _ := json.Marshal(event)
				if c.Write(ctx, websocket.MessageText, b) != nil {
					return
				}
			}
		}
	}))
	defer server.Close()
	providers := make(chan *trainingProvider, 1)
	f := newTrainingRealtimeFixtureWithConfig(t, wrap, nil, func(cfg *serviceConfig) {
		if cutoff != nil {
			deadline := clock.now().Add(60 * time.Second)
			cfg.roleNow = func() time.Time {
				if !clockArmed.Load() {
					return clock.now()
				}
				read := clockReads.Add(1)
				if cutoff.when == "at" || (cutoff.when == "split" && read > 1) {
					return deadline
				}
				return deadline.Add(-time.Nanosecond)
			}
			cfg.roleTimer = func(time.Duration) (<-chan time.Time, func()) { return clock.tick, func() {} }
			cfg.afterWriterFinal = func(d *deliveryState) { writerFinalized <- d.drainPending }
			cfg.afterVoiceCommand = func(c command) {
				if c.kind == "playback" && !clockArmed.Load() {
					reportObserved <- struct{}{}
				}
				if c.kind == "heartbeat" && clockArmed.Load() {
					sceneObserved <- observedScene.context()
				}
			}
		}
		cfg.trainingWriter = func() trainingWriter {
			observedScene = newTrainingScene()
			observedScene.pending = ""
			return observedScene
		}
		cfg.roleDrained = func(*deliveryState) { drained <- observedScene.context() }
		cfg.afterProviderFact = func(f providerFact) {
			if result, ok := f.module.(*trainingDirectorResult); ok {
				directions <- result
				beforeDrain <- observedScene.context()
			}
		}
		setup := cfg.setup
		cfg.setup = func(ctx context.Context, prompts object) (streamingProvider, error) {
			base, err := setup(ctx, prompts)
			if err != nil {
				return nil, err
			}
			sockets := map[string]*websocket.Conn{"transcription": base.(*realtimeProvider).conn}
			for _, role := range []string{"director", "instructor"} {
				c, _, e := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http")+"?"+role, nil)
				if e != nil {
					for _, socket := range sockets {
						socket.CloseNow()
					}
					return nil, e
				}
				sockets[role] = c
			}
			provider, err := newTrainingProvider(sockets)
			if err == nil {
				provider.installAssessor(func(ctx context.Context) (*websocket.Conn, error) {
					assessorStarted <- struct{}{}
					<-ctx.Done()
					return nil, ctx.Err()
				})
				providers <- provider
			}
			return provider, err
		}
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) {
			if held {
				return &heldTrainingRole{entered: roleEntered, release: roleRelease}, nil
			}
			return &closingTrainingRole{closed: make(chan struct{})}, nil
		}
	})
	defer releaseWriter()
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	<-providers
	select {
	case <-assessorStarted:
	case <-f.ctx.Done():
		t.Fatal("optional assessor did not start")
	}
	pcm := testPCM(2400, 13)
	sendTurn(p, op, 4, 1, pcm)
	f.commit(pcm)
	f.provider(f.committed("current"))
	p.reply(5)
	f.provider(pilotFinal("other", "stale"))
	f.provider(pilotFinal("current", "  "))
	f.provider(pilotFinal("current", "correct final"))
	expectPilotFinal(p, op, "correct final")
	select {
	case result := <-directions:
		input := result.input
		if input.Item != "current" || input.Text != "correct final" || input.Operation == nil || input.Peer == nil || input.Epoch == nil || input.Turn == 0 || input.Scene.Pending != "" {
			t.Fatalf("bad associated input: %+v", input)
		}
	case <-f.ctx.Done():
		t.Fatal("missing associated input")
	}
	select {
	case scene := <-beforeDrain:
		if scene.Stage != trainingInitial || scene.Pending != trainingClearance {
			t.Fatalf("scene advanced before drain: %+v", scene)
		}
	case <-f.ctx.Done():
		t.Fatal("missing pre-drain scene")
	}
	if held {
		select {
		case <-roleEntered:
		case <-f.ctx.Done():
			t.Fatal("first synthesis did not start")
		}
		stopAndStart(p, op, 6, 2, noStopReport())
		p.reply(6)
		p.status(op, true, false)
		for start := 0; start < len(pcm); start += maxFrame * 2 {
			sendInputFrame(p, op, 2, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
		}
		endInput(p, op, 7, 2, len(pcm)/2)
		f.commit(pcm)
		f.provider(f.committed("successor"))
		p.reply(7)
		f.provider(pilotFinal("successor", "repeat clearance"))
		expectPilotFinal(p, op, "repeat clearance")
		select {
		case <-directions:
		case <-f.ctx.Done():
			t.Fatal("successor Director missing")
		}
		roleRelease <- struct{}{}
		p.status(op, false, true)
		p.read("output_audio")
		p.read("transcript")
		p.read("output_done")
		return
	}
	p.status(op, false, true)
	frame := p.read("output_audio")
	transcript := p.read("transcript")
	if transcript["role"] != "tower" || transcript["text"] != "Cleared for takeoff." {
		t.Fatal(transcript)
	}
	done := p.read("output_done")
	if done["output_id"] != frame["output_id"] || done["final_samples"] != float64(1) {
		t.Fatal(done)
	}
	if cutoff != nil {
		report := object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "played_samples": 1, "state": "complete"}
		if cutoff.deferred {
			waitSignal(t, f.ctx, terminalWritten)
			p.send(report)
			waitSignal(t, f.ctx, reportObserved)
			clockArmed.Store(true)
			releaseWriter()
		} else {
			select {
			case pending := <-writerFinalized:
				if pending {
					t.Fatal("direct receipt was unexpectedly deferred")
				}
			case <-f.ctx.Done():
				t.Fatal("writer did not finalize")
			}
			heartbeat(p) // Finish the writer owner event before arming the receipt clock.
			clockArmed.Store(true)
			p.send(report)
		}
		status := p.read("status")
		heartbeat(p) // Unexpected ordinary status or lost attachment fails this read.
		var scene trainingSceneContext
		select {
		case scene = <-sceneObserved:
		case <-f.ctx.Done():
			t.Fatal("missing post-receipt scene")
		}
		clockArmed.Store(false)
		if cutoff.deferred {
			select {
			case pending := <-writerFinalized:
				if !pending {
					t.Fatal("writer did not own the pending receipt")
				}
			case <-f.ctx.Done():
				t.Fatal("writer did not settle the pending receipt")
			}
		}
		if clockReads.Load() != 1 {
			t.Errorf("cutoff read %d times in one owner event", clockReads.Load())
		}
		if cutoff.when == "at" {
			if status["operation_id"] != nil || status["reason"] != "training_voice_unavailable" || status["output_active"] != false ||
				scene.Stage != trainingInitial || scene.Pending != trainingClearance || len(drained) != 0 {
				t.Fatalf("expired receipt completed or credited the clearance: %v, scene=%+v", status, scene)
			}
		} else {
			if status["operation_id"] != op || status["reason"] != "playback_progress" || status["output_active"] != false ||
				scene.Stage != trainingReadback || scene.Pending != "" || len(drained) != 1 {
				t.Fatalf("pre-cutoff receipt did not complete and credit once: %v, scene=%+v, credits=%d", status, scene, len(drained))
			}
			p.send(object{"type": "end", "request_id": 6, "operation_id": op})
			p.reply(6)
			p.status(nil, false, false)
		}
		p.send(object{"type": "start", "request_id": 7})
		fresh := p.reply(7)["operation_id"]
		if fresh == nil || fresh == op {
			t.Fatal("fresh Start did not create an operation")
		}
		p.status(fresh, false, false)
		return
	}
	if interrupt {
		<-directorContexts
		oldOutput := frame["output_id"]
		stopAndStart(p, op, 6, 2, estimatedStop(oldOutput, 1))
		p.status(op, false, false)
		p.reply(6)
		p.status(op, true, false)
		f.noCreate()
		select {
		case raw := <-instructorWrites:
			t.Fatalf("tower interruption touched instructor: %s", raw)
		default:
		}
		select {
		case scene := <-drained:
			t.Fatalf("interrupted clearance advanced: %+v", scene)
		default:
		}
		p.send(object{"type": "playback", "operation_id": op, "output_id": oldOutput, "played_samples": 1, "state": "complete"})
		heartbeat(p)
		for start := 0; start < len(pcm); start += maxFrame * 2 {
			sendInputFrame(p, op, 2, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
		}
		endInput(p, op, 7, 2, len(pcm)/2)
		f.commit(pcm)
		f.provider(f.committed("successor"))
		p.reply(7)
		f.provider(pilotFinal("successor", "repeat clearance"))
		expectPilotFinal(p, op, "repeat clearance")
		select {
		case result := <-directions:
			if result.input.Scene.Pending != trainingClearance {
				t.Fatalf("lost pending clearance: %+v", result.input.Scene)
			}
			context := <-directorContexts
			observation, ok := context["interruptedDelivery"].(map[string]any)
			if !ok || observation["action"] != "clearance" || observation["fullyHeard"] != false || observation["playedSamples"] != float64(1) {
				t.Fatalf("missing interrupted delivery: %v", context)
			}
		case <-f.ctx.Done():
			t.Fatal("missing successor decision")
		}
		select {
		case scene := <-beforeDrain:
			if scene.Stage != trainingInitial || scene.Pending != trainingClearance {
				t.Fatalf("invalid successor scene: %+v", scene)
			}
		case <-f.ctx.Done():
			t.Fatal("missing successor reservation")
		}
		p.status(op, false, true)
		frame = p.read("output_audio")
		p.read("transcript")
		p.read("output_done")
		if frame["output_id"] == oldOutput {
			t.Fatal("reused output identity")
		}
	}
	p.send(object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "played_samples": 1, "state": "complete"})
	p.status(op, false, false)
	select {
	case scene := <-drained:
		if scene.Stage != trainingReadback || scene.Pending != "" {
			t.Fatalf("clearance did not advance after drain: %+v", scene)
		}
	case <-f.ctx.Done():
		t.Fatal("missing measured scene drain")
	}
	f.provider(pilotFinal("current", "duplicate"))
	f.wsBarrier()
	heartbeat(p)
	f.noCreate()
	select {
	case input := <-directions:
		t.Fatalf("duplicate input: %+v", input)
	default:
	}
	p.c.Close()
	for i := 0; i < 2; i++ {
		select {
		case <-closed:
		case <-f.ctx.Done():
			t.Fatal("required socket did not close on detach")
		}
	}
}

func TestTrainingBriefUsesDedicatedInstructorAndMeasuredDrain(t *testing.T) {
	testTrainingInstructorDelivery(t, "brief")
}
func TestTrainingHelpPreservesPendingBrief(t *testing.T) {
	testTrainingInstructorDelivery(t, "instructor")
}
func TestTrainingInstructorRejectsMissingTranscript(t *testing.T) {
	testTrainingInstructorDelivery(t, "missing-transcript")
}
func TestTrainingInstructorRejectsSilentBrief(t *testing.T) {
	testTrainingInstructorDelivery(t, "silent-brief")
}
func TestTrainingInstructorCannotSupplyPilotFinal(t *testing.T) {
	testTrainingInstructorDelivery(t, "foreign-final")
}
func TestTrainingInstructorRejectsAudioBeforeItem(t *testing.T) {
	testTrainingInstructorDelivery(t, "unassociated")
}
func TestTrainingInterruptedBriefUsesInstructorHistoryAndRepeats(t *testing.T) {
	testTrainingInstructorDelivery(t, "interrupted")
}
func TestTrainingInstructorDeadlineReportsProviderLoss(t *testing.T) {
	testTrainingInstructorDelivery(t, "deadline")
}
func TestTrainingInstructorDeadlinePlaybackBeforeWriterFinal(t *testing.T) {
	testTrainingInstructorDelivery(t, "deadline-playback-first")
}
func TestTrainingInstructorDeadlineQueuedTerminalCannotAuthorizeReport(t *testing.T) {
	testTrainingInstructorDelivery(t, "deadline-queued")
}
func TestTrainingInstructorDeadlineRejectsMismatchedReport(t *testing.T) {
	testTrainingInstructorDelivery(t, "deadline-mismatch")
}
func TestTrainingInstructorDeadlineWithoutReport(t *testing.T) {
	testTrainingInstructorDelivery(t, "deadline-no-report")
}

func TestTrainingInstructorTimeoutReceiptRequiresClaimAndExactReport(t *testing.T) {
	for _, claimed := range []bool{false, true} {
		d := &deliveryState{instructor: true, terminalClaimed: claimed}
		p := &voiceAttachment{attachment: &attachment{output: 7, outputSamples: 42}, epoch: &deliveryEpoch{}, delivery: d}
		s := &voiceService{current: p, operation: &voiceOperation{state: conversation{id: "old-operation"}, roleDeadlineInstructor: true}}
		s.rememberTimedOutInstructor()
		if (p.timedOutInstructor != nil) != claimed {
			t.Fatalf("claimed=%v receipt=%v", claimed, p.timedOutInstructor)
		}
		if !claimed {
			continue
		}
		for _, report := range []object{
			{"operation_id": "wrong", "output_id": float64(7), "played_samples": float64(42), "state": "complete"},
			{"operation_id": "old-operation", "output_id": float64(8), "played_samples": float64(42), "state": "complete"},
			{"operation_id": "old-operation", "output_id": float64(7), "played_samples": float64(41), "state": "complete"},
			{"operation_id": "old-operation", "output_id": float64(7), "played_samples": float64(42), "state": "playing"},
		} {
			if p.consumeTimedOutInstructor(command{kind: "playback", data: report}) {
				t.Fatalf("accepted mismatch %v", report)
			}
		}
		report := command{kind: "playback", data: object{"operation_id": "old-operation", "output_id": float64(7), "played_samples": float64(42), "state": "complete"}}
		if !p.consumeTimedOutInstructor(report) || p.consumeTimedOutInstructor(report) {
			t.Fatal("exact receipt was not single use")
		}
	}
}

type recoveryInstaller interface {
	installDirectorRecovery(func(context.Context) (*websocket.Conn, error))
}

func TestTrainingInterruptWhileDirectorBlockedRecoversBeforeGrant(t *testing.T) {
	testTrainingDirectorRecovery(t, "resume")
}
func TestTrainingReadinessPauseRecoversBlockedDirectorBeforeGrant(t *testing.T) {
	testTrainingDirectorRecovery(t, "pause")
}
func TestTrainingEndPreemptsDirectorRecovery(t *testing.T) {
	testTrainingDirectorRecovery(t, "end")
}
func TestTrainingDetachPreemptsDirectorRecovery(t *testing.T) {
	testTrainingDirectorRecovery(t, "detach")
}
func testTrainingDirectorRecovery(t *testing.T, mode string) {
	entered := make(chan struct{}, 1)
	recoveryStarted := make(chan struct{}, 1)
	recovered := make(chan struct{}, 1)
	recoveryCanceled := make(chan struct{}, 1)
	lateClosed := make(chan struct{}, 1)
	releaseRecovery := make(chan struct{})
	defer close(releaseRecovery)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer c.CloseNow()
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		if r.URL.RawQuery == "director" {
			if _, _, err = c.Read(ctx); err == nil {
				entered <- struct{}{}
			}
		}
		if r.URL.RawQuery == "recovered" {
			_, raw, e := c.Read(ctx)
			if e != nil {
				if mode != "resume" {
					lateClosed <- struct{}{}
				}
				return
			}
			var request object
			if json.Unmarshal(raw, &request) != nil {
				return
			}
			id := request["response"].(map[string]any)["metadata"].(map[string]any)["request"]
			for _, event := range []object{{"type": "response.created", "response": object{"id": "recovered-response", "metadata": object{"request": id}}}, {"type": "response.done", "response": object{"id": "recovered-response", "status": "completed", "metadata": object{"request": id}, "output": []object{{"type": "function_call", "id": "call-new", "name": "radio_scene", "arguments": `{"action":"clarify","speaker":"tower","slow":false,"context":"","dialogue":"Repeat the full call."}`}}}}} {
				b, _ := json.Marshal(event)
				if c.Write(ctx, websocket.MessageText, b) != nil {
					return
				}
			}
		}
		c.Read(ctx)
	}))
	defer server.Close()
	f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		cfg.afterProviderFact = func(f providerFact) {
			if _, ok := f.module.(trainingDirectorRecovered); ok {
				recovered <- struct{}{}
			}
		}
		setup := cfg.setup
		cfg.setup = func(ctx context.Context, prompts object) (streamingProvider, error) {
			base, err := setup(ctx, prompts)
			if err != nil {
				return nil, err
			}
			sockets := map[string]*websocket.Conn{"transcription": base.(*realtimeProvider).conn}
			for _, role := range []string{"director", "instructor"} {
				c, _, e := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http")+"?"+role, nil)
				if e != nil {
					for _, socket := range sockets {
						socket.CloseNow()
					}
					return nil, e
				}
				sockets[role] = c
			}
			provider, err := newTrainingProvider(sockets)
			if err != nil {
				return nil, err
			}
			installer, ok := any(provider).(recoveryInstaller)
			if !ok {
				t.Error("director recovery capability missing")
				provider.close()
				return nil, errRealtime
			}
			installer.installDirectorRecovery(func(ctx context.Context) (*websocket.Conn, error) {
				recoveryStarted <- struct{}{}
				select {
				case <-releaseRecovery:
				case <-ctx.Done():
					recoveryCanceled <- struct{}{}
					if mode == "resume" {
						return nil, ctx.Err()
					}
					<-releaseRecovery
					lateCtx, cancel := context.WithTimeout(context.Background(), time.Second)
					defer cancel()
					c, _, err := websocket.Dial(lateCtx, "ws"+strings.TrimPrefix(server.URL, "http")+"?recovered", nil)
					return c, err
				}
				c, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http")+"?recovered", nil)
				return c, err
			})
			return provider, nil
		}
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) {
			return &closingTrainingRole{closed: make(chan struct{})}, nil
		}
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	pcm := testPCM(2400, 13)
	sendTurn(p, op, 4, 1, pcm)
	f.commit(pcm)
	f.provider(f.committed("current"))
	p.reply(5)
	f.provider(pilotFinal("current", "begin the drill"))
	expectPilotFinal(p, op, "begin the drill")
	select {
	case <-entered:
	case <-f.ctx.Done():
		t.Fatal("director did not receive request")
	}
	request := 6
	if mode == "pause" {
		p.send(object{"type": "media_ready", "request_id": 6, "ready": false})
		p.reply(6)
		p.status(op, false, false)
		p.send(object{"type": "media_ready", "request_id": 7, "ready": true})
		p.reply(7)
		p.status(op, false, false)
		request = 8
	}
	stopAndStart(p, op, request, 2, noStopReport())
	if mode == "pause" {
		busy := p.read("reply")
		if busy["request_id"] != float64(request) || busy["result"] != "busy" {
			t.Fatal(busy)
		}
	}
	select {
	case <-recoveryStarted:
	case <-f.ctx.Done():
		t.Fatal("recovery did not begin")
	}
	heartbeat(p)
	if mode == "detach" {
		p.c.Close()
		select {
		case <-recoveryCanceled:
		case <-f.ctx.Done():
			t.Fatal("recovery did not cancel on detach")
		}
		releaseRecovery <- struct{}{}
		select {
		case <-lateClosed:
		case <-f.ctx.Done():
			t.Fatal("late reconnect survived detach")
		}
		next := replacementPeer(t, f.ln, f.ctx)
		status := next.read("status")
		if status["operation_id"] != nil {
			t.Fatal(status)
		}
		heartbeat(next)
		return
	}
	if mode == "end" {
		p.send(object{"type": "end", "request_id": 7, "operation_id": op})
		pending := p.read("reply")
		if pending["request_id"] != float64(6) || pending["result"] != "not_ready" {
			t.Fatal(pending)
		}
		p.reply(7)
		p.status(nil, false, false)
		select {
		case <-recoveryCanceled:
		case <-f.ctx.Done():
			t.Fatal("recovery did not cancel on End")
		}
		releaseRecovery <- struct{}{}
		select {
		case <-lateClosed:
		case <-f.ctx.Done():
			t.Fatal("late reconnect survived End")
		}
		heartbeat(p)
		return
	}
	releaseRecovery <- struct{}{}
	if mode == "pause" {
		request++
		select {
		case <-recovered:
		case <-f.ctx.Done():
			t.Fatal("recovery not processed")
		}
		stopAndStart(p, op, request, 2, noStopReport())
		p.reply(request)
	} else {
		p.reply(request)
	}
	p.status(op, true, false)
	for start := 0; start < len(pcm); start += maxFrame * 2 {
		sendInputFrame(p, op, 2, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
	}
	endInput(p, op, request+1, 2, len(pcm)/2)
	f.commit(pcm)
	f.provider(f.committed("successor"))
	p.reply(request + 1)
	f.provider(pilotFinal("successor", "repeat the call"))
	expectPilotFinal(p, op, "repeat the call")
	p.status(op, false, true)
	frame := p.read("output_audio")
	transcript := p.read("transcript")
	if transcript["role"] != "tower" {
		t.Fatal(transcript)
	}
	p.read("output_done")
	p.send(object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "played_samples": 1, "state": "complete"})
	p.status(op, false, false)
}

type timeoutProofListener struct {
	net.Listener
	armed           *atomic.Bool
	release         chan struct{}
	holdTerminal    bool
	holdTranscript  bool
	terminalWritten chan struct{}
}

func (l timeoutProofListener) Accept() (net.Conn, error) {
	c, e := l.Listener.Accept()
	if e != nil {
		return nil, e
	}
	return &timeoutProofConn{Conn: c, armed: l.armed, release: l.release, holdTerminal: l.holdTerminal, holdTranscript: l.holdTranscript, terminalWritten: l.terminalWritten}, nil
}

type timeoutProofConn struct {
	net.Conn
	armed           *atomic.Bool
	release         chan struct{}
	holdTerminal    bool
	holdTranscript  bool
	terminalWritten chan struct{}
}

func (c *timeoutProofConn) Write(b []byte) (int, error) {
	if (c.holdTerminal && strings.Contains(string(b), `"type":"output_done"`)) || (c.holdTranscript && strings.Contains(string(b), `"speaker":"rio"`)) {
		n, err := c.Conn.Write(b)
		close(c.terminalWritten)
		<-c.release
		return n, err
	}
	if c.armed.CompareAndSwap(true, false) {
		<-c.release
	}
	return c.Conn.Write(b)
}
func TestTrainingInstructorCutoffWithinOwnerEvent(t *testing.T) {
	for _, order := range []string{"direct", "deferred"} {
		for _, mode := range []string{"before", "split", "at"} {
			t.Run(order+"_"+mode, func(t *testing.T) {
				testTrainingInstructorDelivery(t, "deadline-clock-"+order+"-"+mode)
			})
		}
	}
}

func testTrainingInstructorDelivery(t *testing.T, action string) {

	clockProof := strings.HasPrefix(action, "deadline-clock-")
	clockDeferred := strings.Contains(action, "clock-deferred")
	clockSplit := strings.HasSuffix(action, "-split")
	clockAt := strings.HasSuffix(action, "-at")
	var clockArmed atomic.Bool
	var clockReads atomic.Int32
	sceneObserved := make(chan trainingSceneContext, 1)
	var observedScene *trainingScene // owner callbacks only

	var armed atomic.Bool
	ownerEntered, ownerRelease, writerRelease := make(chan struct{}), make(chan struct{}), make(chan struct{})
	reportObserved := make(chan struct{}, 1)
	terminalWritten := make(chan struct{})
	releaseOwner := sync.OnceFunc(func() { close(ownerRelease) })
	releaseWriter := sync.OnceFunc(func() { close(writerRelease) })
	var wrap func(net.Listener) net.Listener
	if strings.HasPrefix(action, "deadline") {
		wrap = func(l net.Listener) net.Listener {
			return timeoutProofListener{Listener: l, armed: &armed, release: writerRelease, holdTerminal: action == "deadline-playback-first" || clockDeferred, holdTranscript: action == "deadline-queued", terminalWritten: terminalWritten}
		}
	}
	clock := newInterruptionClock()
	requests := make(chan object, 2)
	edits := make(chan object, 1)
	stopped := make(chan struct{}, 2)
	drained := make(chan trainingSceneContext, 1)
	beforeDrain := make(chan trainingSceneContext, 1)
	foreignFinal := make(chan struct{})
	foreignObserved := make(chan struct{}, 1)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer c.CloseNow()
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		if r.URL.RawQuery == "instructor" && action == "foreign-final" {
			<-foreignFinal
			b, _ := json.Marshal(pilotFinal("pilot-1", "foreign input"))
			if c.Write(ctx, websocket.MessageText, b) != nil {
				return
			}
		}
		serial := 0
		for {
			_, raw, err := c.Read(ctx)
			if err != nil {
				return
			}
			var request object
			if json.Unmarshal(raw, &request) != nil {
				return
			}
			if request["type"] == "conversation.item.truncate" {
				edits <- request
				b, _ := json.Marshal(editACK(request, "edit-ack-1"))
				if c.Write(ctx, websocket.MessageText, b) != nil {
					return
				}
				continue
			}
			if r.URL.RawQuery == "director" {
				response := request["response"].(map[string]any)
				id := response["metadata"].(map[string]any)["request"]
				directorAction := action
				if action == "unassociated" || action == "interrupted" || strings.HasPrefix(action, "deadline") || action == "missing-transcript" || action == "silent-brief" || action == "foreign-final" {
					directorAction = "brief"
				}
				arguments := fmt.Sprintf(`{"action":%q,"speaker":"instructor","slow":false,"context":"Respond to the request.","dialogue":""}`, directorAction)
				responseID := "director-" + fmt.Sprint(id)
				for _, v := range []object{{"type": "response.created", "response": object{"id": responseID, "metadata": object{"request": id}}}, {"type": "response.done", "response": object{"id": responseID, "status": "completed", "metadata": object{"request": id}, "output": []object{{"type": "function_call", "id": "call-" + fmt.Sprint(id), "name": "radio_scene", "arguments": arguments}}}}} {
					b, _ := json.Marshal(v)
					if c.Write(ctx, websocket.MessageText, b) != nil {
						return
					}
				}
			} else {
				serial++
				requests <- request
				response := request["response"].(map[string]any)
				token := response["metadata"].(map[string]any)["turn"].(string)
				responseID := fmt.Sprintf("instructor-%d", serial)
				events := []object{responseCreated(responseID, token)}
				if action != "unassociated" {
					events = append(events, object{"type": "response.output_item.added", "response_id": responseID, "item": object{"id": "assistant-" + responseID, "type": "message", "role": "assistant"}})
				}
				text := "Briefing delivered."
				if action == "missing-transcript" {
					text = ""
				}
				pcm := []byte{1, 2}
				if action == "silent-brief" {
					pcm = []byte{0, 0}
				}
				events = append(events, responsePCM(responseID, pcm), responsePartDone(responseID), assistantTerminalText(responseID, text))
				for _, v := range events {
					b, _ := json.Marshal(v)
					if c.Write(ctx, websocket.MessageText, b) != nil {
						return
					}
				}
			}
		}
	}))
	defer server.Close()
	f := newTrainingRealtimeFixtureWithConfig(t, wrap, nil, func(cfg *serviceConfig) {
		if strings.HasPrefix(action, "deadline") {
			if action == "deadline" || action == "deadline-mismatch" || action == "deadline-no-report" || (clockProof && !clockDeferred) {
				cfg.afterWriterFinal = func(*deliveryState) { close(ownerEntered); <-ownerRelease }
			}
			cfg.afterVoiceCommand = func(c command) {
				if c.kind == "playback" {
					reportObserved <- struct{}{}
				}
				if clockProof && clockArmed.Load() && c.kind == "heartbeat" {
					sceneObserved <- observedScene.context()
				}
			}
			cfg.roleNow = clock.now
			if clockProof {
				cutoff := clock.now().Add(60 * time.Second)
				cfg.roleNow = func() time.Time {
					if !clockArmed.Load() {
						return clock.now()
					}
					seen := clockReads.Add(1)
					if clockAt || (clockSplit && seen >= 2) {
						return cutoff
					}
					return cutoff.Add(-time.Nanosecond)
				}
			}
			cfg.roleTimer = func(time.Duration) (<-chan time.Time, func()) { return clock.tick, func() {} }
		}
		if action == "interrupted" {
			cfg.roleTimer = func(time.Duration) (<-chan time.Time, func()) {
				return make(chan time.Time), func() { stopped <- struct{}{} }
			}
		}
		cfg.afterProviderFact = func(f providerFact) {
			if f.auxiliary && f.kind == factPilotFinal {
				foreignObserved <- struct{}{}
			}
			if _, ok := f.module.(*trainingDirectorResult); ok {
				beforeDrain <- observedScene.context()
			}
		}
		setup := cfg.setup
		cfg.setup = func(ctx context.Context, prompts object) (streamingProvider, error) {
			base, err := setup(ctx, prompts)
			if err != nil {
				return nil, err
			}
			sockets := map[string]*websocket.Conn{"transcription": base.(*realtimeProvider).conn}
			for _, role := range []string{"director", "instructor"} {
				c, _, e := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http")+"?"+role, nil)
				if e != nil {
					for _, socket := range sockets {
						socket.CloseNow()
					}
					return nil, e
				}
				sockets[role] = c
			}
			return newTrainingProvider(sockets)
		}
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) {
			return &closingTrainingRole{closed: make(chan struct{})}, nil
		}
		cfg.trainingWriter = func() trainingWriter {
			observedScene = newTrainingScene()
			return observedScene
		}
		cfg.roleDrained = func(*deliveryState) { drained <- observedScene.context() }
	})
	defer releaseWriter()
	defer releaseOwner()
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	heartbeat(p)
	f.noCreate()
	select {
	case request := <-requests:
		t.Fatalf("Start was not silent: %v", request)
	default:
	}
	pcm := testPCM(2400, 13)
	sendTurn(p, op, 4, 1, pcm)
	f.commit(pcm)
	f.provider(f.committed("pilot-1"))
	p.reply(5)
	if action == "foreign-final" {
		close(foreignFinal)
		select {
		case <-foreignObserved:
		case <-f.ctx.Done():
			t.Fatal("foreign final not processed")
		}
	}
	words := "begin the drill"
	if action == "instructor" {
		words = "help me with the radio call"
	}
	f.provider(pilotFinal("pilot-1", words))
	expectPilotFinal(p, op, words)
	select {
	case request := <-requests:
		response := request["response"].(map[string]any)
		if request["type"] != "response.create" || response["instructions"] == nil || response["tools"] != nil || response["input"] != nil {
			t.Fatalf("unsafe instructor request: %v", request)
		}
	case <-f.ctx.Done():
		t.Fatal("no instructor request")
	}
	select {
	case scene := <-beforeDrain:
		if scene.Stage != trainingInitial || scene.Pending != trainingBrief {
			t.Fatalf("brief progressed before drain: %+v", scene)
		}
	case <-f.ctx.Done():
		t.Fatal("missing pre-drain scene")
	}
	if action == "missing-transcript" || action == "silent-brief" {
		p.status(op, false, true)
		for {
			raw, err := readLine(p.r)
			if err != nil {
				t.Fatal(err)
			}
			var event object
			if json.Unmarshal(raw, &event) != nil {
				t.Fatal(string(raw))
			}
			if event["type"] == "output_done" || event["type"] == "transcript" {
				t.Fatalf("unverified output completed: %v", event)
			}
			if event["type"] == "status" && event["operation_id"] == nil {
				break
			}
		}
		return
	}
	if action == "unassociated" {
		p.status(nil, false, false)
		return
	}
	p.status(op, false, true)
	frame := p.read("output_audio")
	transcript := p.read("transcript")
	if transcript["role"] != "instructor" || transcript["text"] != "Briefing delivered." {
		t.Fatal(transcript)
	}
	if action == "deadline-queued" {
		waitSignal(t, f.ctx, terminalWritten)
		clock.nanos.Add(int64(60 * time.Second))
		p.send(object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "played_samples": 1, "state": "complete"})
		if _, err := readLine(p.r); err == nil {
			t.Fatal("queued terminal admitted playback")
		}
		return
	}
	done := p.read("output_done")
	if done["output_id"] != frame["output_id"] {
		t.Fatal(done)
	}
	if clockProof {
		sendReport := func() {
			p.send(object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "played_samples": 1, "state": "complete"})
		}
		if clockDeferred {
			waitSignal(t, f.ctx, terminalWritten)
			sendReport()
			waitSignal(t, f.ctx, reportObserved)
			clockArmed.Store(true)
			releaseWriter()
		} else {
			waitSignal(t, f.ctx, ownerEntered)
			releaseOwner()
			heartbeat(p)
			clockArmed.Store(true)
			sendReport()
		}
		status := p.read("status")
		heartbeat(p)
		var scene trainingSceneContext
		select {
		case scene = <-sceneObserved:
		case <-f.ctx.Done():
			t.Fatal("missing scene observation")
		}
		credited := false
		select {
		case <-drained:
			credited = true
		default:
		}
		if clockReads.Load() != 1 {
			t.Fatalf("expected one cutoff decision, got %d", clockReads.Load())
		}
		if clockAt {
			if credited || scene.Pending != trainingBrief {
				t.Fatal("post-cutoff drain credited the briefing")
			}
			if status["operation_id"] != nil || status["reason"] != "provider_lost" {
				t.Fatal(status)
			}
		} else if status["operation_id"] != op || status["reason"] != "playback_progress" || status["output_active"] != false || !credited || scene.Pending != "" {
			t.Fatalf("pre-cutoff control did not complete the briefing: %v; scene=%+v, credited=%t", status, scene, credited)
		}
		return
	}
	if action == "deadline" || action == "deadline-playback-first" || action == "deadline-mismatch" || action == "deadline-no-report" {
		if action == "deadline" || action == "deadline-mismatch" || action == "deadline-no-report" {
			waitSignal(t, f.ctx, ownerEntered)
			armed.Store(true)
		} else {
			waitSignal(t, f.ctx, terminalWritten)
		}
		clock.nanos.Add(int64(60 * time.Second))
		played := 1
		if action == "deadline-mismatch" {
			played = 0
		}
		if action != "deadline-no-report" {
			p.send(object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "played_samples": played, "state": "complete"})
		}
		releaseOwner()
		if action == "deadline-mismatch" {
			if _, err := readLine(p.r); err == nil {
				t.Fatal("mismatched report accepted")
			}
			return
		}
		if action != "deadline-no-report" {
			waitSignal(t, f.ctx, reportObserved)
		}
		releaseWriter()
		status := p.read("status")
		if status["operation_id"] != nil || status["reason"] != "provider_lost" {
			t.Fatal(status)
		}
		select {
		case <-drained:
			t.Fatal("timed-out receipt credited scene")
		default:
		}
		heartbeat(p)
		p.send(object{"type": "start", "request_id": 6})
		fresh := p.reply(6)["operation_id"]
		if fresh == nil {
			t.Fatal("fresh Start failed")
		}
		p.status(fresh, false, false)
		return
	}
	if action == "interrupted" {
		oldOutput := frame["output_id"]
		stopAndStart(p, op, 6, 2, estimatedStop(oldOutput, 1))
		p.status(op, false, false)
		select {
		case <-stopped:
		case <-f.ctx.Done():
			t.Fatal("interrupted instructor deadline remained active")
		}
		select {
		case edit := <-edits:
			if edit["item_id"] != "assistant-instructor-1" || edit["audio_end_ms"] != float64(0) {
				t.Fatal(edit)
			}
		case <-f.ctx.Done():
			t.Fatal("missing instructor history correction")
		}
		p.reply(6)
		p.status(op, true, false)
		f.noCreate()
		select {
		case scene := <-drained:
			t.Fatalf("interrupted brief advanced: %+v", scene)
		default:
		}
		p.send(object{"type": "playback", "operation_id": op, "output_id": oldOutput, "played_samples": 1, "state": "complete"})
		heartbeat(p)
		for start := 0; start < len(pcm); start += maxFrame * 2 {
			sendInputFrame(p, op, 2, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
		}
		endInput(p, op, 7, 2, len(pcm)/2)
		f.commit(pcm)
		f.provider(f.committed("pilot-2"))
		p.reply(7)
		f.provider(pilotFinal("pilot-2", "repeat the briefing"))
		expectPilotFinal(p, op, "repeat the briefing")
		select {
		case <-requests:
		case <-f.ctx.Done():
			t.Fatal("missing repeated instructor request")
		}
		select {
		case scene := <-beforeDrain:
			if scene.Pending != trainingBrief {
				t.Fatal(scene)
			}
		case <-f.ctx.Done():
			t.Fatal("missing repeated reservation")
		}
		p.status(op, false, true)
		frame = p.read("output_audio")
		p.read("transcript")
		p.read("output_done")
		if frame["output_id"] == oldOutput {
			t.Fatal("output identity reused")
		}
	}
	select {
	case <-drained:
		t.Fatal("brief advanced before playback")
	default:
	}
	p.send(object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "played_samples": 1, "state": "complete"})
	p.status(op, false, false)
	select {
	case scene := <-drained:
		wantPending := trainingAction("")
		if action == "instructor" {
			wantPending = trainingBrief
		}
		if scene.Pending != wantPending || scene.Stage != trainingInitial {
			t.Fatal(scene)
		}
	case <-f.ctx.Done():
		t.Fatal("brief did not commit")
	}
}
