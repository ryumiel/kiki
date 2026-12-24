package voice

import (
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/coder/websocket/wsjson"
	"github.com/ryumiel/kiki/kiki-rio/voicepcm"
)

func TestCharacterPublisherURL(t *testing.T) {
	t.Setenv("KIKI_CHARACTER_TOKEN", strings.Repeat("x", 32))
	t.Setenv("KIKI_CHARACTER_CA", "")
	const valid = "wss://example.test/character-av/3"
	for _, address := range []string{valid, "wss://example.test", "wss://example.test/character-av/1",
		"wss://example.test/character-av/2", "ws://example.test/character-av/3",
		"wss://example.test/service/character-av/3", valid + "/", valid + "?x", valid + "#fragment"} {
		t.Setenv("KIKI_CHARACTER_URL", address)
		if (configuredCharacter() != nil) != (address == valid) {
			t.Fatal(address)
		}
	}
}

func TestCharacterRetiredPackets(t *testing.T) {
	c := characterSession{ctx: t.Context(), out: make(chan characterPacket, 5)}
	audio := deliveryPCM{operation: strings.Repeat("a", 32), output: 1}
	c.sendPCM(&audio, 0, testPCM(8, 1))
	c.submit(object{"type": "output_done", "output_id": 1})
	c.retired.Store(1)
	c.submit(object{"type": "cancel", "output_id": 1})
	audio.output = 2
	c.sendPCM(&audio, 1, testPCM(8, 2))
	for i, want := range []bool{true, true, true, false, false} {
		select {
		case packet := <-c.out:
			if packet.stale(c.retired.Load()) != want {
				t.Fatalf("wrong fence for packet %d", i)
			}
		default:
			t.Fatalf("missing packet %d", i)
		}
	}
}

func TestCharacterPlaybackReset(t *testing.T) {
	c := characterSession{persistent: true, phase: "drained", output: 1}
	if !c.finishPlayback() || c.phase != "ready" || c.output != 0 || c.retired.Load() != 1 {
		t.Fatal("completed drain must retire and clear the output")
	}
	c.startPlayback(2)
	c.interruptPlayback(2)
	c.resumePlayback(2)
	if c.phase != "cancelling" || c.output != 2 || c.retired.Load() != 2 {
		t.Fatal("early resume must wait for cancellation acknowledgement")
	}
	c.updatePlayback(object{"type": "cancelled", "output_id": float64(2)}, 0, object{})
	c.resumePlayback(1)
	if c.phase != "muted" || c.output != 2 {
		t.Fatal("stale resume must leave the interrupted output muted")
	}
	c.resumePlayback(2)
	if c.phase != "ready" || c.output != 0 || c.retired.Load() != 2 {
		t.Fatal("matching resume must clear the output and preserve retirement")
	}
}

func TestCharacterBusyUpgrade(t *testing.T) {
	for _, tc := range []struct{ status, limit, want int }{{503, 2, 3}, {503, 9, 4}, {401, 1, 1}} {
		var calls atomic.Int32
		server := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if int(calls.Add(1)) <= tc.limit {
				w.WriteHeader(tc.status)
				return
			}
			conn, err := websocket.Accept(w, r, nil)
			if err == nil {
				conn.CloseNow()
			}
		}))
		endpoint := characterEndpoint{"wss" + strings.TrimPrefix(server.URL, "https") + characterPublisherPath, strings.Repeat("x", 32), server.Client()}
		conn, err := endpoint.dial(t.Context())
		if conn != nil {
			conn.CloseNow()
		}
		server.Close()
		if int(calls.Load()) != tc.want || (err == nil) != (tc.want > tc.limit) {
			t.Fatalf("status %d: %d calls, err %v", tc.status, calls.Load(), err)
		}
	}
}

