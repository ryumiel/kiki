package voice

import (
	"bufio"
	"bytes"
	"context"
	"encoding/base64"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/coder/websocket/wsjson"
)

func TestCharacterOwnerOutput(t *testing.T) {
	const sid = "123456789abcdef0123456789abcdef0"
	const sdp = "v=0\r\na=candidate:1 1 udp 123 127.0.0.1 1 typ host\r\n"
	output := testPCM(681, 37)
	token := strings.Repeat("x", 32)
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
			return m
		}
		if read("open")["session_id"] != sid {
			return
		}
		wsjson.Write(ctx, conn, object{"type": "offer", "sdp": sdp})
		if read("answer")["sdp"] != sdp {
			return
		}
		wsjson.Write(ctx, conn, object{"type": "ready"})
		if read("context")["state"] != "speaking" {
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
		wsjson.Write(ctx, conn, object{"type": "playing", "output_id": done["output_id"]})
		wsjson.Write(ctx, conn, object{"type": "drained", "output_id": done["output_id"], "final_samples": done["final_samples"]})
		conn.Read(ctx)
	}))
	t.Cleanup(server.Close)
	f := newRealtimeFixtureWithConfig(t, func(l net.Listener) net.Listener { return &sharedFixtureListener{Listener: l} }, nil, func(cfg *serviceConfig) {
		cfg.character = &characterEndpoint{"wss" + strings.TrimPrefix(server.URL, "https"), token, server.Client()}
	})
	join := func() (peer, object) {
		conn, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { conn.Close() })
		conn.SetDeadline(time.Now().Add(6 * time.Second))
		p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
		p.send(object{"type": "hello", "request_id": 1, "version": 3, "optional_features": []string{voiceHandoffFeature, characterFeature}})
		if len(p.read("hello_reply")["optional_features"].([]any)) != 2 {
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
