package voice

import (
	"bytes"
	"context"
	"encoding/json"
	"net"
	"strings"
	"sync"
	"testing"

	"github.com/coder/websocket"
)

func assistantTerminalText(id string, value any) object {
	terminal := responseTerminal(id)
	response := terminal["response"].(object)
	item := response["output"].([]object)[0]
	part := item["content"].([]object)[0]
	part["transcript"] = value
	return terminal
}

func expectRioFinal(p peer, op any, text string) {
	p.t.Helper()
	m := p.read("transcript")
	if len(m) != 5 || m["operation_id"] != op || m["speaker"] != "rio" ||
		m["text"] != text || m["final"] != true {
		p.t.Fatalf("unexpected final Rio transcript: %+v", m)
	}
}

func TestRealtimeAssistantFinalBothOrders(t *testing.T) {
	for _, terminalFirst := range []bool{true, false} {
		name := "part-first"
		if terminalFirst {
			name = "terminal-first"
		}
		t.Run(name, func(t *testing.T) {
			f := newRealtimeFixture(t, nil)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			startAnswer(f, p, op)
			output := sendAnswer(f, p, op, 48, false)
			text := "  Radio check. \U0001F680  "
			terminal := assistantTerminalText("r1", text)
			partDone := responsePartDone("r1")
			first, second := partDone, terminal
			if terminalFirst {
				first, second = terminal, partDone
			}
			f.provider(first)
			if terminalFirst {
				f.provider(assistantTerminalText("r1", "duplicate before the join"))
			}
			f.wsBarrier()
			heartbeat(p)
			f.provider(second)
			expectRioFinal(p, op, text)
			if m := p.read("output_done"); m["output_id"] != output || m["final_samples"] != float64(48) {
				t.Fatal(m)
			}
			f.provider(assistantTerminalText("r1", "duplicate after the join"))
			f.wsBarrier()
			heartbeat(p)
			drainAssistantOutput(p, op, output, 48)
			stopAndStart(p, op, 6, 2, noStopReport())
			assertSuccessor(f, p, op, 6, 2)
		})
	}
}

func drainAssistantOutput(p peer, op, output any, samples int) {
	p.t.Helper()
	p.send(object{"type": "playback", "operation_id": op, "output_id": output,
		"played_samples": samples, "state": "complete"})
	p.status(op, false, false)
}

func waitForAssistantCommand(t *testing.T, ctx context.Context, commands <-chan command, kind string) {
	t.Helper()
	for {
		if seen := awaitTestValue(t, ctx, commands); seen.kind == kind {
			return
		}
	}
}

func TestRealtimeAssistantFinalDrainWaitsForOutputDone(t *testing.T) {
	entered, release := make(chan struct{}), make(chan struct{})
	free := sync.OnceFunc(func() { close(release) })
	completions := make(chan *deliveryState, 1)
	commands := make(chan command, 10)
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &firstWriteListener{
			Listener: ln, entered: entered, release: release,
			match: func(frame []byte) bool { return bytes.Contains(frame, []byte(`"type":"output_done"`)) },
		}
	}, nil, func(c *serviceConfig) {
		c.observeOutputCompletion = func(state *deliveryState) { completions <- state }
		c.afterVoiceCommand = func(cmd command) { commands <- cmd }
	})
	t.Cleanup(free)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	startAnswer(f, p, op)
	output := sendAnswer(f, p, op, 48, false)
	f.provider(responsePartDone("r1"))
	f.provider(assistantTerminalText("r1", "Final words."))
	expectRioFinal(p, op, "Final words.")
	delivery := awaitTestValue(t, f.ctx, completions)
	waitSignal(t, f.ctx, entered)
	p.send(object{"type": "playback", "operation_id": op, "output_id": output,
		"played_samples": 48, "state": "complete"})
	waitForAssistantCommand(t, f.ctx, commands, "playback")
	if delivery.complete.Load() || !delivery.drainPending {
		t.Fatal("drain completed before the actual final frame")
	}
	free()
	p.read("output_done")
	p.status(op, false, false)
	stopAndStart(p, op, 6, 2, noStopReport())
	assertSuccessor(f, p, op, 6, 2)
}