func TestCharacterNativeGeneralRoute(t *testing.T) {
	s := voiceService{operation: &voiceOperation{ctx: context.Background()}}
	base := &baseDefinition{general: true}
	turn := s.composeVoiceTurn(&inputLease{base: base})
	defer turn.retire()
	g := generation{generalExchange: 1, base: base, dcs: turn}
	if !g.characterEligible() {
		t.Fatal("native General authoring must retain character playback")
	}
	g.generalExchange = 0
	if g.characterEligible() {
		t.Fatal("missing General admission")
	}
	g.generalExchange = 2
	base.general = false
	if g.characterEligible() {
		t.Fatal("custom activity")
	}
	base.general = true
	turn.commonOnly = false
	if g.characterEligible() {
		t.Fatal("flight turn")
	}
}

func TestCharacterStalePublisherAfterResubscribe(t *testing.T) {
	for _, mode := range []string{"same-attachment", "reconnect"} {
		t.Run(mode, func(t *testing.T) {
			var frames []object
			s := voiceService{peers: make(map[*voiceAttachment]struct{})}
			s.state.id = strings.Repeat("a", 32)
			attach := func() *voiceAttachment {
				p := &voiceAttachment{epoch: &deliveryEpoch{}, mediaOwner: true, attachment: &attachment{
					session: &s.state, hello: true, shared: true, ready: true,
					send: func(m object) error { frames = append(frames, m); return nil },
				}}
				s.current = p
				s.peers[p] = struct{}{}
				return p
			}
			// Reuse the wire IDs so only publisher and attachment identity
			// distinguish the delayed events from valid replacement events.
			subscribe := func(p *voiceAttachment) *characterSession {
				ctx, cancel := context.WithCancel(t.Context())
				t.Cleanup(cancel)
				c := &characterSession{id: strings.Repeat("b", 32), persistent: true, ctx: ctx, cancel: cancel,
					phase: "answered", ready: make(chan struct{}, 1), out: make(chan characterPacket, 1)}
				p.epoch.character = c
				s.characterUpdate(characterEvent{p, c, object{"type": "ready"}})
				if len(frames) != 1 || frames[0]["type"] != "character_ready" || c.phase != "ready" {
					t.Fatalf("subscription not ready: %v", frames)
				}
				frames = nil
				return c
			}
			oldPeer := attach()
			old := subscribe(oldPeer)
			old.startPlayback(1)
			p := oldPeer
			if mode == "reconnect" {
				delete(s.peers, oldPeer)
				old.cancel()
				p = attach()
			} else {
				p.closeCharacter()
			}
			current := subscribe(p)
			p.output, p.outputSamples = 1, 681
			p.delivery = &deliveryState{character: current}
			current.startPlayback(p.output)

			// Dispatch synchronously on the voice loop boundary, with each
			// delayed progress event arriving in its otherwise valid phase.
			stale := func(m object, phase string) {
				t.Helper()
				s.characterUpdate(characterEvent{oldPeer, old, m})
				if len(frames) != 0 || s.current != p || p.epoch.character != current || current.ctx.Err() != nil ||
					current.phase != phase || current.output != 1 || p.output != 1 || p.played != 0 {
					t.Fatalf("stale %v affected replacement: frames=%v phase=%s output=%d played=%d", m, frames, current.phase, p.output, p.played)
				}
			}
			playing := object{"type": "playing", "operation_id": p.id(), "output_id": float64(1)}
			drained := object{"type": "drained", "operation_id": p.id(), "output_id": float64(1), "final_samples": float64(681)}
			stale(nil, "busy")
			stale(playing, "busy")
			s.characterUpdate(characterEvent{p, current, playing})
			if len(frames) != 1 || frames[0]["type"] != "character_playing" || frames[0]["session_id"] != current.id {
				t.Fatalf("replacement playing: %v", frames)
			}
			frames = nil
			stale(drained, "playing")
			s.characterUpdate(characterEvent{p, current, drained})
			if len(frames) != 1 || frames[0]["type"] != "character_drained" || frames[0]["final_samples"] != 681 ||
				current.phase != "drained" || p.output != 1 || p.played != 0 {
				t.Fatalf("replacement drain: %v", frames)
			}
			p.onDrain = func() {
				if !p.delivery.character.finishPlayback() {
					t.Fatal("replacement could not finish playback")
				}
			}
			if err := p.handle(command{kind: "playback", data: object{"state": "complete", "operation_id": p.id(),
				"output_id": float64(1), "played_samples": float64(681)}}); err != nil {
				t.Fatal(err)
			}
			if p.output != 0 || p.epoch.character != current || current.phase != "ready" || current.retired.Load() != 1 {
				t.Fatal("replacement did not return to ready after owner completion")
			}
		})
	}
}

