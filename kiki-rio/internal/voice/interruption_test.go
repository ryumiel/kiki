package voice

import (
	"bytes"
	"context"
	"io"
	"net"
	"strconv"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

func stopPlayback(p peer, op any, report object) {
	p.send(object{"type": "playback", "operation_id": op, "state": "aborted", "interruption": report})
}

func stopAndStart(p peer, op any, request, utterance int, report object) {
	stopAndStartWithContext(p, op, request, utterance, report, nil)
}

func stopAndStartWithContext(p peer, op any, request, utterance int, report, routing object) {
	message := object{"type": "utterance_start", "operation_id": op, "request_id": request,
		"utterance_id": utterance, "interruption": report}
	if routing != nil {
		message["context"] = routing
	}
	p.send(message)
}

func estimatedStop(output any, played int) object {
	return object{"kind": "position_estimated", "output_id": output, "played_samples": played}
}

func noStopReport() object { return object{"kind": "none"} }

func startAnswer(f *realtimeFixture, p peer, op any) {
	startAnswerWithoutItem(f, p, op)
	f.provider(assistantItem("r1", "assistant-r1"))
}

func startAnswerWithoutItem(f *realtimeFixture, p peer, op any) {
	pcm := testPCM(17, 41)
	sendTurn(p, op, 4, 1, pcm)
	f.provider(responseCreated("r1", f.create(pcm)))
	p.reply(5)
}

func assistantItem(response, item string) object {
	return object{"type": "response.output_item.added", "response_id": response,
		"item": object{"id": item, "type": "message", "role": "assistant"}}
}

func sendAnswer(f *realtimeFixture, p peer, op any, samples int, terminal bool) any {
	f.provider(responsePCM("r1", testPCM(samples, 7)))
	p.status(op, false, true)
	audio := p.read("output_audio")
	if terminal {
		f.provider(responsePartDone("r1"))
		f.provider(responseTerminal("r1"))
		p.read("output_done")
	}
	return audio["output_id"]
}

func assertEdit(f *realtimeFixture, name, item string, ms int) object {
	f.t.Helper()
	m := f.wsCommand(name)
	if m["item_id"] != item {
		f.t.Fatal(m)
	}
	if name == "conversation.item.truncate" && (m["audio_end_ms"] != float64(ms) || m["content_index"] != float64(0)) {
		f.t.Fatal(m)
	}
	return m
}

func editACK(m object, id string) object {
	ack := object{"type": "conversation.item.deleted", "event_id": id, "item_id": m["item_id"]}
	if m["type"] == "conversation.item.truncate" {
		ack["type"] = "conversation.item.truncated"
		ack["content_index"], ack["audio_end_ms"] = m["content_index"], m["audio_end_ms"]
	}
	return ack
}

func awaitTestValue[T any](t *testing.T, ctx context.Context, values <-chan T) T {
	t.Helper()
	select {
	case v, ok := <-values:
		if ok {
			return v
		}
		t.Fatal("observation stream closed")
	case <-ctx.Done():
		t.Fatal("expected observation did not arrive")
	}
	var zero T
	return zero
}

func awaitCorrection(f *realtimeFixture, observations <-chan correctionObservation, matches func(correctionObservation) bool) {
	f.t.Helper()
	for {
		if v := awaitTestValue(f.t, f.ctx, observations); matches(v) {
			return
		}
	}
}

func assertSuccessor(f *realtimeFixture, p peer, op any, request, utterance int) {
	f.t.Helper()
	p.reply(request)
	p.status(op, true, false)
	pcm := testPCM(19, 23)
	sendInputFrame(p, op, utterance, 0, pcm)
	endInput(p, op, request+1, utterance, len(pcm)/2)
	if f.create(pcm) == "1" {
		f.t.Fatal("original response token reused")
	}
	p.reply(request + 1)
	f.wsBarrier()
	heartbeat(p)
	f.noCreate()
}

func TestRealtimeInterruptionDropsOlderPlaybackProgress(t *testing.T) {
	for _, states := range [][2]string{{"playing", "complete"}, {"complete", "playing"}} {
		t.Run(states[0], func(t *testing.T) {
			f := newRealtimeFixture(t, nil)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			startAnswer(f, p, op)
			outputA := sendAnswer(f, p, op, 48, true)
			stopAndStart(p, op, 6, 2, estimatedStop(outputA, 48))
			p.status(op, false, false)
			editA := assertEdit(f, "conversation.item.truncate", "assistant-r1", 2)
			f.provider(editACK(editA, "ack-a"))
			p.reply(6)
			p.status(op, true, false)

			pcm := testPCM(31, 23)
			sendInputFrame(p, op, 2, 0, pcm)
			endInput(p, op, 7, 2, len(pcm)/2)
			f.provider(responseCreated("r2", f.create(pcm)))
			p.reply(7)
			f.provider(assistantItem("r2", "assistant-r2"))
			f.provider(responsePCM("r2", testPCM(48, 9)))
			p.status(op, false, true)
			outputB := p.read("output_audio")["output_id"]
			f.provider(responsePartDone("r2"))
			f.provider(responseTerminal("r2"))
			p.read("output_done")

			stopAndStart(p, op, 8, 3, estimatedStop(outputB, 48))
			p.status(op, false, false)
			editB := assertEdit(f, "conversation.item.truncate", "assistant-r2", 2)
			playback := func(output any, state string, played int) {
				p.send(object{"type": "playback", "operation_id": op, "output_id": output,
					"state": state, "played_samples": played})
			}
			for _, state := range states {
				playback(outputA, state, 48)
				heartbeat(p)
			}
			f.noCreate()

			f.provider(editACK(editB, "ack-b"))
			p.reply(8)
			if status := p.read("status"); status["operation_id"] != op || status["next_utterance_id"] != float64(4) ||
				status["input_active"] != true || status["output_active"] != false {
				t.Fatal("stale progress affected successor admission or its cursor")
			}
			sendInputFrame(p, op, 3, 0, pcm)
			endInput(p, op, 9, 3, len(pcm)/2)
			f.provider(responseCreated("r3", f.create(pcm)))
			p.reply(9)
			f.provider(responsePCM("r3", testPCM(48, 14)))
			p.status(op, false, true)
			outputC := p.read("output_audio")["output_id"]
			playback(outputA, "complete", 48)
			heartbeat(p)
			f.provider(responsePartDone("r3"))
			f.provider(responseTerminal("r3"))
			p.read("output_done")
			playback(outputC, "playing", 24)
			p.status(op, false, true)
			playback(outputC, "complete", 48)
			p.status(op, false, false)
			f.wsBarrier()
			heartbeat(p)
			f.noCreate()
		})
	}
}

func TestRealtimeInterruptionUnpublishedPlaybackStillInvalid(t *testing.T) {
	entered, release := make(chan struct{}), make(chan struct{})
	resume := sync.OnceFunc(func() { close(release) })
	observations := make(chan correctionObservation, 12)
	ended := make(chan string, 1)
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &firstWriteListener{
			Listener: ln, entered: entered, release: release,
			match: func(frame []byte) bool {
				return bytes.Contains(frame, []byte(`"type":"status"`)) &&
					bytes.Contains(frame, []byte(`"output_active":true`))
			},
		}
	}, nil, func(c *serviceConfig) {
		c.observeCorrection = func(v correctionObservation) { observations <- v }
		c.writerSettled = func(conn net.Conn) { ended <- conn.RemoteAddr().String() }
	})
	t.Cleanup(resume)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	startAnswer(f, p, op)
	f.provider(responsePCM("r1", testPCM(48, 7)))
	waitSignal(t, f.ctx, entered)
	f.provider(responsePartDone("r1"))
	f.provider(responseTerminal("r1"))
	f.wsBarrier()

	// The owner allocated ID 1, but its first PCM is still behind the held
	// status write. A guessed stop can retire that delivery without sending it.
	stopPlayback(p, op, object{"kind": "position_unavailable", "output_id": 1})
	awaitCorrection(f, observations, func(v correctionObservation) bool { return v.output == 1 && !v.fenced })
	resume()
	p.status(op, false, true)
	awaitCorrection(f, observations, func(v correctionObservation) bool { return v.output == 1 && v.fenced })
	p.status(op, false, false)

	p.send(object{"type": "playback", "operation_id": op, "output_id": 1,
		"state": "playing", "played_samples": 0})
	observeWriter(t, f, ended, p)
}