func sendRawAssistantText(f *realtimeFixture, id string, field []byte) {
	f.t.Helper()
	terminal, err := json.Marshal(assistantTerminalText(id, "RAW_TRANSCRIPT"))
	if err != nil {
		f.t.Fatal(err)
	}
	raw := bytes.Replace(terminal, []byte(`"RAW_TRANSCRIPT"`), field, 1)
	if err := f.wire.Write(f.ctx, websocket.MessageText, raw); err != nil {
		f.t.Fatal(err)
	}
}

func TestRealtimeAssistantFinalBoundedSourceUnicode(t *testing.T) {
	atLimit := strings.Repeat("界", maxTranscriptRunes)
	for _, tc := range []struct {
		name, input, want string
		raw               []byte
	}{
		{name: "empty"},
		{name: "limit", input: atLimit, want: atLimit},
		{name: "oversized", input: atLimit + "界"},
		{name: "invalid-utf8", raw: []byte{'"', 0xff, '"'}},
		{name: "unpaired-high", raw: []byte(`"text \ud800 remains invalid"`)},
		{name: "unpaired-low", raw: []byte(`"text \udc00 remains invalid"`)},
		{name: "legitimate-replacement-and-surrogate-pair", raw: []byte(`"\ufffd � \ud83d\ude80 \\uD800"`), want: "� � 🚀 \\uD800"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newRealtimeFixture(t, nil)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			startAnswer(f, p, op)
			output := sendAnswer(f, p, op, 48, false)
			for _, event := range []string{"response.output_audio_transcript.delta", "response.output_audio_transcript.done"} {
				f.provider(object{"type": event, "response_id": "r1", "item_id": "assistant-r1",
					"content_index": 0, "delta": "outside final scope", "transcript": "outside final scope"})
			}
			f.wsBarrier()
			heartbeat(p)
			if tc.raw != nil {
				sendRawAssistantText(f, "r1", tc.raw)
			} else {
				f.provider(assistantTerminalText("r1", tc.input))
			}
			f.provider(responsePartDone("r1"))
			if tc.want != "" {
				expectRioFinal(p, op, tc.want)
			}
			if m := p.read("output_done"); m["output_id"] != output || m["final_samples"] != float64(48) {
				t.Fatal(m)
			}
			drainAssistantOutput(p, op, output, 48)
			stopAndStart(p, op, 6, 2, noStopReport())
			assertSuccessor(f, p, op, 6, 2)
		})
	}
}

func TestRealtimeAssistantFinalPreservesTerminalFailure(t *testing.T) {
	for _, mode := range []string{"missing", "null", "nonstring", "no-pcm", "wrong-item", "wrong-index"} {
		t.Run(mode, func(t *testing.T) {
			f := newRealtimeFixture(t, nil)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			startAnswer(f, p, op)
			var output any
			if mode != "no-pcm" {
				output = sendAnswer(f, p, op, 48, false)
			}
			end := assistantTerminalText("r1", "Never published.")
			item := end["response"].(object)["output"].([]object)[0]
			part := item["content"].([]object)[0]
			switch mode {
			case "missing":
				delete(part, "transcript")
			case "null":
				part["transcript"] = nil
			case "nonstring":
				part["transcript"] = 7
			case "wrong-item":
				item["id"] = "assistant-unrelated"
			case "wrong-index":
				item["content"] = []object{{"type": "output_text", "text": "Separate part."}, part}
			}
			f.provider(end)
			// The fixture's generation timer is held. A terminal on the
			// current response must cause existing loss without waiting for it.
			if output != nil {
				if m := p.read("output_abort"); m["output_id"] != output || m["reason"] != "provider_lost" {
					t.Fatal(m)
				}
			}
			p.status(nil, false, false)
			heartbeat(p)
		})
	}
}

