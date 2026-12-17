package voice

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

type fixtureActivityAudio struct {
	dispatch chan string
	onset    chan struct{}
	terminal chan struct{}
	edit     chan int
	editAck  chan struct{}
	failEdit bool
	samples  int
}

func (s *fixtureActivityAudio) generate(ctx context.Context, stop <-chan struct{}, claim func() bool, _, input string, emit func(providerFact) bool) (providerFact, error) {
	if !claim() {
		return providerFact{}, errActivityAudioRetired
	}
	part := assistantPart{item: "provider-item"}
	s.dispatch <- input
	emit(providerFact{kind: factCreated, response: "provider-response"})
	if s.onset != nil {
		select {
		case <-stop:
			return providerFact{kind: factTerminal, response: "provider-response", part: part, cancelled: true}, nil
		case <-ctx.Done():
			return providerFact{}, ctx.Err()
		case <-s.onset:
		}
	}
	samples := s.samples
	if samples == 0 {
		samples = 48
	}
	emit(providerFact{kind: factPCM, response: "provider-response", part: part, pcm: testPCM(samples, 5)})
	select {
	case <-stop:
		return providerFact{kind: factTerminal, response: "provider-response", part: part, cancelled: true}, nil
	case <-ctx.Done():
		return providerFact{}, ctx.Err()
	case <-s.terminal:
	}
	emit(providerFact{kind: factPartDone, response: "provider-response", part: part})
	return providerFact{kind: factTerminal, response: "provider-response", part: part, text: "Generated garden radio coaching"}, nil
}

func (s *fixtureActivityAudio) settle(ctx context.Context, _ providerFact, samples int) error {
	s.edit <- samples
	select {
	case <-s.editAck:
		if s.failEdit {
			return errRealtime
		}
		return nil
	case <-ctx.Done():
		return ctx.Err()
	}
}

func (*fixtureActivityAudio) close() {}

func registerAudioFixture(p *ownerFixturePeer) object {
	reg := p.answer(p.request("register", object{"publication_id": p.publication, "driven": true,
		"instructions": "Fictional radio lesson", "capability_ids": []string{}, "output_profiles": []object{
			{"id": "coach", "kind": "model_audio", "role": "garden_coach"},
			{"id": "desk", "kind": "role_voice", "role": "garden_desk"},
		}}), "ok")
	selected := p.answer(p.request("select", object{"activity_revision": reg["activity_revision"]}), "ok")
	return p.answer(p.request("start", object{"activity_revision": selected["activity_revision"]}), "ok")
}

func modelAudioFixtureRequest(p *ownerFixturePeer, media object, turn any, input string) int {
	return p.request("model_audio", object{
		"incarnation": media["incarnation"], "operation_id": media["operation_id"], "media_epoch": media["media_epoch"], "turn": turn,
		"output_profile_id": "coach", "instructions": "Coach the fictional radio lesson", "input": input,
	})
}

func TestActivityModelAudioDeletesUnplayedOnsetAndCompletedOutputs(t *testing.T) {
	for _, stopBeforeOnset := range []bool{true, false} {
		name := "after terminal"
		if stopBeforeOnset {
			name = "before onset"
		}
		t.Run(name, func(t *testing.T) {
			backend := &fixtureActivityAudio{
				dispatch: make(chan string, 1), terminal: make(chan struct{}, 1),
				edit: make(chan int, 1), editAck: make(chan struct{}, 1),
			}
			if stopBeforeOnset {
				backend.onset = make(chan struct{})
			}
			f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
				return &capabilityFixtureListener{Listener: ln}
			}, nil, func(cfg *serviceConfig) {
				owner := activityOwnerFixtureConfig()
				cfg.activityModel, cfg.activitySpeech = owner.activityModel, owner.activitySpeech
				cfg.activityAudio = func(context.Context) (activityAudioSession, error) { return backend, nil }
			})
			p := attachActivityFixture(t, f.ln, false, true, clientActivityModelAudioFeature)
			registerAudioFixture(p)
			p.startVoice()
			f.watch(f.peers)
			media := p.until("client_activity_fact", object{"event": "media"})
			request := modelAudioFixtureRequest(p, media, "0", "Fictional briefing")
			p.until("client_activity_fact", object{"event": "speech_admitted", "request_id": float64(request)})
			select {
			case <-backend.dispatch:
			case <-time.After(time.Second):
				t.Fatal("fixture did not start generating")
			}
			report := noStopReport()
			if !stopBeforeOnset {
				backend.terminal <- struct{}{}
				done := p.until("output_done", nil)
				p.answer(request, "executed")
				report = object{"kind": "position_unavailable", "output_id": done["output_id"]}
			}
			stopAndStart(p.peer, media["operation_id"], 104, 1, report)
			p.untilWithout("reply", object{"request_id": float64(104), "result": "ok"}, "output_audio", "output_done")
			select {
			case position := <-backend.edit:
				if position != 0 {
					t.Fatalf("unplayed audio settled at position %d", position)
				}
				backend.editAck <- struct{}{}
			case <-time.After(time.Second):
				t.Fatal("unplayed history was not settled")
			}
		})
	}
}