func TestInterruptionRetiredPlaybackRetention(t *testing.T) {
	var state interruptionState
	for id := 1; id <= maxRetiredPlayback+1; id++ {
		state.rememberRetiredPlayback(id)
		state.rememberRetiredPlayback(id)
	}
	if ids := state.retiredPlayback; len(ids) != maxRetiredPlayback || ids[0] != 2 ||
		ids[len(ids)-1] != maxRetiredPlayback+1 {
		t.Fatal("retired playback did not retain the latest exact IDs")
	}
}

func TestRealtimeInterruptionConfirmsLateWriteAcrossReadiness(t *testing.T) {
	entered, release := make(chan struct{}), make(chan struct{})
	resume := sync.OnceFunc(func() { close(release) })
	observations := make(chan correctionObservation, 12)
	readinessRevoked := make(chan struct{}, 1)
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &firstWriteListener{
			Listener: ln, entered: entered, release: release, afterWrite: true,
			match: func(frame []byte) bool {
				return bytes.Contains(frame, []byte(`"type":"output_audio"`)) &&
					bytes.Contains(frame, []byte(`"output_id":1,`))
			},
		}
	}, nil, func(c *serviceConfig) {
		c.observeCorrection = func(v correctionObservation) { observations <- v }
		c.afterVoiceCommand = func(cmd command) {
			if cmd.kind == "media_ready" && cmd.data["ready"] == false {
				readinessRevoked <- struct{}{}
			}
		}
	})
	t.Cleanup(resume)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	startAnswer(f, p, op)
	f.provider(responsePCM("r1", testPCM(48, 7)))
	p.status(op, false, true)
	audio := p.read("output_audio")
	waitSignal(t, f.ctx, entered)
	f.provider(responsePartDone("r1"))
	f.provider(responseTerminal("r1"))
	f.wsBarrier()

	stopPlayback(p, op, estimatedStop(audio["output_id"], 24))
	awaitCorrection(f, observations, func(v correctionObservation) bool { return !v.fenced })
	p.send(object{"type": "media_ready", "request_id": 6, "ready": false})
	waitSignal(t, f.ctx, readinessRevoked)
	resume()
	// This reply is behind both writer fences. No retired output_done may
	// reach the client after readiness was cleared.
	p.reply(6)
	p.status(op, false, false)
	p.send(object{"type": "media_ready", "request_id": 7, "ready": true})
	p.reply(7)
	p.status(op, false, false)
	for _, state := range []string{"playing", "complete"} {
		p.send(object{"type": "playback", "operation_id": op, "output_id": audio["output_id"],
			"played_samples": 48, "state": state})
		heartbeat(p)
	}
	f.noCreate()
	pcm := testPCM(31, 23)
	sendTurn(p, op, 8, 2, pcm)
	token := f.create(pcm)
	p.reply(9)
	finishEmptyResponse(f, p, op, "successor-after-ready", token)
	f.wsBarrier()
	heartbeat(p)
	f.noCreate()
}

func TestRealtimeInterruptionExactEdits(t *testing.T) {
	for _, tc := range []struct {
		name          string
		playbackFirst bool
		samples       int
		unknown       bool
	}{
		{name: "zero", playbackFirst: true},
		{name: "floor", samples: 49},
		{name: "delete", unknown: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newRealtimeFixture(t, nil)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			// Put an earlier actual provider item in the same conversation.
			startAnswer(f, p, op)
			oldOutput := sendAnswer(f, p, op, 24, true)
			p.send(object{"type": "playback", "operation_id": op, "output_id": oldOutput,
				"played_samples": 24, "state": "complete"})
			p.status(op, false, false)
			pcm := testPCM(16, 17)
			sendTurn(p, op, 6, 2, pcm)
			f.provider(responseCreated("r2", f.create(pcm)))
			p.reply(7)
			f.provider(responsePCM("r2", testPCM(72, 30)))
			p.status(op, false, true)
			output := p.read("output_audio")["output_id"]
			f.provider(responsePartDone("r2"))
			f.provider(responseTerminal("r2"))
			p.read("output_done")
			report := estimatedStop(output, tc.samples)
			edit := "conversation.item.truncate"
			if tc.unknown {
				report = object{"kind": "position_unavailable", "output_id": output}
				edit = "conversation.item.delete"
			}
			if tc.playbackFirst {
				stopPlayback(p, op, report)
			} else {
				assertGeneralFallbackBusy(p, op, 80, 3, report)
				direct := turnPTTContext("TX4", "SystemAgent")
				stopAndStartWithContext(p, op, 81, 3, estimatedStop(oldOutput, 0), direct)
				if reply := p.read("reply"); reply["request_id"] != float64(81) ||
					reply["result"] != "stale" || reply["reason"] != "output_stale" {
					t.Fatalf("direct TX4 must target the current output: %v", reply)
				}
				stopAndStartWithContext(p, op, 8, 3, report, direct)
			}
			p.status(op, false, false)
			m := assertEdit(f, edit, "assistant-r2", tc.samples/24)
			heartbeat(p)
			f.provider(editACK(m, "history-1"))
			f.wsBarrier()
			if tc.playbackFirst {
				stopAndStart(p, op, 8, 3, report)
			} else {
				stopPlayback(p, op, report)
			}
			assertSuccessor(f, p, op, 8, 3)
			// The duplicate old report cannot produce a second provider edit.
			stopPlayback(p, op, report)
			heartbeat(p)
			f.noCreate()
		})
	}
}

type interruptionTCPWrite struct {
	net.Conn
	entered, release chan struct{}
	fail             bool
}