func freshAssistantOperation(f *realtimeFixture, p peer, oldOp any, request int) any {
	f.t.Helper()
	oldCommands := f.commands
	p.send(object{"type": "start", "request_id": request})
	next := p.reply(request)["operation_id"]
	if next == oldOp {
		f.t.Fatal("fresh Start reused the retired operation")
	}
	p.status(next, false, false)
	f.commands = make(chan object, 32)
	f.watch(f.peers)
	select {
	case m, open := <-oldCommands:
		if open {
			f.t.Fatalf("unexpected retired provider command: %v", m)
		}
	case <-f.ctx.Done():
		f.t.Fatal("retired provider did not observe socket closure")
	}
	return next
}

func finishNextAssistantTurn(f *realtimeFixture, p peer, op any, endRequest, utterance int, response, text string) {
	f.t.Helper()
	pcm := testPCM(24, 29)
	sendInputFrame(p, op, utterance, 0, pcm)
	endInput(p, op, endRequest, utterance, len(pcm)/2)
	f.provider(responseCreated(response, f.create(pcm)))
	p.reply(endRequest)
	f.provider(responsePCM(response, pcm))
	p.status(op, false, true)
	output := p.read("output_audio")["output_id"]
	f.provider(responsePartDone(response))
	f.provider(assistantTerminalText(response, text))
	expectRioFinal(p, op, text)
	if m := p.read("output_done"); m["output_id"] != output || m["final_samples"] != float64(len(pcm)/2) {
		f.t.Fatal(m)
	}
	drainAssistantOutput(p, op, output, len(pcm)/2)
	f.wsBarrier()
	heartbeat(p)
	f.noCreate()
}

func TestRealtimeAssistantFinalFencesQueuedCompletion(t *testing.T) {
	for _, kind := range []string{"playback", "end"} {
		t.Run(kind, func(t *testing.T) {
			entered, release := make(chan struct{}), make(chan struct{})
			free := sync.OnceFunc(func() { close(release) })
			retired := make(chan struct{}, 1)
			completions := make(chan *deliveryState, 2)
			f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
				return &interruptionTCPListener{Listener: ln, entered: entered, release: release}
			}, nil, func(c *serviceConfig) {
				c.afterVoiceCommand = func(cmd command) {
					if cmd.kind == kind && (kind != "playback" || cmd.data["state"] == "aborted") {
						retired <- struct{}{}
					}
				}
				c.observeOutputCompletion = func(state *deliveryState) { completions <- state }
			})
			t.Cleanup(free)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			startAnswer(f, p, op)
			output := sendAnswer(f, p, op, 48, false)
			f.provider(responsePCM("r1", testPCM(48, 13)))
			waitSignal(t, f.ctx, entered)
			f.provider(responsePartDone("r1"))
			f.provider(assistantTerminalText("r1", "Queued old words."))
			old := awaitTestValue(t, f.ctx, completions)
			report := estimatedStop(output, 24)
			if kind == "playback" {
				stopPlayback(p, op, report)
			} else {
				p.send(object{"type": "end", "request_id": 6, "operation_id": op})
			}
			waitSignal(t, f.ctx, retired)
			free()
			if m := p.read("output_audio"); m["output_id"] != output || m["start_sample"] != float64(48) {
				t.Fatal(m)
			}
			if kind == "playback" {
				p.status(op, false, false)
				edit := assertEdit(f, "conversation.item.truncate", "assistant-r1", 1)
				f.provider(editACK(edit, "only-history"))
				stopAndStart(p, op, 6, 2, report)
				p.reply(6)
				p.status(op, true, false)
				finishNextAssistantTurn(f, p, op, 7, 2, "r2", "Current words.")
			} else {
				p.reply(6)
				p.status(nil, false, false)
				next := freshAssistantOperation(f, p, op, 7)
				requestTurn(p, next, 8, 1, false)
				finishNextAssistantTurn(f, p, next, 9, 1, "r2", "Fresh words.")
			}
			if old.complete.Load() {
				t.Fatal("retired queued final was marked complete")
			}
		})
	}
}

