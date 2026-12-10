package voice

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
)

type streamRoleProbe struct {
	phrases chan string
	hold    <-chan struct{}
	first   bool
}

func (r *streamRoleProbe) Synthesize(ctx context.Context, phrase string, slow bool) ([]byte, error) {
	r.phrases <- phrase
	if r.hold != nil && !r.first {
		r.first = true
		<-r.hold
		return nil, errors.New("late synthetic failure")
	}
	return []byte{1, 2}, nil
}
func (*streamRoleProbe) Close() {}

func TestTrainingStreamPrefetchStaysPrivateBeforeFinal(t *testing.T) {
	testTrainingStreamPreview(t, false, false, false, false, false, false)
}
func TestTrainingStreamPublishesMatchedPhraseBeforeTerminal(t *testing.T) {
	testTrainingStreamPreview(t, true, false, false, false, false, false)
}
func TestTrainingStreamContradictionAbortsWithoutCredit(t *testing.T) {
	testTrainingStreamPreview(t, true, true, false, false, false, false)
}
func TestTrainingStreamMismatchNeverPublishesPreview(t *testing.T) {
	testTrainingStreamPreview(t, true, false, true, false, false, false)
}
func TestTrainingStreamInterruptionFencesPublishedPrefix(t *testing.T) {
	testTrainingStreamPreview(t, true, false, false, true, false, false)
}
func TestTrainingStreamDeadlineRejectsLatePrefixPlayback(t *testing.T) {
	testTrainingStreamPreview(t, true, false, false, false, true, false)
}
func TestTrainingRetiredPreviewErrorCannotPoisonSuccessor(t *testing.T) {
	testTrainingStreamPreview(t, true, false, false, false, false, true)
}
func testTrainingStreamPreview(t *testing.T, releaseFinal, contradict, mismatch, interrupted, late, heldError bool) {
	phrases := make(chan string, 2)
	drained := make(chan struct{}, 1)
	release := make(chan struct{})
	terminalSettled := make(chan struct{})
	recoveryStarted := make(chan struct{}, 1)
	clock := newInterruptionClock()
	recoveryRelease := make(chan struct{})
	previewRelease := make(chan struct{})
	defer close(previewRelease)
	defer close(recoveryRelease)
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
		_, raw, err := c.Read(ctx)
		if err != nil {
			return
		}
		var request object
		if json.Unmarshal(raw, &request) != nil {
			return
		}
		id := request["response"].(map[string]any)["metadata"].(map[string]any)["request"]
		if r.URL.RawQuery == "recovered" {
			args := `{"action":"clarify","speaker":"tower","slow":false,"context":"","dialogue":"Gunfighter One One, repeat the complete initial call when ready."}`
			for _, event := range []object{{"type": "response.created", "response": object{"id": "fresh-1", "metadata": object{"request": id}}}, {"type": "response.done", "response": object{"id": "fresh-1", "status": "completed", "metadata": object{"request": id}, "output": []object{{"type": "function_call", "id": "call-fresh", "name": "radio_scene", "arguments": args}}}}} {
				b, _ := json.Marshal(event)
				if c.Write(ctx, websocket.MessageText, b) != nil {
					return
				}
			}
			c.Read(ctx)
			return
		}
		for _, event := range []object{
			{"type": "response.created", "response": object{"id": "stream-1", "metadata": object{"request": id}}},
			{"type": "response.output_item.added", "response_id": "stream-1", "item": object{"id": "call-1", "type": "function_call", "name": "radio_scene"}},
			{"type": "response.function_call_arguments.delta", "response_id": "stream-1", "item_id": "call-1", "delta": `{"action":"clearance","speaker":"tower","slow":false,"context":"","dialogue":"Gunfighter One One,`},
		} {
			b, _ := json.Marshal(event)
			if c.Write(ctx, websocket.MessageText, b) != nil {
				return
			}
		}
		<-release
		dialogue := trainingLessonClearance
		if contradict {
			dialogue = "Gunfighter Two Two, cleared for takeoff."
		}
		text, _ := json.Marshal(dialogue)
		args := fmt.Sprintf(`{"action":"clearance","speaker":"tower","slow":false,"context":"","dialogue":%s}`, text)
		terminal := object{"type": "response.done", "response": object{"id": "stream-1", "status": "completed", "metadata": object{"request": id}, "output": []object{{"type": "function_call", "id": "call-1", "name": "radio_scene", "arguments": args}}}}
		b, _ := json.Marshal(terminal)
		c.Write(ctx, websocket.MessageText, b)
		c.Read(ctx)
		close(terminalSettled)
	}))
	defer func() { close(release); server.CloseClientConnections(); server.Close() }()
	f := newTrainingRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		if late {
			cfg.roleNow = clock.now
			cfg.roleTimer = func(time.Duration) (<-chan time.Time, func()) { return clock.tick, func() {} }
		}
		cfg.trainingWriter = func() trainingWriter {
			scene := newTrainingScene()
			// Seed the post-brief checkpoint through the real reducer before the
			// fixture attaches its own media identity.
			id := trainingTurnID{Operation: "briefing", Peer: "briefing", Epoch: 1, Turn: 1}
			if err := scene.beginTurn(id); err != nil {
				t.Error(err)
				return scene
			}
			r, err := scene.direct(id, trainingDirection{Action: trainingBrief, Speaker: trainingInstructor}, false)
			if err != nil {
				t.Error(err)
				return scene
			}
			bound, ok := scene.bindOutput(r, "briefing")
			if !ok || !scene.delivered(bound, trainingDelivery{ID: id, Output: "briefing", Complete: true, Validated: true, Samples: 48, ExpectedSamples: 48}) {
				t.Error("could not earn the fixture briefing")
			}
			scene.owner, scene.lastTurn = trainingTurnID{}, 0
			return scene
		}
		cfg.roleDrained = func(*deliveryState) { drained <- struct{}{} }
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
				recoveryStarted <- struct{}{}
				select {
				case <-recoveryRelease:
				case <-ctx.Done():
					return nil, ctx.Err()
				}
				c, _, e := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http")+"?recovered", nil)
				return c, e
			})
			return provider, nil
		}
		cfg.openRole = func(context.Context) (trainingRoleVoice, error) {
			var hold <-chan struct{}
			if heldError {
				hold = previewRelease
			}
			return &streamRoleProbe{phrases: phrases, hold: hold}, nil
		}
	})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	pcm := testPCM(2400, 13)
	requestTurn(p, op, 4, 1, false)
	for start := 0; start < len(pcm); start += maxFrame * 2 {
		sendInputFrame(p, op, 1, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
		f.wsCommand("input_audio_buffer.append")
	}
	f.provider(object{"type": "conversation.item.input_audio_transcription.delta", "item_id": "pilot-1", "content_index": 0, "delta": trainingLessonInitial})
	select {
	case phrase := <-phrases:
		if phrase != "Gunfighter One One," {
			t.Fatal(phrase)
		}
	case <-f.ctx.Done():
		t.Fatal("private phrase was not prepared")
	}
	heartbeat(p)
	f.noCreate()
	if !releaseFinal {
		return
	}
	endInput(p, op, 5, 1, len(pcm)/2)
	f.wsCommand("input_audio_buffer.commit")
	f.provider(f.committed("pilot-1"))
	p.reply(5)
	final := trainingLessonInitial
	if mismatch {
		final = "Navy Fallon Tower, Gunfighter One One, holding short of Runway Three One Left, not ready for departure."
	}
	f.provider(pilotFinal("pilot-1", final))
	expectPilotFinal(p, op, final)
	if heldError {
		stopAndStart(p, op, 6, 2, noStopReport())
		select {
		case <-recoveryStarted:
		case <-f.ctx.Done():
			t.Fatal("no recovery")
		}
		recoveryRelease <- struct{}{}
		p.reply(6)
		p.status(op, true, false)
		previewRelease <- struct{}{}
		for start := 0; start < len(pcm); start += maxFrame * 2 {
			sendInputFrame(p, op, 2, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
		}
		endInput(p, op, 7, 2, len(pcm)/2)
		f.commit(pcm)
		f.provider(f.committed("pilot-2"))
		p.reply(7)
		f.provider(pilotFinal("pilot-2", "repeat the complete call"))
		expectPilotFinal(p, op, "repeat the complete call")
		p.status(op, false, true)
		p.read("output_audio")
		p.read("transcript")
		p.read("output_done")
		return
	}
	if mismatch {
		select {
		case <-recoveryStarted:
		case <-f.ctx.Done():
			t.Fatal("mismatch did not start recovery")
		}
		heartbeat(p)
		recoveryRelease <- struct{}{}
		select {
		case phrase := <-phrases:
			if phrase != "Gunfighter One One, repeat the complete initial call when ready." {
				t.Fatal(phrase)
			}
		case <-f.ctx.Done():
			t.Fatal("missing fresh phrase")
		}
		p.status(op, false, true)
		frame := p.read("output_audio")
		transcript := p.read("transcript")
		if transcript["text"] != "Gunfighter One One, repeat the complete initial call when ready." {
			t.Fatal(transcript)
		}
		p.read("output_done")
		p.send(object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "played_samples": 1, "state": "complete"})
		p.status(op, false, false)
		return
	}
	p.status(op, false, true)
	first := p.read("output_audio")
	if first["start_sample"] != float64(0) {
		t.Fatal(first)
	}
	if late {
		clock.nanos.Add(int64(60 * time.Second))
		p.send(object{"type": "playback", "operation_id": op, "output_id": first["output_id"], "played_samples": 1, "state": "playing"})
		abort := p.read("output_abort")
		if abort["output_id"] != first["output_id"] {
			t.Fatal(abort)
		}
		status := p.read("status")
		if status["operation_id"] != nil || status["reason"] != "training_voice_unavailable" {
			t.Fatal(status)
		}
		select {
		case <-drained:
			t.Fatal("expired preview was credited")
		default:
		}
		return
	}
	if !mismatch && !interrupted {
		p.send(object{"type": "playback", "operation_id": op, "output_id": first["output_id"], "played_samples": 1, "state": "playing"})
		p.status(op, false, true)
		select {
		case <-drained:
			t.Fatal("early playing credited the scene")
		default:
		}
	}
	heartbeat(p)
	if interrupted {
		stopAndStart(p, op, 6, 2, estimatedStop(first["output_id"], 1))
		p.status(op, false, false)
		select {
		case <-recoveryStarted:
		case <-f.ctx.Done():
			t.Fatal("interrupted stream recovery missing")
		}
		heartbeat(p)
		recoveryRelease <- struct{}{}
		p.reply(6)
		p.status(op, true, false)
		release <- struct{}{}
		select {
		case <-terminalSettled:
		case <-f.ctx.Done():
			t.Fatal("retired Director terminal did not settle")
		}
		heartbeat(p) // The retired terminal sends no PCM or output completion.
		select {
		case phrase := <-phrases:
			t.Fatalf("retired terminal entered synthesis: %q", phrase)
		default:
		}
		p.send(object{"type": "playback", "operation_id": op, "output_id": first["output_id"], "played_samples": 1, "state": "complete"})
		heartbeat(p)
		select {
		case <-drained:
			t.Fatal("interrupted prefix credited")
		default:
		}
		return
	}
	release <- struct{}{}
	if contradict {
		abort := p.read("output_abort")
		assertTrainingFields(t, abort, []string{"type", "operation_id", "output_id", "reason"})
		if abort["operation_id"] != op || abort["reason"] == "" || abort["output_id"] != first["output_id"] {
			t.Fatal(abort)
		}
		p.status(nil, false, false)
		select {
		case <-drained:
			t.Fatal("contradiction credited playback")
		default:
		}
		return
	}
	select {
	case phrase := <-phrases:
		if phrase != strings.TrimSpace(strings.TrimPrefix(trainingLessonClearance, "Gunfighter One One,")) {
			t.Fatalf("suffix=%q", phrase)
		}
	case <-f.ctx.Done():
		t.Fatal("missing remaining phrase")
	}
	second := p.read("output_audio")
	if second["output_id"] != first["output_id"] || second["start_sample"] != float64(1) {
		t.Fatal(second)
	}
	transcript := p.read("transcript")
	if transcript["text"] != trainingLessonClearance || transcript["role"] != "tower" {
		t.Fatal(transcript)
	}
	done := p.read("output_done")
	if done["final_samples"] != float64(2) {
		t.Fatal(done)
	}
	p.send(object{"type": "playback", "operation_id": op, "output_id": first["output_id"], "played_samples": 2, "state": "complete"})
	p.status(op, false, false)
}