func TestActivityModelAudioRejectsCompletelySilentProviderOutput(t *testing.T) {
	for _, audible := range []bool{false, true} {
		t.Run(map[bool]string{false: "silence", true: "leading silence"}[audible], func(t *testing.T) {
			ctx, cancel := context.WithTimeout(t.Context(), 3*time.Second)
			defer cancel()
			server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				conn, err := websocket.Accept(w, r, nil)
				if err != nil {
					return
				}
				defer conn.CloseNow()
				_, raw, err := conn.Read(ctx)
				if err != nil {
					return
				}
				var request object
				if json.Unmarshal(raw, &request) != nil {
					return
				}
				metadata := request["response"].(object)["metadata"]
				send := func(event object) {
					frame, _ := json.Marshal(event)
					_ = conn.Write(ctx, websocket.MessageText, frame)
				}
				send(object{"type": "response.created", "response": object{"id": "r", "metadata": metadata}})
				send(object{"type": "response.output_audio.delta", "response_id": "r", "item_id": "i",
					"content_index": 0, "delta": base64.StdEncoding.EncodeToString(make([]byte, 96))})
				if audible {
					send(object{"type": "response.output_audio.delta", "response_id": "r", "item_id": "i",
						"content_index": 0, "delta": base64.StdEncoding.EncodeToString(testPCM(48, 7))})
				}
				send(object{"type": "response.output_audio.done", "response_id": "r", "item_id": "i", "content_index": 0})
				send(object{"type": "response.done", "response": object{"id": "r", "metadata": metadata, "status": "completed",
					"output": []object{{"id": "i", "type": "message", "role": "assistant", "status": "completed",
						"content": []object{{"type": "output_audio", "transcript": "Check in with Garden Desk."}}}},
				}})
			}))
			defer server.Close()
			conn, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http"), nil)
			if err != nil {
				t.Fatal(err)
			}
			session := &openAIActivityAudio{conn: conn, events: make(chan []byte, 8), cancel: cancel}
			defer session.close()
			go session.read(ctx)
			_, err = session.generate(ctx, nil, func() bool { return true }, "Fictional garden radio exercise", "Please brief me.", func(providerFact) bool { return true })
			if (err == nil) != audible {
				t.Fatalf("audible=%t: unexpected validation result %v", audible, err)
			}
		})
	}
}

func TestActivityModelAudioHistoryUsesConfirmedPlaybackOnMediaLoss(t *testing.T) {
	for _, test := range []struct {
		name         string
		interrupting bool
		report       stopReport
		expected     int
	}{
		{name: "detach after progress", expected: 432},
		{name: "failed write after stop report", interrupting: true, report: stopReport{samples: 900}, expected: 432},
		{name: "written stop position", interrupting: true, report: stopReport{samples: 470}, expected: 470},
		{name: "explicit position unavailable", interrupting: true, report: stopReport{delete: true}},
	} {
		t.Run(test.name, func(t *testing.T) {
			audio := &clientActivityModelAudio{stopped: make(chan struct{}), settled: make(chan struct{})}
			epoch := &deliveryEpoch{}
			p := &voiceAttachment{attachment: &attachment{played: 432}, epoch: epoch}
			delivery := &deliveryState{sent: 480, inFlightEnd: 960,
				activityOutput: &clientActivityOutput{media: clientActivityMedia{epoch: epoch}, modelAudio: audio}}
			p.delivery = delivery
			s := &voiceService{current: p, operation: &voiceOperation{}}
			if test.interrupting {
				s.operation.interrupt.current = &outputCorrection{origin: p, epoch: epoch, delivery: delivery,
					report: test.report, previousPlayed: 432}
				// The failed write has returned before the stop is processed.
				delivery.inFlightEnd = 0
				delivery.settleActivityPlayback(test.report.samples, p.played)
				s.dropInterruption(p, "")
			} else {
				s.retireActivityDelivery(p)
			}
			select {
			case <-audio.settled:
				if audio.samples != test.expected {
					t.Fatalf("settled at %d samples, wanted %d", audio.samples, test.expected)
				}
			default:
				t.Fatal("history remained pending after the attachment retired")
			}
		})
	}
}