func (w *interruptionTCPWrite) Write(b []byte) (int, error) {
	// An unmasked, unfragmented 48-sample binary message has a two-byte
	// WebSocket header. Hold the second write at the same point on both wires.
	secondBinary := len(b) == 2+25+96 && b[0] == 0x82 && b[2] == 2 && b[2+21] == 48
	if secondBinary || bytes.Contains(b, []byte(`"type":"output_audio"`)) && bytes.Contains(b, []byte(`"start_sample":48`)) {
		close(w.entered)
		<-w.release
		if w.fail {
			return 0, io.ErrUnexpectedEOF
		}
	}
	return w.Conn.Write(b)
}

type interruptionTCPListener struct {
	net.Listener
	entered, release chan struct{}
	fail             bool
	wrapped          bool
}

func (ln *interruptionTCPListener) Accept() (net.Conn, error) {
	conn, err := ln.Listener.Accept()
	if err != nil || ln.wrapped {
		return conn, err
	}
	ln.wrapped = true
	return &interruptionTCPWrite{Conn: conn, entered: ln.entered, release: ln.release, fail: ln.fail}, nil
}

func cancelledAnswer() object {
	terminal := responseTerminal("r1")
	response := terminal["response"].(object)
	response["status"] = "cancelled"
	response["output"].([]object)[0]["status"] = "incomplete"
	return terminal
}

func TestRealtimeInterruptionPhysicalOutputFence(t *testing.T) {
	testPhysicalOutputFence(t, false)
}

func TestVoiceSocketSlowReaderInterruption(t *testing.T) {
	testPhysicalOutputFence(t, true)
}

func testPhysicalOutputFence(t *testing.T, socket bool) {
	for _, mode := range []string{"cancelled", "normal-wins", "terminal-queued-final", "failed-frame", "queued-only"} {
		t.Run(mode, func(t *testing.T) {
			entered, release := make(chan struct{}), make(chan struct{})
			invalidHandled, duplicateHandled := make(chan struct{}), make(chan struct{})
			free := sync.OnceFunc(func() { close(release) })
			observations := make(chan correctionObservation, 12)
			f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
				return &interruptionTCPListener{Listener: ln, entered: entered, release: release, fail: mode == "failed-frame"}
			}, nil, func(c *serviceConfig) {
				if socket {
					useVoiceSocket(c)
				}
				c.observeCorrection = func(v correctionObservation) { observations <- v }
				c.afterVoiceCommand = func(cmd command) {
					if mode == "queued-only" && cmd.kind == "utterance_start" && cmd.num("request_id") == 6 {
						close(invalidHandled)
					}
					if (mode == "cancelled" || mode == "normal-wins") && cmd.kind == "playback" && cmd.data["state"] == "aborted" {
						close(duplicateHandled)
					}
				}
			})
			t.Cleanup(free)
			connect := realPeer
			if socket {
				connect = v4Peer
			}
			p := connect(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			startAnswer(f, p, op)
			output := sendAnswer(f, p, op, 48, false)
			f.provider(responsePCM("r1", testPCM(48, 13)))
			select {
			case <-entered:
			case <-f.ctx.Done():
				t.Fatal("no held output frame")
			}
			f.provider(responsePCM("r1", testPCM(48, 19)))
			if mode == "terminal-queued-final" || mode == "queued-only" {
				f.provider(responsePartDone("r1"))
				f.provider(responseTerminal("r1"))
			}
			f.wsBarrier()
			report := estimatedStop(output, 72)
			if mode == "queued-only" {
				report = estimatedStop(output, 120)
			}
			stopAndStart(p, op, 6, 2, report)
			if mode == "cancelled" || mode == "normal-wins" {
				stopPlayback(p, op, report)
				waitSignal(t, f.ctx, duplicateHandled)
			}
			if mode == "queued-only" {
				waitSignal(t, f.ctx, invalidHandled)
				select {
				case v := <-observations:
					t.Fatalf("a queued-only estimate began a correction: %+v", v)
				default:
				}
				free()
				for _, start := range []float64{48, 96} {
					if frame := p.read("output_audio"); frame["start_sample"] != start || frame["output_id"] != output {
						t.Fatal(frame)
					}
				}
				if done := p.read("output_done"); done["output_id"] != output || done["final_samples"] != float64(144) {
					t.Fatal(done)
				}
				expectInputReply(p, 6, "invalid")
				p.send(object{"type": "playback", "operation_id": op, "output_id": output,
					"played_samples": 144, "state": "complete"})
				p.status(op, false, false)
				f.wsBarrier()
				f.noCreate()
				return
			}
			awaitCorrection(f, observations, func(v correctionObservation) bool { return !v.fenced })
			f.noCreate()
			free()
			if mode == "failed-frame" {
				var err error
				if socket {
					_, _, err = p.c.(*socketPeer).ws.Read(f.ctx)
				} else {
					_, err = readLine(p.r)
				}
				if err == nil {
					t.Fatal("failed physical frame remained deliverable")
				}
				if cancel := f.wsCommand("response.cancel"); cancel["response_id"] != "r1" {
					t.Fatal(cancel)
				}
				f.provider(cancelledAnswer())
				f.wsBarrier()
				f.noCreate()
				return
			}
			if second := p.read("output_audio"); second["start_sample"] != float64(48) {
				t.Fatal(second)
			}
			p.status(op, false, false)
			if mode == "cancelled" || mode == "normal-wins" {
				cancel := f.wsCommand("response.cancel")
				if cancel["response_id"] != "r1" {
					t.Fatal(cancel)
				}
			}
			edit := assertEdit(f, "conversation.item.truncate", "assistant-r1", 3)
			if mode == "normal-wins" {
				f.provider(responseTerminal("r1"))
				heartbeat(p)
			}
			f.provider(editACK(edit, "history-1"))
			if mode == "cancelled" {
				heartbeat(p)
				f.provider(cancelledAnswer())
			}
			assertSuccessor(f, p, op, 6, 2)
		})
	}
}

type interruptionClock struct {
	nanos atomic.Int64
	tick  chan time.Time
}

func newInterruptionClock() *interruptionClock {
	c := &interruptionClock{tick: make(chan time.Time, 1)}
	c.nanos.Store(time.Now().UnixNano())
	return c
}

func (c *interruptionClock) now() time.Time { return time.Unix(0, c.nanos.Load()) }
func (c *interruptionClock) configure(s *serviceConfig) {
	s.correctionNow = c.now
	s.correctionTimer = func(time.Duration) (<-chan time.Time, func()) { return c.tick, func() {} }
}
func (c *interruptionClock) expire(notify bool) {
	c.nanos.Add(int64(correctionTimeout))
	if notify {
		c.tick <- c.now()
	}
}

func TestRealtimeInterruptionLateHistoryAndFreshHealth(t *testing.T) {
	testLateHistoryAndFreshHealth(t, false)
}