type towerStreamExchange interface {
	exchangeDirectorStream(context.Context, trainingInput, string, func(trainingDirection, string) bool) (trainingDirection, error)
}

func TestTrainingDirectorStreamHoldsTerminalAndCorrelatesItem(t *testing.T) {
	for _, tc := range []struct {
		name, tool        string
		mismatch, delayed bool
	}{
		{name: "matching", tool: "radio_scene"},
		{name: "wrong terminal item", tool: "radio_scene", mismatch: true},
		{name: "wrong announced tool", tool: "other_tool"},
		{name: "wrong tool announced after a delta", tool: "other_tool", delayed: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			release := make(chan struct{})
			headers := make(chan string, 1)
			server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				c, e := websocket.Accept(w, r, nil)
				if e != nil {
					return
				}
				defer c.CloseNow()
				ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
				defer cancel()
				if _, _, e = c.Read(ctx); e != nil {
					return
				}
				added := object{"type": "response.output_item.added", "response_id": "response-1", "item": object{"id": "call-1", "type": "function_call", "name": tc.tool}}
				events := []object{
					{"type": "response.created", "response": object{"id": "response-1", "metadata": object{"request": "request-1"}}},
					{"type": "response.function_call_arguments.delta", "response_id": "response-1", "item_id": "call-1", "delta": `{"action":"clarify","speaker":"tower","slow":false,"context":"","dialogue":"Gunfighter One One,`},
				}
				if tc.delayed {
					events = append(events, added)
				} else {
					events = []object{events[0], added, events[1]}
				}
				for _, v := range events {
					b, _ := json.Marshal(v)
					if c.Write(ctx, websocket.MessageText, b) != nil {
						return
					}
				}
				<-release
				item := "call-1"
				if tc.mismatch {
					item = "call-other"
				}
				terminal := object{"type": "response.done", "response": object{"id": "response-1", "status": "completed", "metadata": object{"request": "request-1"}, "output": []object{{"type": "function_call", "id": item, "name": "radio_scene", "arguments": `{"action":"clarify","speaker":"tower","slow":false,"context":"","dialogue":"Gunfighter One One, repeat the full call."}`}}}}
				b, _ := json.Marshal(terminal)
				c.Write(ctx, websocket.MessageText, b)
			}))
			defer server.Close()
			defer func() {
				select {
				case <-release:
				default:
					close(release)
				}
			}()
			ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
			defer cancel()
			c, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http"), nil)
			if err != nil {
				t.Fatal(err)
			}
			defer c.CloseNow()
			p := &trainingProvider{director: c}
			api, ok := any(p).(towerStreamExchange)
			if !ok {
				t.Fatal("streamed exchange missing")
			}
			done := make(chan error, 1)
			go func() {
				_, err := api.exchangeDirectorStream(ctx, trainingInput{Turn: 1, Item: "pilot-1", Text: "ready", Scene: trainingSceneContext{Stage: trainingInitial}}, "request-1", func(_ trainingDirection, phrase string) bool { headers <- phrase; return true })
				done <- err
			}()
			if tc.tool != "radio_scene" {
				select {
				case err := <-done:
					if !errors.Is(err, errTrainingDirector) {
						t.Fatalf("unexpected tool did not fail: %v", err)
					}
					select {
					case <-headers:
						t.Fatal("unrelated tool authorized a streamed phrase before failing")
					default:
					}
				case <-headers:
					t.Fatal("unrelated tool authorized a streamed phrase")
				case <-ctx.Done():
					t.Fatal("wrong tool did not settle before terminal")
				}
				return
			}
			select {
			case phrase := <-headers:
				if phrase != "Gunfighter One One," {
					t.Fatal(phrase)
				}
			case <-ctx.Done():
				t.Fatal("missing streamed phrase")
			}
			select {
			case <-done:
				t.Fatal("terminal completed before release")
			default:
			}
			close(release)
			select {
			case err := <-done:
				if (err != nil) != tc.mismatch {
					t.Fatalf("mismatch=%v err=%v", tc.mismatch, err)
				}
			case <-ctx.Done():
				t.Fatal("terminal missing")
			}
		})
	}
}