func TestActivityModelAudioFullOwnerQueueDoesNotReenterRetirement(t *testing.T) {
	for _, path := range []string{"revoke delivery", "before first frame"} {
		t.Run(path, func(t *testing.T) {
			conn, peer := net.Pipe()
			defer conn.Close()
			defer peer.Close()
			if err := peer.SetReadDeadline(time.Now().Add(time.Second)); err != nil {
				t.Fatal(err)
			}
			epoch := &deliveryEpoch{}
			op := &voiceOperation{state: conversation{id: newConversationID()}, writes: make(chan providerAction)}
			p := &voiceAttachment{conn: conn, epoch: epoch, out: make(chan deliveryItem, 1),
				capabilityNegotiated: true, capabilityProvider: "fixture-provider",
				capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})},
				attachment: &attachment{hello: true, ready: true, output: 1, session: &op.state,
					activityFeatures: []string{clientActivityFeature, clientActivityOutputFeature}}}
			p.send = func(message object) error { return p.enqueue(deliveryItem{message: message}) }
			p.out <- deliveryItem{}
			p.publication = &capabilityPublication{peer: p}
			a := &clientActivity{definition: &clientActivityDefinition{publication: p.publication}, incarnation: newConversationID()}
			audio := &clientActivityModelAudio{stopped: make(chan struct{}), settled: make(chan struct{})}
			d := &deliveryState{activityOutput: &clientActivityOutput{activity: a, modelAudio: audio, request: 1,
				media: clientActivityMedia{op: op, peer: p, epoch: epoch, id: 1}}}
			p.delivery = d
			s := &voiceService{peers: map[*voiceAttachment]struct{}{p: {}}, current: p, operation: op,
				fences: make(map[*deliveryEpoch]*voiceAttachment)}
			s.activities.client = a
			s.shared.Open()
			var err error
			if path == "before first frame" {
				_, err = s.handleInterruption(p, command{kind: "utterance_start", data: object{
					"request_id": float64(2), "utterance_id": float64(1), "interruption": noStopReport(),
				}})
			} else {
				err = s.revokeDelivery(p)
			}
			if err == nil || !d.activityInterrupted || !epoch.revoked.Load() {
				t.Fatal("full output queue did not signal a fenced retirement")
			}
			if _, attached := s.peers[p]; !attached || s.current != p {
				t.Fatal("failed interruption fact detached inside the delivery transition")
			}
			if _, err = peer.Read(make([]byte, 1)); !errors.Is(err, io.EOF) {
				t.Fatalf("owner transport did not close after publication failure: %v", err)
			}
		})
	}
}

func TestActivityModelAudioWireFencesHistoryAndCreditsExactPlayback(t *testing.T) {
	for _, test := range []struct {
		name string
		fail bool
	}{
		{name: "confirmed history"},
		{name: "rejected correction", fail: true},
	} {
		t.Run(test.name, func(t *testing.T) { testActivityModelAudioWire(t, test.fail) })
	}
}

