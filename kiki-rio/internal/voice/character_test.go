package voice

import (
	"bufio"
	"bytes"
	"context"
	"encoding/base64"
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
)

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
		endpoint := characterEndpoint{"wss" + strings.TrimPrefix(server.URL, "https"), strings.Repeat("x", 32), server.Client()}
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

func TestCharacterOwnerOutput(t *testing.T) {
	for _, mode := range []string{"complete", "leave", "lost", "lost-ptt", "malformed", "interrupt", "persistent", "unconfirmed"} {
		t.Run(mode, func(t *testing.T) { characterOwnerOutput(t, mode, false) })
	}
}
func TestVoiceSocketCharacter(t *testing.T) {
	for _, mode := range []string{"complete", "persistent", "interrupt"} {
		t.Run(mode, func(t *testing.T) { characterOwnerOutput(t, mode, true) })
	}
}

func characterOwnerOutput(t *testing.T, mode string, socket bool) {
	const sid = "123456789abcdef0123456789abcdef0"
	const sdp = "v=0\r\na=candidate:1 1 udp 123 127.0.0.1 1 typ host\r\n"
	output := testPCM(681, 37)
	token := strings.Repeat("x", 32)
	persistent := mode == "persistent" || mode == "unconfirmed"
	feature, path, file := characterFeature, "", "character-av-v1.json"
	if persistent {
		feature, path, file = persistentCharacter, "/"+persistentCharacter, "character-av-v2.json"
	}
	data, err := os.ReadFile("../../../contracts/" + file)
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
		if r.Header.Get("Authorization") != "Bearer "+token {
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
			if err := wsjson.Read(ctx, conn, &m); err != nil || m["type"] != kind {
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
		if read("open")["session_id"] != sid {
			return
		}
		send(object{"type": "offer", "sdp": sdp})
		if read("answer")["sdp"] != sdp {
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
		contextFrame := read("context")
		if contextFrame["state"] != "speaking" {
			return
		}
		var pcm []byte
		for range 2 {
			audio := read("output_audio")
			if audio["start_sample"] != float64(len(pcm)/2) {
				t.Error("offset")
				return
			}
			b, _ := base64.StdEncoding.DecodeString(audio["pcm_base64"].(string))
			pcm = append(pcm, b...)
		}
		if !bytes.Equal(pcm, output) {
			t.Error("PCM changed")
			return
		}
		done := read("output_done")
		received <- done
		progress := func(done object) {
			for _, kind := range []string{"playing", "drained"} {
				m := object{"type": kind, "output_id": done["output_id"]}
				if persistent {
					m["operation_id"] = done["operation_id"]
				}
				if kind == "drained" {
					m["final_samples"] = done["final_samples"]
				}
				send(m)
			}
		}
		progress(done)
		if persistent {
			cancelFrame := read("cancel")
			if cancelFrame["operation_id"] != contextFrame["operation_id"] || cancelFrame["output_id"] != contextFrame["output_id"] {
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
			read("state")
			read("state")
			if mode == "persistent" {
				next := read("context")
				frame := read("output_audio")
				if next["operation_id"] != done["operation_id"] || next["output_id"] == done["output_id"] || frame["start_sample"] != float64(0) {
					t.Error("response identity")
				}
				progress(read("output_done"))
			}
			if mode == "persistent" {
				// An immediate leave may discard a queued idle update or finish
				// an in-flight one. Both orders must retire the socket normally.
				var last object
				if err := wsjson.Read(ctx, conn, &last); err != nil {
					closed <- websocket.CloseStatus(err)
					return
				}
				if last["type"] != "state" || last["state"] != "idle" {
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
		if socket {
			useVoiceSocket(cfg)
		}
		cfg.character = &characterEndpoint{"wss" + strings.TrimPrefix(server.URL, "https") + path, token, server.Client()}
	})
	join := func() (peer, object) {
		conn, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { conn.Close() })
		conn.SetDeadline(time.Now().Add(6 * time.Second))
		p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
		var reply object
		if socket {
			p = upgradePeer(t, conn)
			reply = socketHello(p, voiceHandoffFeature, feature)
		} else {
			p.send(object{"type": "hello", "request_id": 1, "version": 3, "optional_features": []string{voiceHandoffFeature, feature}})
			reply = p.read("hello_reply")
		}
		if len(reply["optional_features"].([]any)) != 2 {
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
	for _, count := range []float64{480, 201} {
		m := p.read("character_audio")
		if m["session_id"] != sid || m["samples"] != count || m["pcm_base64"] != nil {
			t.Fatal(m)
		}
	}
	f.provider(responsePartDone("r1"))
	f.provider(assistantTerminalText("r1", "Twelve thirty."))
	final := p.read("output_done")
	p.read("conversation_event")
	p.read("character_playing")
	p.read("character_drained")
	if m := <-received; m["transcript"] != "Twelve thirty." || m["final_samples"] != float64(681) {
		t.Fatal(m)
	}
	if mode != "complete" {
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
		p.reply(6)
		p.status(op, true, false)
		// A delayed report cannot complete or advance the replacement output.
		p.send(object{"type": "playback", "operation_id": op, "output_id": final["output_id"], "state": "complete", "played_samples": 681})
		heartbeat(p)
		pcm := testPCM(30, 7)
		sendInputFrame(p, op, 2, 0, pcm)
		endInput(p, op, 7, 2, len(pcm)/2)
		f.provider(responseCreated("r2", f.create(pcm)))
		p.reply(7)
		f.provider(assistantItem("r2", "assistant-r2"))
		original := testPCM(48, 9)
		f.provider(responsePCM("r2", original))
		p.status(op, false, true)
		if mode == "persistent" {
			second := p.read("character_audio")
			if second["session_id"] != sid || second["samples"] != float64(48) {
				t.Fatal(second)
			}
			f.provider(responsePartDone("r2"))
			f.provider(assistantTerminalText("r2", "Second."))
			p.read("output_done")
			p.read("conversation_event")
			p.read("character_playing")
			p.read("character_drained")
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
		same := fallback["pcm_base64"] == base64.StdEncoding.EncodeToString(original)
		if socket {
			pcm, err := binary.Append(nil, binary.LittleEndian, fallback["samples"])
			same = err == nil && bytes.Equal(pcm, original)
		}
		if fallback["output_id"] == final["output_id"] || !same {
			t.Fatal("wrong fallback")
		}
		if socket {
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