func TestCharacterOwnerOutput(t *testing.T) {
	for _, mode := range []string{"complete", "leave", "lost", "lost-ptt", "malformed", "interrupt", "persistent", "unconfirmed", "consecutive", "binary-ready"} {
		t.Run(mode, func(t *testing.T) { characterOwnerOutput(t, mode) })
	}
}

func characterOwnerOutput(t *testing.T, mode string) {
	const sid = "123456789abcdef0123456789abcdef0"
	const sdp = "v=0\r\na=candidate:1 1 udp 123 127.0.0.1 1 typ host\r\n"
	output := testPCM(681, 37)
	token := strings.Repeat("x", 32)
	persistent := mode == "persistent" || mode == "unconfirmed" || mode == "consecutive"
	feature := characterFeature
	if persistent {
		feature = persistentCharacter
	}
	data, err := os.ReadFile("../../../contracts/character-av-v3.json")
	if err != nil {
		t.Fatal(err)
	}
	var table struct {
		Frames []struct {
			Sender   string
			Required object `json:"required_example"`
			Optional []string
		}
	}
	if err := json.Unmarshal(data, &table); err != nil {
		t.Fatal(err)
	}
	check := func(sender string, m object) {
		for _, frame := range table.Frames {
			if frame.Sender != sender || frame.Required["type"] != m["type"] {
				continue
			}
			for k := range frame.Required {
				if m[k] == nil {
					t.Errorf("missing %s on %s", k, m["type"])
				}
			}
			for k := range m {
				if frame.Required[k] == nil && !slices.Contains(frame.Optional, k) {
					t.Errorf("unknown %s on %s", k, m["type"])
				}
			}
			return
		}
		t.Errorf("unknown %s frame %v", sender, m["type"])
	}
	drop := make(chan struct{})
	closed := make(chan websocket.StatusCode, 1)
	idle := make(chan struct{})
	received := make(chan object, 1)
	server := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.RequestURI() != "/character-av/3" || r.Header.Get("Authorization") != "Bearer "+token {
			http.Error(w, "not authorized", 401)
			return
		}
		conn, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer conn.CloseNow()
		ctx, cancel := context.WithTimeout(r.Context(), 6*time.Second)
		defer cancel()
		read := func(kind string) object {
			var m object
			typ, raw, err := conn.Read(ctx)
			if err != nil || typ != websocket.MessageText || json.Unmarshal(raw, &m) != nil || m["type"] != kind {
				t.Errorf("expected %s: %v", kind, err)
				return object{}
			}
			check("rio", m)
			return m
		}
		send := func(m object) {
			check("publisher", m)
			if err := wsjson.Write(ctx, conn, m); err != nil {
				t.Error(err)
			}
		}
		if open := read("open"); open["session_id"] != sid || open["version"] != float64(3) {
			t.Error("wrong publisher open")
			return
		}
		send(object{"type": "offer", "sdp": sdp})
		if read("answer")["sdp"] != sdp {
			return
		}
		if mode == "binary-ready" {
			// This would be valid signaling in a text message.
			if err := conn.Write(ctx, websocket.MessageBinary, []byte(`{"type":"ready"}`)); err != nil {
				t.Error(err)
			}
			if _, _, err := conn.Read(ctx); err == nil || ctx.Err() != nil {
				t.Error("publisher not fenced")
			}
			return
		}
		send(object{"type": "ready"})
		if persistent {
			for _, state := range []string{"idle", "listening", "thinking"} {
				if read("state")["state"] != state {
					t.Error("wrong state")
					return
				}
			}
		}
		readOutput := func(want []byte) object {
			start := read("context")
			if start["state"] != "speaking" {
				t.Error("expected speaking context")
				return nil
			}
			var pcm []byte
			for len(pcm) < len(want) {
				typ, raw, err := conn.Read(ctx)
				frame, decodeErr := voicepcm.Decode(raw)
				if err != nil || typ != websocket.MessageBinary || decodeErr != nil || frame.Kind != voicepcm.Output ||
					frame.OperationID != start["operation_id"] || float64(frame.StreamID) != start["output_id"] ||
					int(frame.StartSample) != len(pcm)/2 {
					t.Errorf("wrong binary PCM message: %v, %v", err, decodeErr)
					return nil
				}
				pcm = append(pcm, raw[len(raw)-2*len(frame.Samples):]...)
			}
			done := read("output_done")
			if !bytes.Equal(pcm, want) || done["operation_id"] != start["operation_id"] ||
				done["output_id"] != start["output_id"] || done["final_samples"] != float64(len(want)/2) {
				t.Error("wrong publisher bytes, identity or count")
			}
			return done
		}
		done := readOutput(output)
		received <- done
		progress := func(done object) {
			for _, kind := range []string{"playing", "drained"} {
				m := object{"type": kind, "output_id": done["output_id"], "operation_id": done["operation_id"]}
				if kind == "drained" {
					m["final_samples"] = done["final_samples"]
				}
				send(m)
			}
		}
		progress(done)
		if persistent && mode != "consecutive" {
			cancelFrame := read("cancel")
			if cancelFrame["operation_id"] != done["operation_id"] || cancelFrame["output_id"] != done["output_id"] {
				t.Error("wrong cancellation")
				return
			}
			select {
			case <-drop:
			case <-ctx.Done():
				return
			}
			progress(done)
			cancelFrame["type"] = "cancelled"
			send(cancelFrame)
		}
		if persistent {
			if mode == "consecutive" && read("state")["state"] != "idle" {
				t.Error("missing idle between responses")
			}
			read("state")
			read("state")
			if mode != "unconfirmed" {
				next := readOutput(testPCM(48, 9))
				if next["operation_id"] != done["operation_id"] || next["output_id"] == done["output_id"] {
					t.Error("response identity")
				}
				received <- next
				progress(done)
				if mode == "persistent" {
					send(object{"type": "cancelled", "operation_id": done["operation_id"], "output_id": done["output_id"]})
				}
				progress(next)
				// An immediate leave may discard a queued idle update or finish
				// an in-flight one. Both orders must retire the socket normally.
				var last object
				typ, raw, err := conn.Read(ctx)
				if err != nil {
					closed <- websocket.CloseStatus(err)
					return
				}
				if typ != websocket.MessageText || json.Unmarshal(raw, &last) != nil || last["type"] != "state" || last["state"] != "idle" {
					t.Error("unexpected last frame")
				}
			} else {
				if read("state")["state"] != "idle" {
					t.Error("missing idle")
				}
				close(idle)
			}
		}
		if mode == "lost" || mode == "lost-ptt" || mode == "malformed" {
			select {
			case <-drop:
				if mode == "malformed" {
					if err := conn.Write(ctx, websocket.MessageBinary, []byte{1}); err != nil {
						t.Error(err)
					}
					// Keep the publisher connected until Rio fences it.
					if _, _, err := conn.Read(ctx); err == nil || ctx.Err() != nil {
						t.Error("publisher not fenced")
					}
				}
			case <-ctx.Done():
			}
			return
		}
		_, _, err = conn.Read(ctx)
		closed <- websocket.CloseStatus(err)
	}))
	t.Cleanup(server.Close)
	f := newRealtimeFixtureWithConfig(t, func(l net.Listener) net.Listener { return &sharedFixtureListener{Listener: l} }, nil, func(cfg *serviceConfig) {

		cfg.character = &characterEndpoint{"wss" + strings.TrimPrefix(server.URL, "https") + characterPublisherPath, token, server.Client()}
	})
	join := func() (peer, object) {
		conn, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { conn.Close() })
		conn.SetDeadline(time.Now().Add(6 * time.Second))
		p := upgradePeer(t, conn)
		var reply object
		features := []string{voiceHandoffFeature, characterFeature}
		if persistent {
			features = append(features, persistentCharacter)
		}
		reply = socketHello(p, features...)
		if selected := reply["optional_features"].([]any); len(selected) != 2 || !slices.Contains(selected, any(feature)) {
			t.Fatal("missing negotiated feature")
		}
		p.read("status")
		p.read("conversation_snapshot")
		p.read("conversation_ready")
		return p, p.read(voiceStateType)
	}
	p, state := join()
	observer, _ := join()
	sub := object{"type": "character_subscribe", "session_id": sid, "conversation_id": state["conversation_id"], "voice_revision": state["voice_revision"]}
	observer.send(sub)
	observer.read("character_closed")
	p.send(sub)
	if p.read("character_offer")["sdp"] != sdp {
		t.Fatal("offer")
	}
	p.send(object{"type": "character_answer", "session_id": sid, "sdp": sdp})
	if mode == "binary-ready" {
		p.read("character_closed")
		return
	}
	p.read("character_ready")
	p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	p.reply(2)
	p.status(nil, false, false)
	p.send(object{"type": "start", "request_id": 3})
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	p.read("conversation_event")
	f.watch(f.peers)
	input := testPCM(17, 41)
	sendTurn(p, op, 4, 1, input)
	f.commit(input)
	f.provider(f.committed("pilot-1"))
	f.provider(responseCreated("r1", f.responseCreate()))
	p.reply(5)
	f.provider(assistantItem("r1", "assistant-r1"))
	f.provider(responsePCM("r1", output))
	p.status(op, false, true)
	var firstID any
	for i, count := range []float64{480, 201} {
		m := p.read("character_audio")
		if i == 0 {
			firstID = m["output_id"]
		}
		if m["session_id"] != sid || m["samples"] != count || m["pcm_base64"] != nil ||
			m["operation_id"] != op || m["output_id"] != firstID || m["start_sample"] != float64(i*480) {
			t.Fatal(m)
		}
	}
	f.provider(responsePartDone("r1"))
	f.provider(assistantTerminalText("r1", "Twelve thirty."))
	final := p.read("output_done")
	p.read("conversation_event")
	p.read("character_playing")
	p.read("character_drained")
	if m := <-received; m["transcript"] != "Twelve thirty." || m["final_samples"] != float64(681) ||
		m["operation_id"] != op || m["output_id"] != firstID || final["output_id"] != firstID {
		t.Fatal(m)
	}
	if mode != "complete" {
		if mode == "consecutive" {
			p.send(object{"type": "playback", "state": "complete", "operation_id": op, "output_id": firstID, "played_samples": 681})
			p.status(op, false, false)
			stopAndStart(p, op, 6, 2, object{"kind": "none"})
		} else {
			p.send(object{"type": "playback", "state": "playing", "operation_id": op, "output_id": final["output_id"], "played_samples": 240})
			p.status(op, false, true)
			if mode == "interrupt" || persistent {
				stopAndStart(p, op, 6, 2, estimatedStop(final["output_id"], 240))
			} else if mode == "leave" {
				p.send(object{"type": "character_leave", "session_id": sid})
			} else {
				close(drop)
			}
			if mode != "interrupt" && !persistent {
				p.read("character_closed")
			}
			p.status(op, false, false)
			if persistent {
				close(drop)
				if p.read("character_cancelled")["output_id"] != final["output_id"] {
					t.Fatal("wrong acknowledgement")
				}
				if mode == "persistent" {
					p.send(object{"type": "character_resumed", "output_id": final["output_id"], "session_id": sid})
				}
			}
			change := assertEdit(f, "conversation.item.truncate", "assistant-r1", 10)
			if mode == "lost-ptt" {
				// PTT was issued before the worker observed character_closed. Its
				// cursor is newer than the last report used for the pending edit.
				stopAndStart(p, op, 6, 2, estimatedStop(final["output_id"], 480))
				heartbeat(p)
			}
			f.provider(editACK(change, "history-1"))
			f.wsBarrier()
			if mode != "interrupt" && mode != "lost-ptt" && !persistent {
				stopAndStart(p, op, 6, 2, object{"kind": "none"})
			}
		}
		p.reply(6)
		p.status(op, true, false)
		if mode != "consecutive" {
			// The interrupted output may still have a playback report in flight.
			p.send(object{"type": "playback", "operation_id": op, "output_id": firstID, "state": "complete", "played_samples": 681})
			heartbeat(p)
		}
		pcm := testPCM(30, 7)
		sendInputFrame(p, op, 2, 0, pcm)
		endInput(p, op, 7, 2, len(pcm)/2)
		f.provider(responseCreated("r2", f.create(pcm)))
		p.reply(7)
		f.provider(assistantItem("r2", "assistant-r2"))
		original := testPCM(48, 9)
		f.provider(responsePCM("r2", original))
		p.status(op, false, true)
		if mode == "persistent" || mode == "consecutive" {
			second := p.read("character_audio")
			if mode == "persistent" {
				p.send(object{"type": "playback", "operation_id": op, "output_id": firstID, "state": "complete", "played_samples": 681})
				heartbeat(p)
			}
			if second["session_id"] != sid || second["samples"] != float64(48) || second["operation_id"] != op ||
				second["start_sample"] != float64(0) || second["pcm_base64"] != nil || second["output_id"] == firstID {
				t.Fatal(second)
			}
			f.provider(responsePartDone("r2"))
			f.provider(assistantTerminalText("r2", "Second."))
			p.read("output_done")
			p.read("conversation_event")
			p.read("character_playing")
			p.read("character_drained")
			if next := <-received; next["output_id"] != second["output_id"] {
				t.Fatal("wrong second publisher output")
			}
			p.send(object{"type": "playback", "operation_id": op, "output_id": second["output_id"], "state": "complete", "played_samples": 48})
			p.status(op, false, false)
			// Leave immediately, racing the last state frame.
			p.send(object{"type": "character_leave", "session_id": sid})
			p.read("character_closed")
			select {
			case code := <-closed:
				if code != websocket.StatusNormalClosure {
					t.Fatalf("close status %v", code)
				}
			case <-time.After(2 * time.Second):
				t.Fatal("publisher still connected")
			}
			return
		}
		fallback := p.read("output_audio")
		pcm, err := binary.Append(nil, binary.LittleEndian, fallback["samples"])
		if fallback["output_id"] == final["output_id"] || err != nil || !bytes.Equal(pcm, original) {
			t.Fatal("wrong fallback")
		}
		{
			// A subscription arriving after the first frame cannot take
			// over this response. Its next provider chunk stays on Voice.
			p.send(sub)
			p.read("character_closed")
			f.provider(responsePCM("r2", original))
			next := p.read("output_audio")
			if next["output_id"] != fallback["output_id"] || next["start_sample"] != float64(48) {
				t.Fatal(next)
			}
		}
		f.provider(responsePartDone("r2"))
		f.provider(assistantTerminalText("r2", "Voice only."))
		done := p.read("output_done")
		p.read("conversation_event")
		p.send(object{"type": "playback", "operation_id": op, "output_id": fallback["output_id"], "state": "complete", "played_samples": done["final_samples"]})
		p.status(op, false, false)
		if persistent {
			select {
			case <-idle:
			case <-time.After(2 * time.Second):
				t.Fatal("missing idle after fallback")
			}
		}
		return
	}
	p.send(object{"type": "playback", "state": "complete", "operation_id": op, "output_id": final["output_id"], "played_samples": 681})
	p.status(op, false, false)
}

func TestCharacterStrictSignals(t *testing.T) {
	const frame = `{"type":"character_leave","session_id":"123456789abcdef0123456789abcdef0"}`
	var policy relayPayloadPolicy
	for _, line := range []string{frame, strings.Replace(frame, "leave", "answer", 1), strings.Replace(frame, "{", `{"session_id":"bad",`, 1)} {
		for _, shared := range []bool{false, true} {
			if _, err := policy.decodeShared([]byte(line), shared); (err == nil) != (shared && line == frame) {
				t.Fatal(line, shared, err)
			}
		}
	}
}