func TestVoiceSocketLateDeleteAndFreshHealth(t *testing.T) {
	testLateHistoryAndFreshHealth(t, true)
}

func testLateHistoryAndFreshHealth(t *testing.T, unavailable bool) {
	clock := newInterruptionClock()
	type probeHold struct {
		payload string
		release chan struct{}
	}
	pings := make(chan probeHold, 4)
	wirePings := make(chan struct{}, 8)
	expireProbe := make(chan context.CancelFunc, 3)
	result := make(chan correctionObservation, 12)
	f := newRealtimeTransportFixture(t, nil, nil, func(s *serviceConfig) {
		if unavailable {
			useVoiceSocket(s)
		}
		clock.configure(s)
		s.probeDeadline = func(parent context.Context, _ time.Time) (context.Context, context.CancelFunc) {
			ctx, cancel := context.WithCancelCause(parent)
			expireProbe <- func() { cancel(context.DeadlineExceeded) }
			return ctx, func() { cancel(context.Canceled) }
		}
		s.observeCorrection = func(v correctionObservation) { result <- v }
	}, realtimeTestTransport{
		wrapSocket: func(conn net.Conn) net.Conn { return &observePingWrites{Conn: conn, wirePings: wirePings} },
		onPing: func(ctx context.Context, payload []byte) bool {
			h := probeHold{string(payload), make(chan struct{})}
			pings <- h
			select {
			case <-h.release:
				return true
			case <-ctx.Done():
				return false
			}
		},
	})
	connect := realPeer
	if unavailable {
		connect = v4Peer
	}
	p := connect(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	startAnswer(f, p, op)
	output := sendAnswer(f, p, op, 48, true)
	report, kind := estimatedStop(output, 48), "conversation.item.truncate"
	if unavailable {
		report, kind = object{"kind": "position_unavailable", "output_id": output}, "conversation.item.delete"
	}
	stopAndStart(p, op, 6, 2, report)
	p.status(op, false, false)
	edit := assertEdit(f, kind, "assistant-r1", 2)
	clock.expire(true)
	old := awaitTestValue(t, f.ctx, pings)
	awaitTestValue(t, f.ctx, wirePings)
	heartbeat(p)
	awaitTestValue(t, f.ctx, expireProbe)()
	if m := p.read("reply"); m["request_id"] != float64(6) || m["result"] != "busy" || m["reason"] != "media_active" {
		t.Fatal(m)
	}
	sendInputFrame(p, op, 2, 0, testPCM(17, 14))
	f.provider(editACK(edit, "history-late"))
	awaitCorrection(f, result, func(v correctionObservation) bool { return v.resolved && !v.confirmed && v.confirmedLate })
	heartbeat(p)
	f.noCreate()
	select {
	case unexpected := <-pings:
		t.Fatalf("unexpected unsolicited probe %q", unexpected.payload)
	default:
	}
	stopAndStart(p, op, 8, 2, noStopReport())
	// The actual new Ping reaches the wire while the fake peer still
	// holds its first callback. Only then allow the expired Pong.
	awaitTestValue(t, f.ctx, wirePings)
	close(old.release)
	fresh := awaitTestValue(t, f.ctx, pings)
	if fresh.payload == old.payload {
		t.Fatal("expired probe identity was reused")
	}
	stopAndStart(p, op, 8, 2, noStopReport())
	stopAndStart(p, op, 10, 2, noStopReport())
	expectInputReply(p, 10, "busy")
	heartbeat(p)
	f.noCreate()
	awaitTestValue(t, f.ctx, expireProbe)()
	expectInputReply(p, 8, "busy")
	stopAndStart(p, op, 8, 2, noStopReport())
	heartbeat(p)
	f.noCreate()
	select {
	case <-wirePings:
		t.Fatal("replaying a settled busy request launched a new probe")
	default:
	}
	stopAndStart(p, op, 12, 2, noStopReport())
	awaitTestValue(t, f.ctx, wirePings)
	close(fresh.release)
	final := awaitTestValue(t, f.ctx, pings)
	if final.payload == fresh.payload || final.payload == old.payload {
		t.Fatal("probe identity reused")
	}
	heartbeat(p)
	f.noCreate()
	close(final.release)
	assertSuccessor(f, p, op, 12, 2)
}

type observePingWrites struct {
	net.Conn
	wirePings chan<- struct{}
}

func (c *observePingWrites) Write(b []byte) (int, error) {
	n, err := c.Conn.Write(b)
	// This test uses plain WS. 0x89 is the first byte of a final Ping frame.
	if n == len(b) && n > 0 && err == nil && b[0] == 0x89 {
		c.wirePings <- struct{}{}
	}
	return n, err
}

func TestRealtimeInterruptionBeforeHandoffAndLateACK(t *testing.T) {
	for _, mode := range []string{"queued-expires", "ack-processed-late", "wrong-or-early-ack", "rejected"} {
		t.Run(mode, func(t *testing.T) {
			clock := newInterruptionClock()
			entered, release := make(chan struct{}), make(chan struct{})
			read, forward := make(chan struct{}), make(chan struct{})
			rejectionHandled := make(chan struct{})
			free := sync.OnceFunc(func() { close(release) })
			deliver := sync.OnceFunc(func() { close(forward) })
			observations := make(chan correctionObservation, 12)
			var firstACK atomic.Bool
			f := newRealtimeFixtureWithConfig(t, nil, nil, func(s *serviceConfig) {
				clock.configure(s)
				s.observeCorrection = func(v correctionObservation) { observations <- v }
				s.beforeProviderWrite = func(ctx context.Context, id providerActionID) bool {
					if id.kind != providerTruncate || (mode != "queued-expires" && mode != "wrong-or-early-ack") {
						return true
					}
					close(entered)
					select {
					case <-release:
						return true
					case <-ctx.Done():
						return false
					}
				}
				s.beforeProviderFact = func(ctx context.Context, fact providerFact) {
					if fact.kind == factHistoryEdited && firstACK.CompareAndSwap(false, true) &&
						(mode == "ack-processed-late" || mode == "wrong-or-early-ack") {
						close(read)
						select {
						case <-forward:
						case <-ctx.Done():
						}
					}
				}
				s.afterProviderFact = func(fact providerFact) {
					if fact.kind == factHistoryRejected {
						close(rejectionHandled)
					}
				}
			})
			t.Cleanup(free)
			t.Cleanup(deliver)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			startAnswer(f, p, op)
			output := sendAnswer(f, p, op, 52, true)
			stopAndStart(p, op, 6, 2, estimatedStop(output, 48))
			p.status(op, false, false)
			switch mode {
			case "queued-expires":
				waitSignal(t, f.ctx, entered)
				clock.expire(false)
				free()
			case "wrong-or-early-ack":
				waitSignal(t, f.ctx, entered)
				provisional := object{"type": "conversation.item.truncate", "item_id": "assistant-r1", "content_index": 0, "audio_end_ms": 2}
				f.provider(editACK(provisional, "early"))
				waitSignal(t, f.ctx, read)
				free()
				edit := assertEdit(f, "conversation.item.truncate", "assistant-r1", 2)
				deliver()
				f.provider(editACK(edit, "early"))
				for n, field := range []string{"item_id", "content_index", "audio_end_ms", "type"} {
					ack := editACK(edit, "wrong-"+strconv.Itoa(n))
					switch field {
					case "item_id":
						ack[field] = "assistant-another"
					case "type":
						ack[field] = "conversation.item.deleted"
					default:
						ack[field] = 1
					}
					f.provider(ack)
				}
				f.wsBarrier()
				heartbeat(p)
				f.provider(editACK(edit, "matching"))
			case "ack-processed-late":
				edit := assertEdit(f, "conversation.item.truncate", "assistant-r1", 2)
				f.provider(editACK(edit, "delayed"))
				waitSignal(t, f.ctx, read)
				clock.expire(false)
				deliver()
				awaitCorrection(f, observations, func(v correctionObservation) bool { return v.confirmedLate && !v.confirmed })
			case "rejected":
				edit := assertEdit(f, "conversation.item.truncate", "assistant-r1", 2)
				f.provider(object{"type": "error", "error": object{"event_id": edit["event_id"], "code": "correction_rejected"}})
				waitSignal(t, f.ctx, rejectionHandled)
				heartbeat(p)
				for len(observations) > 0 {
					if v := <-observations; v.resolved {
						t.Fatal("provider rejection resolved correction before original cutoff")
					}
				}
				clock.expire(true)
			}
			assertSuccessor(f, p, op, 6, 2)
		})
	}
}

func waitSignal(t *testing.T, ctx context.Context, signal <-chan struct{}) {
	t.Helper()
	select {
	case <-signal:
	case <-ctx.Done():
		t.Fatal("expected barrier was not reached")
	}
}

type interruptionWireGate struct {
	net.Conn
	armed            *atomic.Bool
	entered, release chan struct{}
	broken           bool
	afterWrite       bool
}

func (g *interruptionWireGate) Write(b []byte) (int, error) {
	if !g.armed.CompareAndSwap(true, false) {
		return g.Conn.Write(b)
	}
	if g.afterWrite {
		n, err := g.Conn.Write(b)
		close(g.entered)
		<-g.release
		return n, err
	}
	close(g.entered)
	<-g.release
	if g.broken {
		n, _ := g.Conn.Write(b[:min(6, len(b))])
		g.Conn.Close()
		return n, io.ErrUnexpectedEOF
	}
	return g.Conn.Write(b)
}

func TestRealtimeInterruptionAfterLibraryHandoff(t *testing.T) {
	for _, tc := range []struct {
		name   string
		kind   providerActionKind
		tls    bool
		broken bool
	}{
		{"edit-ws", providerTruncate, false, false},
		{"edit-wss", providerTruncate, true, false},
		{"edit-broken", providerTruncate, false, true},
		{"cancel-wss", providerCancel, true, false},
		{"cancel-broken", providerCancel, false, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			clock := newInterruptionClock()
			entered, release := make(chan struct{}), make(chan struct{})
			ping, pong := make(chan struct{}), make(chan struct{})
			terminal := make(chan struct{}, 1)
			var armed atomic.Bool
			free := sync.OnceFunc(func() { close(release) })
			respond := sync.OnceFunc(func() { close(pong) })
			f := newRealtimeTransportFixture(t, nil, nil, func(s *serviceConfig) {
				clock.configure(s)
				s.beforeProviderWrite = func(_ context.Context, id providerActionID) bool {
					if id.kind == tc.kind {
						armed.Store(true)
					}
					return true
				}
				s.afterProviderFact = func(f providerFact) {
					if f.kind == factTerminal && f.response == "r1" {
						terminal <- struct{}{}
					}
				}
			}, realtimeTestTransport{
				tls: tc.tls,
				wrapSocket: func(conn net.Conn) net.Conn {
					return &interruptionWireGate{Conn: conn, armed: &armed, entered: entered, release: release, broken: tc.broken}
				},
				onPing: func(ctx context.Context, _ []byte) bool {
					close(ping)
					select {
					case <-pong:
						return true
					case <-ctx.Done():
						return false
					}
				},
			})
			t.Cleanup(free)
			t.Cleanup(respond)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			startAnswer(f, p, op)
			output := sendAnswer(f, p, op, 48, tc.kind != providerCancel)
			stopAndStart(p, op, 6, 2, estimatedStop(output, 48))
			p.status(op, false, false)
			waitSignal(t, f.ctx, entered)
			if tc.kind == providerCancel {
				// Independently deliver natural terminal while the actual
				// cancel Write still holds the client's frame writer.
				f.provider(responseTerminal("r1"))
			}
			waitSignal(t, f.ctx, terminal)
			clock.expire(true)
			heartbeat(p)
			f.noCreate()
			free()
			if tc.broken {
				expectInputReply(p, 6, "not_ready")
				p.status(nil, false, false)
				select {
				case _, open := <-f.commands:
					if open {
						t.Fatal("unexpected complete command on broken socket")
					}
				case <-f.ctx.Done():
					t.Fatal("broken original socket remained open")
				}
				heartbeat(p)
				p.send(object{"type": "start", "request_id": 11})
				next := p.reply(11)["operation_id"]
				if next == op {
					t.Fatal("loss reused the original operation")
				}
				p.status(next, false, false)
				f.commands = make(chan object, 32)
				f.watch(f.peers)
				stopAndStart(p, next, 12, 1, noStopReport())
				assertSuccessor(f, p, next, 12, 1)
				return
			}
			if tc.kind == providerCancel {
				if cancel := f.wsCommand("response.cancel"); cancel["response_id"] != "r1" {
					t.Fatal(cancel)
				}
			} else {
				// Peer receives the first edit bytes only after the original
				// correction deadline and after the held socket is released.
				assertEdit(f, "conversation.item.truncate", "assistant-r1", 2)
			}
			waitSignal(t, f.ctx, ping)
			heartbeat(p)
			f.noCreate()
			respond()
			assertSuccessor(f, p, op, 6, 2)
		})
	}
}