func testActivityModelAudioWire(t *testing.T, failEdit bool) {
	backend := &fixtureActivityAudio{
		dispatch: make(chan string, 4), terminal: make(chan struct{}, 1),
		edit: make(chan int, 4), editAck: make(chan struct{}, 1), failEdit: failEdit,
	}
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(cfg *serviceConfig) {
		owner := activityOwnerFixtureConfig()
		cfg.activityModel, cfg.activitySpeech = owner.activityModel, owner.activitySpeech
		cfg.activityAudio = func(context.Context) (activityAudioSession, error) { return backend, nil }
	})
	p := attachActivityFixture(t, f.ln, false, true, clientActivityModelAudioFeature)
	registerAudioFixture(p)
	p.startVoice()
	f.watch(f.peers)
	media := p.until("client_activity_fact", object{"event": "media"})
	op := media["operation_id"]
	modelAudioFixtureRequest(p, media, "0", "first fictional briefing")
	audio := p.until("output_audio", nil)
	if got := <-backend.dispatch; got != "first fictional briefing" {
		t.Fatal("first request was routed to the wrong executor")
	}
	p.send(object{"type": "heartbeat"})
	p.untilWithout("heartbeat", nil, "output_done", "client_activity_fact", "client_activity_reply")

	stopAndStart(p.peer, op, 104, 1, estimatedStop(audio["output_id"], 1))
	p.until("reply", object{"request_id": float64(104), "result": "ok"})
	select {
	case position := <-backend.edit:
		if position != 1 {
			t.Fatalf("unexpected interruption position: %d", position)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("model history was not settled")
	}

	pcm := testPCM(2400, 9)
	for start := 0; start < len(pcm); start += maxFrame * 2 {
		sendInputFrame(p.peer, op, 1, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
	}
	endInput(p.peer, op, 105, 1, len(pcm)/2)
	f.commit(pcm)
	f.provider(f.committed("garden-pilot"))
	f.provider(pilotFinal("garden-pilot", "Help with the fictional lesson"))
	media = p.until("client_activity_fact", object{"event": "turn"})
	second := modelAudioFixtureRequest(p, media, media["turn"], "current fictional help")
	p.until("client_activity_fact", object{"event": "speech_admitted", "request_id": float64(second)})
	select {
	case <-backend.dispatch:
		t.Fatal("successor dispatched before the previous provider settled history")
	default:
	}
	p.send(object{"type": "heartbeat"})
	p.untilWithout("heartbeat", nil, "output_audio", "output_done")
	backend.editAck <- struct{}{}
	if failEdit {
		p.answer(second, "unavailable")
		select {
		case <-backend.dispatch:
			t.Fatal("model dispatched using unsettled provider history")
		default:
		}
		return
	}
	backend.terminal <- struct{}{}
	done := p.until("output_done", nil)
	reply := p.answer(second, "executed")["output"].(object)
	if reply["transcript"] != "Generated garden radio coaching" || reply["output_id"] != done["output_id"] {
		t.Fatal("terminal did not bind generated transcript to delivery")
	}
	p.send(object{"type": "playback", "operation_id": op, "output_id": done["output_id"], "state": "complete", "played_samples": done["final_samples"]})
	p.until("client_activity_fact", object{"event": "played", "request_id": float64(second)})
	if m := p.until("conversation_event", nil)["event"].(object); m["speaker"] != "rio" || m["speaker_role"] != "garden_coach" {
		t.Fatalf("invalid actor/display-role association: %v", m)
	}
}

func TestActivityModelAudioEndBeforeAndAfterDispatchStartsFreshSession(t *testing.T) {
	for _, test := range []struct {
		name        string
		beforeClaim bool
	}{
		{name: "before claim", beforeClaim: true},
		{name: "after dispatch"},
	} {
		t.Run(test.name, func(t *testing.T) {
			before, release := make(chan struct{}, 1), make(chan struct{})
			var claims atomic.Int32
			opened := make(chan *fixtureActivityAudio, 2)
			cfg := activityOwnerFixtureConfig()
			if test.beforeClaim {
				cfg.beforeActivityDispatch = func() {
					if claims.Add(1) == 1 {
						before <- struct{}{}
						select {
						case <-release:
						case <-t.Context().Done():
						}
					}
				}
			}
			cfg.activityAudio = func(context.Context) (activityAudioSession, error) {
				session := &fixtureActivityAudio{
					dispatch: make(chan string, 1), onset: make(chan struct{}), terminal: make(chan struct{}, 1),
					edit: make(chan int, 1), editAck: make(chan struct{}, 1),
				}
				opened <- session
				return session, nil
			}
			listener := startActivityOwnerFixture(t, cfg)
			p := attachActivityFixture(t, listener, false, true, clientActivityModelAudioFeature)
			registerAudioFixture(p)
			p.startVoice()
			media := p.until("client_activity_fact", object{"event": "media"})
			modelAudioFixtureRequest(p, media, "0", "retired briefing")
			var old *fixtureActivityAudio
			select {
			case old = <-opened:
			case <-time.After(time.Second):
				t.Fatal("original session was not opened")
			}
			if test.beforeClaim {
				select {
				case <-before:
				case <-time.After(time.Second):
					t.Fatal("original claim was not reached")
				}
			} else {
				select {
				case <-old.dispatch:
				case <-time.After(time.Second):
					t.Fatal("original generation did not dispatch")
				}
			}
			p.answer(p.request("end", object{"incarnation": media["incarnation"]}), "ok")
			close(release)
			close(old.onset)
			newStart := registerAudioFixture(p)
			p.startVoice()
			newMedia := p.until("client_activity_fact", object{"event": "media", "incarnation": newStart["incarnation"]})
			if newMedia["incarnation"] == media["incarnation"] {
				t.Fatal("new Start reused the retired activity")
			}
			request := modelAudioFixtureRequest(p, newMedia, "0", "fresh briefing")
			select {
			case fresh := <-opened:
				close(fresh.onset)
				fresh.terminal <- struct{}{}
			case <-time.After(time.Second):
				t.Fatal("fresh incarnation did not open a separate session")
			}
			p.until("output_done", nil)
			p.answer(request, "executed")
			if test.beforeClaim {
				select {
				case <-old.dispatch:
					t.Fatal("generation dispatched after its activity ended")
				default:
				}
			}
		})
	}
}

// Pause after the worker has entered the adapter, before it starts the
// first write. The Activity session survives a General renewal.
type pausedActivityAudio struct {
	activityAudioSession
	entered, release chan struct{}
}

func (a *pausedActivityAudio) generate(ctx context.Context, stop <-chan struct{}, claim func() bool, instructions, input string, emit func(providerFact) bool) (providerFact, error) {
	a.entered <- struct{}{}
	select {
	case <-ctx.Done():
		return providerFact{}, ctx.Err()
	case <-a.release:
	}
	return a.activityAudioSession.generate(ctx, stop, claim, instructions, input, emit)
}

func TestRequestActivityAudioSocket(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	s, p := requestFixture(t)
	s.events = make(chan any, 12)
	client, remote := instructionSocket(t, ctx)
	audio := &openAIActivityAudio{conn: client, events: make(chan []byte, 8), cancel: cancel}
	go audio.read(ctx)
	a := &clientActivity{ctx: ctx, definition: &clientActivityDefinition{publication: &capabilityPublication{peer: p}}}
	media := clientActivityMedia{op: s.operation, peer: p, epoch: p.epoch, id: 1, ctx: ctx}
	paused := &pausedActivityAudio{activityAudioSession: audio, entered: make(chan struct{}), release: make(chan struct{})}
	lane := &clientActivityAudioLane{gate: make(chan struct{}, 1), session: paused}
	launch := func(turn uint64, input string) *generation {
		control := &clientActivityModelAudio{stopped: make(chan struct{}), settled: make(chan struct{})}
		job := clientActivityJob{activity: a, media: media, turn: turn, modelAudio: control, reply: object{"conversation_id": s.shared.ID()}}
		if !s.reserveClientActivitySpeech(&job, int(turn)) {
			t.Fatal("speech blocked")
		}
		job.audioGen.cancelActivitySpeech = func() { control.finish(0) }
		s.launch(func() { s.runClientActivityAudio(lane, job, "brief", input) })
		return job.audioGen
	}
	renew := func() {
		s.shared.restart()
		s.requestScopeChanged()
		s.operation.sharedID = s.shared.ID()
		if s.generation != nil || s.operation.activityPlaybackDeadline != nil {
			t.Error("retired speech still pending")
		}
	}
	read := func(kind string) object {
		t.Helper()
		_, raw, err := remote.Read(ctx)
		var m object
		if err != nil || json.Unmarshal(raw, &m) != nil || m["type"] != kind {
			t.Fatal(err, string(raw))
		}
		return m
	}
	send := func(m object) {
		t.Helper()
		if err := writeJSONMessage(ctx, remote, m); err != nil {
			t.Fatal(err)
		}
	}
	old := launch(1, "old")
	awaitTestValue(t, ctx, paused.entered)
	renew()
	close(paused.release)
	// A marker on the same socket proves there was no intervening create.
	select {
	case e := <-s.events:
		if !e.(clientActivityAudioEvent).terminal {
			t.Fatal("unexpected output")
		}
	case <-time.After(time.Second):
		t.Fatal("sent retired request", read("response.create"))
	}
	s.workers.Wait()
	if lane.failed || old.createDispatch.started() {
		t.Fatal("stale dispatch or lane failure")
	}
	lane.session = audio
	next := launch(2, "current")
	create := read("response.create")
	response := create["response"].(object)
	if !strings.HasSuffix(response["instructions"].(string), "current") || !next.createDispatch.started() {
		t.Fatal(create)
	}
	metadata := response["metadata"]
	renew()
	send(object{"type": "response.created", "response": object{"id": "original", "metadata": metadata}})
	if read("response.cancel")["response_id"] != "original" {
		t.Fatal("wrong cancellation")
	}
	send(object{"type": "response.done", "response": object{"id": "original", "metadata": metadata, "status": "cancelled", "output": []object{{"id": "original-item", "role": "assistant", "type": "message"}}}})
	if read("conversation.item.delete")["item_id"] != "original-item" {
		t.Fatal("wrong item")
	}
	send(object{"type": "conversation.item.deleted", "item_id": "original-item"})
	s.workers.Wait()
	for len(s.events) > 0 {
		s.receiveClientActivityAudio((<-s.events).(clientActivityAudioEvent))
	}
	if lane.failed || p.output != 0 || s.generation != nil {
		t.Fatal("stale outcome")
	}
}