type towerStreamParser interface {
	streamedTowerPhrase(string) (trainingDirection, string, bool)
}

func TestTrainingStreamedTowerPhraseRequiresCompleteOrderedHeader(t *testing.T) {
	parser, ok := any(&trainingProvider{}).(towerStreamParser)
	if !ok {
		t.Fatal("streamed tower parser missing")
	}
	for _, tc := range []struct {
		name, input string
		valid       bool
		phrase      string
	}{
		{"complete phrase", `{"action":"clearance","speaker":"tower","slow":false,"context":"","dialogue":"Gunfighter One One, cleared`, true, "Gunfighter One One,"},
		{"escaped quote", `{"action":"clarify","speaker":"tower","slow":true,"context":"","dialogue":"Repeat \"ready\", please`, true, `Repeat "ready",`},
		{"header incomplete", `{"action":"clearance","speaker":"tower","slow":false`, false, ""},
		{"wrong order", `{"speaker":"tower","action":"clearance","slow":false,"context":"","dialogue":"Gunfighter One One,`, false, ""},
		{"wrong role", `{"action":"clearance","speaker":"instructor","slow":false,"context":"","dialogue":"Gunfighter One One,`, false, ""},
		{"unsafe context", `{"action":"clearance","speaker":"tower","slow":false,"context":"private","dialogue":"Gunfighter One One,`, false, ""},
		{"unfinished escape", `{"action":"clearance","speaker":"tower","slow":false,"context":"","dialogue":"Gunfighter One One\u`, false, ""},
		{"numeric comma", `{"action":"clearance","speaker":"tower","slow":false,"context":"","dialogue":"Frequency three 360,2`, false, ""},
		{"over limit", `{"action":"clarify","speaker":"tower","slow":false,"context":"","dialogue":"` + strings.Repeat("a", 16001), false, ""},
	} {
		t.Run(tc.name, func(t *testing.T) {
			d, phrase, valid := parser.streamedTowerPhrase(tc.input)
			if valid != tc.valid || phrase != tc.phrase {
				t.Fatalf("direction=%+v phrase=%q valid=%v", d, phrase, valid)
			}
		})
	}
}