func TestRealtimeAssistantFinalFencesBetweenTranscriptAndDone(t *testing.T) {
	entered, release := make(chan struct{}), make(chan struct{})
	free := sync.OnceFunc(func() { close(release) })
	completions := make(chan *deliveryState, 1)
	commands := make(chan command, 12)
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &firstWriteListener{
			Listener: ln, entered: entered, release: release,
			match: func(frame []byte) bool { return bytes.Contains(frame, []byte(`"type":"transcript"`)) },
		}
	}, nil, func(c *serviceConfig) {
		c.observeOutputCompletion = func(state *deliveryState) { completions <- state }
		c.afterVoiceCommand = func(cmd command) { commands <- cmd }
	})
	t.Cleanup(free)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	startAnswer(f, p, op)
	output := sendAnswer(f, p, op, 48, false)
	f.provider(responsePartDone("r1"))
	f.provider(assistantTerminalText("r1", "Already writing."))
	old := awaitTestValue(t, f.ctx, completions)
	waitSignal(t, f.ctx, entered)
	p.send(object{"type": "playback", "operation_id": op, "output_id": output,
		"played_samples": 48, "state": "complete"})
	waitForAssistantCommand(t, f.ctx, commands, "playback")
	if !old.drainPending || old.complete.Load() {
		t.Fatal("old drain was not pending while the transcript write was held")
	}
	p.send(object{"type": "end", "request_id": 6, "operation_id": op})
	waitForAssistantCommand(t, f.ctx, commands, "end")
	free()
	expectRioFinal(p, op, "Already writing.")
	p.reply(6)
	p.status(nil, false, false)
	heartbeat(p)
	if old.complete.Load() {
		t.Fatal("writer completed a retired output_done")
	}
}

func TestRealtimeAssistantFinalIgnoresUnrelatedResponse(t *testing.T) {
	f := newRealtimeFixture(t, nil)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	startAnswer(f, p, op)
	output := sendAnswer(f, p, op, 48, false)
	f.provider(responsePartDone("r1"))
	f.provider(assistantTerminalText("different-response", "Unrelated."))
	f.wsBarrier()
	heartbeat(p)
	f.provider(assistantTerminalText("r1", "Only this belongs to Rio."))
	expectRioFinal(p, op, "Only this belongs to Rio.")
	p.read("output_done")
	drainAssistantOutput(p, op, output, 48)
}

func TestRealtimeAssistantFinalIgnoresDelayedRetiredTerminal(t *testing.T) {
	for _, kind := range []string{"detach", "end"} {
		t.Run(kind, func(t *testing.T) {
			received, release := make(chan struct{}), make(chan struct{})
			free := sync.OnceFunc(func() { close(release) })
			f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) {
				c.beforeProviderFact = func(_ context.Context, fact providerFact) {
					if fact.kind == factTerminal && fact.response == "r1" {
						close(received)
						<-release
					}
				}
			})
			t.Cleanup(free)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			startAnswer(f, p, op)
			sendAnswer(f, p, op, 48, false)
			f.provider(responsePartDone("r1"))
			f.provider(assistantTerminalText("r1", "Late retired words."))
			waitSignal(t, f.ctx, received)
			if kind == "detach" {
				if err := p.c.(*socketPeer).Conn.(*net.TCPConn).CloseWrite(); err != nil {
					t.Fatal(err)
				}
				b := f.replacementPeer()
				readyPeer(b, op)
				if m := f.wsCommand("response.cancel"); m["response_id"] != "r1" {
					t.Fatal(m)
				}
				free()
				f.wsBarrier()
				request := 7
				f.awaitAdmission(b, op, request)
				finishNextAssistantTurn(f, b, op, request+1, 2, "r2", "Replacement words.")
				return
			}
			p.send(object{"type": "end", "request_id": 6, "operation_id": op})
			p.reply(6)
			p.status(nil, false, false)
			next := freshAssistantOperation(f, p, op, 7)
			free()
			requestTurn(p, next, 8, 1, false)
			finishNextAssistantTurn(f, p, next, 9, 1, "r2", "Only the new operation speaks.")
		})
	}
}