func TestRealtimeInterruptionProbeResultAtDeadlineIsUnusable(t *testing.T) {
	clock := newInterruptionClock()
	var probeOffset atomic.Int64
	var pings atomic.Int32
	f := newRealtimeTransportFixture(t, nil, nil, func(s *serviceConfig) {
		clock.configure(s)
		s.probeNow = func() time.Time { return time.Now().Add(time.Duration(probeOffset.Load())) }
	}, realtimeTestTransport{
		onPing: func(_ context.Context, _ []byte) bool {
			if pings.Add(1) == 1 {
				// Deliver the real matching Pong while the worker observes
				// the absolute deadline reached and its context is still ready
				// to return success from the library.
				probeOffset.Store(int64(2 * providerIOTimeout))
			} else {
				probeOffset.Store(0)
			}
			return true
		},
	})
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	startAnswer(f, p, op)
	output := sendAnswer(f, p, op, 48, true)
	stopAndStart(p, op, 6, 2, estimatedStop(output, 48))
	p.status(op, false, false)
	assertEdit(f, "conversation.item.truncate", "assistant-r1", 2)
	clock.expire(true)
	expectInputReply(p, 6, "busy")
	heartbeat(p)
	f.noCreate()
	stopAndStart(p, op, 8, 2, noStopReport())
	assertSuccessor(f, p, op, 8, 2)
	if got := pings.Load(); got != 2 {
		t.Fatalf("got %d probes, want one per explicit request", got)
	}
}

type observedProviderClose struct {
	streamingProvider
	observe func()
}

func (p observedProviderClose) close() {
	p.streamingProvider.close()
	p.observe()
}

func TestRealtimeInterruptionCapsRejectedHealthRequests(t *testing.T) {
	for _, mode := range []string{"reattach", "failed-write", "end", "loss"} {
		t.Run(mode, func(t *testing.T) {
			const first = 6
			const last = first + maxRejectedHealthRequests - 1
			const extra = 91
			clock := newInterruptionClock()
			entered, release := make(chan struct{}), make(chan struct{})
			resume := sync.OnceFunc(func() { close(release) })
			seen := make(chan string, 4)
			ended := make(chan string, 2)
			providerClosed := make(chan struct{})
			signalClose := sync.OnceFunc(func() { close(providerClosed) })
			var allowHealth atomic.Bool
			var pings atomic.Int32
			f := newRealtimeTransportFixture(t, func(ln net.Listener) net.Listener {
				var failure error
				if mode == "failed-write" {
					failure = io.ErrUnexpectedEOF
				}
				return &firstWriteListener{
					Listener: ln, entered: entered, release: release, failure: failure,
					match: func(frame []byte) bool {
						return bytes.Contains(frame, []byte(`"type":"reply"`)) &&
							bytes.Contains(frame, []byte(`"result":"busy"`)) &&
							bytes.Contains(frame, []byte(`"request_id":`+strconv.Itoa(last)+","))
					},
				}
			}, nil, func(s *serviceConfig) {
				clock.configure(s)
				setup := s.setup
				s.setup = func(ctx context.Context, prompts object) (streamingProvider, error) {
					provider, err := setup(ctx, prompts)
					if err != nil {
						return nil, err
					}
					return observedProviderClose{streamingProvider: provider, observe: signalClose}, nil
				}
				s.probeNow = func() time.Time {
					if allowHealth.Load() {
						return time.Now()
					}
					return time.Now().Add(2 * providerIOTimeout)
				}
				s.afterVoiceCommand = func(c command) {
					if c.kind == "end" || (c.kind == "utterance_start" && c.num("request_id") == extra) {
						seen <- c.kind
					}
				}
				s.writerSettled = func(conn net.Conn) { ended <- conn.RemoteAddr().String() }
			}, realtimeTestTransport{onPing: func(_ context.Context, _ []byte) bool {
				pings.Add(1)
				return true
			}})
			t.Cleanup(resume)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			startAnswer(f, p, op)
			out := sendAnswer(f, p, op, 48, true)
			stopAndStart(p, op, first, 2, estimatedStop(out, 48))
			p.status(op, false, false)
			assertEdit(f, "conversation.item.truncate", "assistant-r1", 2)
			clock.expire(true)
			expectInputReply(p, first, "busy")
			stopAndStart(p, op, first, 2, noStopReport())
			heartbeat(p)
			for req := first + 1; req < last; req++ {
				stopAndStart(p, op, req, 2, noStopReport())
				expectInputReply(p, req, "busy")
			}
			stopAndStart(p, op, last, 2, noStopReport())
			waitSignal(t, f.ctx, entered)
			stopAndStart(p, op, first, 2, noStopReport())
			stopAndStart(p, op, last, 2, noStopReport())
			sendInputFrame(p, op, 2, 0, testPCM(19, 14))
			stopAndStart(p, op, extra, 2, noStopReport())
			if awaitTestValue(t, f.ctx, seen) != "utterance_start" {
				t.Fatal("late requests were not handled before the write was released")
			}
			f.noCreate()
			if mode == "end" {
				p.send(object{"type": "end", "request_id": 92, "operation_id": op})
				if awaitTestValue(t, f.ctx, seen) != "end" {
					t.Fatal("End was not accepted while the last busy was held")
				}
			}
			if mode == "loss" {
				f.wire.CloseNow()
				waitSignal(t, f.ctx, providerClosed)
			}
			resume()
			if mode != "failed-write" {
				reply := p.read("reply")
				if reply["request_id"] != float64(last) || reply["operation_id"] != op || reply["result"] != "busy" {
					t.Fatal("the last busy did not belong to the original operation and request")
				}
			}
			switch mode {
			case "end", "loss":
				reason := "provider_lost"
				if mode == "end" {
					p.reply(92)
					reason = "operation_ended"
				}
				if status := p.read("status"); status["operation_id"] != nil || status["reason"] != reason {
					t.Fatal("last busy completion interfered with the accepted operation outcome")
				}
				heartbeat(p)
				p.send(object{"type": "start", "request_id": 93})
				newWS := awaitTestValue(t, f.ctx, f.peers)
				t.Cleanup(func() { newWS.CloseNow() })
				newOp := p.reply(93)["operation_id"]
				if newOp == nil || newOp == op {
					t.Fatal("recovered attachment could not open a new operation")
				}
				p.status(newOp, false, false)
			default:
				if _, err := readLine(p.r); mode == "reattach" && err != io.EOF || mode == "failed-write" && err == nil {
					t.Fatalf("expected the attachment to close without extra frames: %v", err)
				}
				observeWriter(t, f, ended, p)
				next := f.replacementPeer()
				status := next.read("status")
				if status["operation_id"] != op || status["next_utterance_id"] != float64(2) {
					t.Fatal("attachment retirement changed the operation or cursor")
				}
				next.send(object{"type": "media_ready", "request_id": 2, "ready": true})
				next.reply(2)
				next.status(op, false, false)
				allowHealth.Store(true)
				const nextRequest = 94
				stopAndStart(next, op, nextRequest, 2, noStopReport())
				assertSuccessor(f, next, op, nextRequest, 2)
			}
			wantPings := int32(maxRejectedHealthRequests)
			if mode == "reattach" || mode == "failed-write" {
				wantPings++
			}
			if pings.Load() != wantPings {
				t.Fatalf("got %d probes, want %d", pings.Load(), wantPings)
			}
		})
	}
}

type observeSocketClose struct {
	net.Conn
	done func()
}

type timedInterruptionWire struct {
	*observeSocketClose
	armed   *atomic.Bool
	entered chan struct{}
	closed  <-chan struct{}
}

func (c *timedInterruptionWire) Write(b []byte) (int, error) {
	if !c.armed.CompareAndSwap(true, false) {
		return c.Conn.Write(b)
	}
	close(c.entered)
	<-c.closed
	return 0, net.ErrClosed
}

func TestRealtimeInterruptionHandedWriteHasFiniteIO(t *testing.T) {
	clock := newInterruptionClock()
	entered, closed := make(chan struct{}), make(chan struct{})
	var armed atomic.Bool
	f := newRealtimeTransportFixture(t, nil, nil, func(s *serviceConfig) {
		clock.configure(s)
		s.beforeProviderWrite = func(_ context.Context, id providerActionID) bool {
			if id.kind == providerTruncate {
				armed.Store(true)
			}
			return true
		}
	}, realtimeTestTransport{
		timeout: providerIOTimeout + 5*time.Second,
		wrapSocket: func(socket net.Conn) net.Conn {
			return &timedInterruptionWire{
				observeSocketClose: &observeSocketClose{Conn: socket, done: sync.OnceFunc(func() { close(closed) })},
				armed:              &armed, entered: entered, closed: closed,
			}
		},
	})
	p := realPeer(t, f.ln)
	if err := p.c.SetDeadline(time.Now().Add(providerIOTimeout + 4*time.Second)); err != nil {
		t.Fatal(err)
	}
	op := beginOperation(p)
	f.watch(f.peers)
	startAnswer(f, p, op)
	output := sendAnswer(f, p, op, 48, true)
	stopAndStart(p, op, 6, 2, estimatedStop(output, 48))
	p.status(op, false, false)
	waitSignal(t, f.ctx, entered)
	clock.expire(true)
	heartbeat(p)
	select {
	case <-closed:
		t.Fatal("elapsed correction deadline closed a handed-off write")
	default:
	}
	// No test code closes or releases this write. The library's real bounded
	// Write context closes the socket and allows the service to settle loss.
	waitSignal(t, f.ctx, closed)
	if f.ctx.Err() != nil {
		t.Fatal("fixture cancellation, rather than the finite provider I/O bound, closed the socket")
	}
	expectInputReply(p, 6, "not_ready")
	p.status(nil, false, false)
	heartbeat(p)
}

func (c *observeSocketClose) Close() error {
	err := c.Conn.Close()
	c.done()
	return err
}

func TestRealtimeInterruptionEndClosesOriginalProbe(t *testing.T) {
	clock := newInterruptionClock()
	ping, pong, closed := make(chan struct{}), make(chan struct{}), make(chan struct{})
	returned, releaseResult, observedStale := make(chan struct{}), make(chan struct{}), make(chan bool, 1)
	var sockets atomic.Int32
	respond := sync.OnceFunc(func() { close(pong) })
	forward := sync.OnceFunc(func() { close(releaseResult) })
	f := newRealtimeTransportFixture(t, nil, nil, func(s *serviceConfig) {
		clock.configure(s)
		s.beforeInterruptionResult = func(ctx context.Context, result interruptionWriteResult) {
			if result.action.kind == providerProbe {
				close(returned)
				select {
				case <-releaseResult:
				case <-ctx.Done():
				}
			}
		}
		s.afterInterruptionResult = func(result interruptionWriteResult, current bool) {
			if result.action.kind == providerProbe {
				observedStale <- current
			}
		}
	}, realtimeTestTransport{
		wrapSocket: func(conn net.Conn) net.Conn {
			if sockets.Add(1) == 1 {
				return &observeSocketClose{Conn: conn, done: sync.OnceFunc(func() { close(closed) })}
			}
			return conn
		},
		onPing: func(ctx context.Context, _ []byte) bool {
			close(ping)
			select {
			case <-pong:
				return true
			case <-ctx.Done():
				return false
			}
		},
	})
	t.Cleanup(respond)
	t.Cleanup(forward)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	oldCommands := f.commands
	startAnswer(f, p, op)
	output := sendAnswer(f, p, op, 48, true)
	stopAndStart(p, op, 6, 2, estimatedStop(output, 48))
	p.status(op, false, false)
	assertEdit(f, "conversation.item.truncate", "assistant-r1", 2)
	clock.expire(true)
	waitSignal(t, f.ctx, ping)
	p.send(object{"type": "end", "request_id": 7, "operation_id": op})
	expectInputReply(p, 6, "not_ready")
	p.reply(7)
	p.status(nil, false, false)
	waitSignal(t, f.ctx, closed)
	waitSignal(t, f.ctx, returned)
	p.send(object{"type": "start", "request_id": 8})
	next := p.reply(8)["operation_id"]
	if next == op {
		t.Fatal("End did not isolate the new operation")
	}
	p.status(next, false, false)
	f.commands = make(chan object, 32)
	f.watch(f.peers)
	respond()
	forward()
	if awaitTestValue(t, f.ctx, observedStale) {
		t.Fatal("old worker result was treated as belonging to the new operation")
	}
	select {
	case _, open := <-oldCommands:
		if open {
			t.Fatal("old operation forwarded an unexpected command")
		}
	case <-f.ctx.Done():
		t.Fatal("old provider did not observe closure")
	}
	heartbeat(p)
	f.noCreate()
	stopAndStart(p, next, 9, 1, noStopReport())
	assertSuccessor(f, p, next, 9, 1)
}

func TestRealtimeInterruptionWaitsForExactOriginalItem(t *testing.T) {
	for _, expires := range []bool{false, true} {
		name := "exact-before-cutoff"
		if expires {
			name = "exact-after-cutoff"
		}
		t.Run(name, func(t *testing.T) {
			clock := newInterruptionClock()
			f := newRealtimeFixtureWithConfig(t, nil, nil, clock.configure)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			startAnswerWithoutItem(f, p, op)
			output := sendAnswer(f, p, op, 48, false)
			report := estimatedStop(output, 48)
			stopAndStart(p, op, 6, 2, report)
			p.status(op, false, false)
			f.wsCommand("response.cancel")
			// Neither an unrelated response nor a different assistant item
			// associated with this response can authorize the edit.
			f.provider(assistantItem("newer-response", "assistant-r1"))
			f.provider(assistantItem("r1", "assistant-newer"))
			stopAndStart(p, op, 8, 2, estimatedStop(output, 24))
			expectInputReply(p, 8, "invalid")
			stopAndStart(p, op, 9, 2, report)
			expectInputReply(p, 9, "busy")
			opWrong := "0123456789abcdef0123456789abcdef"
			stopAndStart(p, opWrong, 10, 2, report)
			expectInputReply(p, 10, "stale")
			stopAndStart(p, op, 11, 2, estimatedStop(output.(float64)+1, 48))
			expectInputReply(p, 11, "stale")
			f.wsBarrier()
			f.noCreate()
			if expires {
				clock.expire(false)
			}
			f.provider(assistantItem("r1", "assistant-r1"))
			if !expires {
				edit := assertEdit(f, "conversation.item.truncate", "assistant-r1", 2)
				f.provider(editACK(edit, "exact-history"))
			}
			f.provider(cancelledAnswer())
			assertSuccessor(f, p, op, 6, 2)
		})
	}
}

func TestRealtimeInterruptionUnsupportedPartKeepsOriginalDeadline(t *testing.T) {
	clock := newInterruptionClock()
	f := newRealtimeFixtureWithConfig(t, nil, nil, clock.configure)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	startAnswer(f, p, op)
	pcm := responsePCM("r1", testPCM(48, 17))
	pcm["content_index"] = 1
	f.provider(pcm)
	p.status(op, false, true)
	output := p.read("output_audio")["output_id"]
	part := responsePartDone("r1")
	part["content_index"] = 1
	f.provider(part)
	terminal := responseTerminal("r1")
	item := terminal["response"].(object)["output"].([]object)[0]
	item["content"] = append([]object{{"type": "output_text", "text": ""}}, item["content"].([]object)...)
	f.provider(terminal)
	p.read("output_done")
	stopAndStart(p, op, 6, 2, estimatedStop(output, 48))
	p.status(op, false, false)
	heartbeat(p)
	f.noCreate()
	clock.expire(true)
	assertSuccessor(f, p, op, 6, 2)
}

func TestRealtimeInterruptionLateACKCannotAffectSuccessor(t *testing.T) {
	clock := newInterruptionClock()
	observations := make(chan correctionObservation, 12)
	writes := make(chan historyLookupCounts, 2)
	receipts := make(chan historyLookupCounts, 2)
	entered, release := make(chan struct{}), make(chan struct{})
	free := sync.OnceFunc(func() { close(release) })
	var armed atomic.Bool
	truncates := 0
	var owner *voiceOperation
	f := newRealtimeTransportFixture(t, nil, nil, func(s *serviceConfig) {
		clock.configure(s)
		s.observeCorrection = func(v correctionObservation) { observations <- v }
		s.beforeProviderWrite = func(_ context.Context, id providerActionID) bool {
			if id.kind == providerTruncate {
				truncates++
				if truncates == 2 {
					armed.Store(true)
				}
			}
			return true
		}
		s.afterInterruptionResult = func(result interruptionWriteResult, current bool) {
			if current && result.action.kind == providerTruncate {
				owner = result.op
				writes <- historyLookups(owner)
			}
		}
		s.afterProviderFact = func(fact providerFact) {
			if owner != nil && fact.kind == factHistoryEdited && fact.action.turn != 0 {
				receipts <- historyLookups(owner)
			}
		}
	}, realtimeTestTransport{
		wrapSocket: func(conn net.Conn) net.Conn {
			return &interruptionWireGate{Conn: conn, armed: &armed, entered: entered, release: release, afterWrite: true}
		},
	})
	t.Cleanup(free)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	startAnswer(f, p, op)
	output := sendAnswer(f, p, op, 48, true)
	stopAndStart(p, op, 6, 2, estimatedStop(output, 48))
	p.status(op, false, false)
	edit := assertEdit(f, "conversation.item.truncate", "assistant-r1", 2)
	if got := awaitTestValue(t, f.ctx, writes); got != (historyLookupCounts{active: 1, wire: 1}) {
		t.Fatalf("unacknowledged original edit was not retained: %+v", got)
	}
	clock.expire(true)
	p.reply(6)
	p.status(op, true, false)
	pcm := testPCM(19, 31)
	sendInputFrame(p, op, 2, 0, pcm)
	endInput(p, op, 7, 2, len(pcm)/2)
	token := f.create(pcm)
	p.reply(7)
	f.provider(responsePCM("r1", pcm))
	f.provider(responseCreated("r2", token))
	f.provider(assistantItem("r2", "assistant-r2"))
	f.provider(responsePCM("r2", pcm))
	p.status(op, false, true)
	nextOutput := p.read("output_audio")["output_id"]
	if nextOutput == output {
		t.Fatal("retired output reused")
	}
	f.provider(responsePartDone("r2"))
	f.provider(responseTerminal("r2"))
	p.read("output_done")
	stopAndStart(p, op, 8, 3, estimatedStop(nextOutput, 0))
	p.status(op, false, false)
	nextEdit := assertEdit(f, "conversation.item.truncate", "assistant-r2", 0)
	waitSignal(t, f.ctx, entered)
	f.provider(editACK(edit, "during-successor"))
	if got := awaitTestValue(t, f.ctx, receipts); got != (historyLookupCounts{active: 1, retired: 1, wire: 1}) {
		t.Fatalf("late ACK must retire only its original edit: %+v", got)
	}
	awaitCorrection(f, observations, func(v correctionObservation) bool {
		return v.output == int(output.(float64)) && v.confirmedLate && !v.confirmed
	})
	f.provider(editACK(edit, "during-successor"))
	heartbeat(p)
	f.noCreate()
	free()
	if got := awaitTestValue(t, f.ctx, writes); got != (historyLookupCounts{active: 1, retired: 1, wire: 1}) {
		t.Fatalf("successor write settlement revived the retired original or lost its own edit: %+v", got)
	}
	f.provider(editACK(nextEdit, "successor-ack"))
	if got := awaitTestValue(t, f.ctx, receipts); got != (historyLookupCounts{retired: 2}) {
		t.Fatalf("matching successor ACK did not retire its edit: %+v", got)
	}
	assertSuccessor(f, p, op, 8, 3)
}

func TestRealtimeInterruptionCancelsExactLateCreateAfterDetach(t *testing.T) {
	entered, release := make(chan struct{}), make(chan struct{})
	free := sync.OnceFunc(func() { close(release) })
	f := newRealtimeFixture(t, func(ln net.Listener) net.Listener {
		return &firstWriteListener{Listener: ln, entered: entered, release: release}
	})
	t.Cleanup(free)
	a := realPeer(t, f.ln)
	op := beginOperation(a)
	f.watch(f.peers)
	pcm := testPCM(17, 13)
	sendTurn(a, op, 4, 1, pcm)
	token := f.create(pcm)
	waitSignal(t, f.ctx, entered)
	if err := a.c.(*net.TCPConn).CloseWrite(); err != nil {
		t.Fatal(err)
	}
	b := f.replacementPeer()
	readyPeer(b, op)
	requestTurn(b, op, 4, 2, true)
	f.provider(responseCreated("unrelated", "9999"))
	f.wsBarrier()
	f.noCreate()
	f.provider(responseCreated("r1", token))
	if m := f.wsCommand("response.cancel"); m["response_id"] != "r1" {
		t.Fatal(m)
	}
	f.provider(responsePCM("r1", pcm))
	f.provider(cancelledAnswer())
	f.wsBarrier()
	requestTurn(b, op, 5, 2, true)
	f.noCreate()
	free()
	request := 6
	f.awaitAdmission(b, op, request)
	sendInputFrame(b, op, 2, 0, pcm)
	endInput(b, op, request+1, 2, len(pcm)/2)
	if f.create(pcm) == token {
		t.Fatal("old create token reused")
	}
	b.reply(request + 1)
	f.wsBarrier()
	heartbeat(b)
	f.noCreate()
}
