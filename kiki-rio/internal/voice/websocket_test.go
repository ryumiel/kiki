package voice

import (
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/ryumiel/kiki/kiki-rio/voicepcm"
)

func socketService(t *testing.T, cfg serviceConfig) net.Listener {
	t.Helper()
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}

	t.Cleanup(startTestVoice(t, t.Context(), func(ctx context.Context) error { return serveTestVoice(ctx, ln, cfg) }))
	return ln
}

// Unit tests observe delivery claims before transport framing.
func recordControl(w io.Writer, m object) error {
	raw, err := json.Marshal(m)
	if err != nil {
		return err
	}
	_, err = w.Write(raw)
	return err
}
func recordPCM(w io.Writer, a *deliveryPCM, offset int, pcm []byte) error {
	return recordControl(w, object{"type": "output_audio", "operation_id": a.operation, "output_id": a.output, "start_sample": offset, "samples": len(pcm) / 2})
}
func (c *memoryTranscriptConn) writeText(m object, _ time.Duration) error { return recordControl(c, m) }
func (c *memoryTranscriptConn) writePCM(a *deliveryPCM, offset int, pcm []byte) error {
	return recordPCM(c, a, offset, pcm)
}
func (c *savedProgramWriterConn) writeText(m object, _ time.Duration) error {
	return recordControl(c, m)
}
func (c *savedProgramWriterConn) writePCM(a *deliveryPCM, offset int, pcm []byte) error {
	return recordPCM(c, a, offset, pcm)
}
func (c unauthorizedActivityPCMConn) writeText(m object, _ time.Duration) error {
	return recordControl(c, m)
}
func (c unauthorizedActivityPCMConn) writePCM(a *deliveryPCM, offset int, pcm []byte) error {
	return recordPCM(c, a, offset, pcm)
}

func deliveryPeer(t *testing.T, p *voiceAttachment, client net.Conn) peer {
	t.Helper()
	p.socket = &voiceSocket{Conn: p.conn}
	done := make(chan error, 1)
	go func() { done <- p.socket.upgrade() }()
	peer := upgradePeer(t, client)
	if err := <-done; err != nil {
		t.Fatal(err)
	}
	return peer
}

type socketPeer struct {
	net.Conn
	ws      *websocket.Conn
	ctx     context.Context
	observe func([]byte)
}

func dialSocket(t *testing.T, ln net.Listener) peer {
	t.Helper()
	conn, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	return upgradePeer(t, conn)
}

func upgradePeer(t *testing.T, conn net.Conn) peer {
	t.Helper()
	t.Cleanup(func() { conn.Close() })
	s, err := dialVoicePeer(t.Context(), conn)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { s.ws.CloseNow() })
	return peer{t: t, c: s}
}

func dialVoicePeer(ctx context.Context, conn net.Conn) (*socketPeer, error) {
	client := &http.Client{Transport: &http.Transport{DialContext: func(context.Context, string, string) (net.Conn, error) { return conn, nil }}}
	addr := conn.RemoteAddr().String()
	if addr == "pipe" {
		addr = "127.0.0.1:7202"
	}
	ws, _, err := websocket.Dial(ctx, "ws://"+addr+"/voice", &websocket.DialOptions{HTTPClient: client})
	if err != nil {
		return nil, err
	}
	ws.SetReadLimit(maxLine)
	return &socketPeer{Conn: conn, ws: ws, ctx: ctx}, nil
}

func (s *socketPeer) control(m object) error {
	raw, err := json.Marshal(m)
	if err != nil {
		return err
	}
	return s.ws.Write(s.ctx, websocket.MessageText, raw)
}

func (s *socketPeer) nextMessage() ([]byte, error) {
	typ, raw, err := s.ws.Read(s.ctx)
	if err != nil {
		if errors.Is(err, io.EOF) || websocket.CloseStatus(err) != -1 {
			return nil, io.EOF
		}
		return nil, err
	}
	if typ == websocket.MessageBinary {
		frame, err := voicepcm.Decode(raw)
		if err != nil || frame.Kind != voicepcm.Output {
			return nil, errWire
		}
		return json.Marshal(object{"type": "output_audio", "operation_id": frame.OperationID, "output_id": frame.StreamID, "start_sample": frame.StartSample, "sample_count": len(frame.Samples)})
	}
	if s.observe != nil {
		s.observe(raw)
	}
	return raw, nil
}

func (p peer) readRaw() ([]byte, error) {
	return p.c.(*socketPeer).nextMessage()
}

func socketHello(p peer, features ...string) object {
	p.t.Helper()
	m := object{"type": "hello", "version": 4, "request_id": 1}
	if features != nil {
		m["optional_features"] = features
	}
	p.send(m)
	h := p.read("hello_reply")
	if h["request_id"] != float64(1) || h["version"] != float64(4) || h["result"] != "ok" {
		p.t.Fatal(h)
	}
	return h
}

func v4Peer(t *testing.T, ln net.Listener) peer {
	t.Helper()
	p := dialSocket(t, ln)
	socketHello(p)
	return p
}

func (s *socketPeer) text(t *testing.T, raw []byte) {
	t.Helper()
	if err := s.ws.Write(s.ctx, websocket.MessageText, raw); err != nil {
		t.Fatal(err)
	}
}

func (s *socketPeer) input(t *testing.T, op string, id, offset int, pcm []byte) {
	t.Helper()
	if err := s.sendPCM(op, id, offset, pcm); err != nil {
		t.Fatal(err)
	}
}

func (s *socketPeer) sendPCM(op string, id, offset int, pcm []byte) error {
	frame := voicepcm.Frame{Kind: voicepcm.Input, OperationID: op, StreamID: uint32(id), StartSample: uint32(offset), Samples: make([]int16, len(pcm)/2)}
	for i := range frame.Samples {
		frame.Samples[i] = int16(binary.LittleEndian.Uint16(pcm[2*i:]))
	}
	raw, err := frame.Encode()
	if err != nil {
		return err
	}
	return s.ws.Write(s.ctx, websocket.MessageBinary, raw)
}

func (s *socketPeer) read(t *testing.T, kind string) object {
	t.Helper()
	typ, raw, err := s.ws.Read(s.ctx)
	if err != nil {
		t.Fatal(err)
	}
	if kind == "output_audio" {
		frame, err := voicepcm.Decode(raw)
		if typ != websocket.MessageBinary || err != nil || frame.Kind != voicepcm.Output {
			t.Fatalf("expected binary output: %v", err)
		}
		return object{"operation_id": frame.OperationID, "output_id": float64(frame.StreamID), "start_sample": float64(frame.StartSample), "samples": frame.Samples}
	}
	var m object
	if s.observe != nil {
		s.observe(raw)
	}
	if typ != websocket.MessageText || bytes.HasSuffix(raw, []byte("\n")) || json.Unmarshal(raw, &m) != nil || m["type"] != kind {
		t.Fatalf("expected text %s, got %s", kind, raw)
	}
	return m
}

func TestVoiceSocketRoundTripAndReconnect(t *testing.T) {
	input := testPCM(481, 9)
	commits := make(chan []byte, 2)
	cfg := Deterministic(func(ctx context.Context, pcm []byte) ([]byte, error) {
		commits <- bytes.Clone(pcm)
		return DeterministicReply(ctx, pcm)
	}, nil).config
	retired := make(chan struct{}, 2)
	cfg.writerSettled = func(net.Conn) { retired <- struct{}{} }
	ln := socketService(t, cfg)
	p := v4Peer(t, ln)
	op := beginOperation(p)
	sendTurn(p, op, 4, 1, input)
	p.reply(5)
	p.status(op, false, true)
	if !bytes.Equal(awaitTestValue(t, p.c.(*socketPeer).ctx, commits), input) {
		t.Fatal("input changed")
	}
	first, last := p.read("output_audio"), p.read("output_audio")
	id := first["output_id"]
	if first["operation_id"] != op || last["operation_id"] != op || id != last["output_id"] || first["start_sample"] != float64(0) || last["start_sample"] != float64(480) {
		t.Fatal(first, last)
	}
	samples := append(first["samples"].([]int16), last["samples"].([]int16)...)
	want, _ := DeterministicReply(t.Context(), nil)
	got, _ := binary.Append(nil, binary.LittleEndian, samples)
	if !bytes.Equal(got, want) {
		t.Fatal("output changed")
	}
	if done := p.read("output_done"); done["final_samples"] != float64(481) || done["output_id"] != id {
		t.Fatal(done)
	}
	p.send(object{"type": "playback", "operation_id": op, "output_id": id, "played_samples": 481, "state": "complete"})
	p.status(op, false, false)
	requestTurn(p, op, 6, 2, false)
	sendInputFrame(p, op, 2, 0, input[:4])
	heartbeat(p)
	p.c.Close()
	awaitTestValue(t, p.c.(*socketPeer).ctx, retired)
	next := v4Peer(t, ln)
	status := next.read("status")
	if status["operation_id"] != op || status["input_active"] != false || status["next_utterance_id"] != float64(3) {
		t.Fatal(status)
	}
	heartbeat(next)
	if len(commits) != 0 {
		t.Fatal("replayed abandoned input")
	}
}

func TestVoiceSocketRejectText(t *testing.T) {
	const hello = `{"type":"hello","request_id":1,"version":4}`
	for _, tc := range []struct {
		name, raw string
		code      websocket.StatusCode
	}{
		{"version", `{"type":"hello","request_id":1,"version":3}`, 1002},
		{"duplicate", `{"type":"hello","request_id":1,"request_id":1,"version":4}`, 1002},
		{"features", `{"type":"hello","request_id":1,"version":4,"optional_features":[]}`, 1002},
		{"array", "[" + hello + "]", 1002}, {"concatenated", hello + hello, 1002}, {"utf8", "\xff", 1007},
		{"large", hello + strings.Repeat(" ", maxLine-len(hello)+1), 1009},
	} {
		t.Run(tc.name, func(t *testing.T) {
			p := dialSocket(t, socketService(t, Deterministic(DeterministicReply, nil).config))
			s := p.c.(*socketPeer)
			s.text(t, []byte(tc.raw))
			if _, _, err := s.ws.Read(s.ctx); websocket.CloseStatus(err) != tc.code {
				t.Fatal(err)
			}
		})
	}
}

func TestVoiceSocketExactCounts(t *testing.T) {
	for raw, want := range map[string]bool{
		`{"request_id":0.22e2,"version":4.0}`:                                      true,
		`{"final_samples":0,"interruption":{"output_id":1,"played_samples":-0.0}}`: true,
		`{"final_samples":1e-999}`:                                                 false,
		`{"utterance_id":1.00000000000000001}`:                                     false,
		`{"interruption":{"played_samples":1.00000000000000001}}`:                  false,
	} {
		if exactVoiceNumbers("playback", []byte(raw)) != want {
			t.Fatal(raw)
		}
	}
}

func TestVoiceSocketRoutingAndTaskNumbers(t *testing.T) {
	for _, tc := range []struct {
		kind, raw string
		want      bool
	}{
		{"utterance_start", `{"context":{"radio_index":9007199254740990}}`, true},
		{"utterance_start", `{"context":{"radio_index":9007199254740990.1}}`, false},
		{"utterance_start", `{"context":{"radio_index":0.00000000000000001}}`, false},
		{privateTaskRequest, `{"sequence":1e0,"deadline_ms":60000}`, true},
		{privateTaskRequest, `{"sequence":1.00000000000000001}`, false},
		{privateTaskRequest, `{"sequence":1,"deadline_ms":60000.0000000001}`, false},
		{coreRelayNotice, `{"sequence":"1"}`, true},
		{worldDelta, `{"version":9007199254740991,"base":4294967296,"rows":[["key",null,0.1,9007199254740991,"s",false]]}`, true},
		{worldSnapshot, `{"version":1,"rows":[["key",null,0.1,2.00000000000000001,"s",false]]}`, false},
	} {
		if exactVoiceNumbers(tc.kind, []byte(tc.raw)) != tc.want {
			t.Fatal(tc.raw)
		}
	}
}

func TestVoiceSocketRejectRoundedControlBeforeDispatch(t *testing.T) {
	for _, kind := range []string{"utterance_start", privateTaskRequest} {
		t.Run(kind, func(t *testing.T) {
			f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener { return &sharedFixtureListener{Listener: ln} }, nil, nil)
			p := v4Peer(t, f.ln)
			p.status(nil, false, false)
			snapshot := p.read("conversation_snapshot")
			expectSharedFrame(p, "conversation_ready", snapshot, "0")
			m := object{"type": kind, "request_id": 2, "conversation_id": snapshot["conversation_id"], "sequence": json.Number("1.00000000000000001"), "op": "cancel"}
			if kind == "utterance_start" {
				routing := radioInput()
				routing["radio_index"] = json.Number("1.00000000000000001")
				m = object{"type": kind, "request_id": 2, "operation_id": newConversationID(), "utterance_id": 1, "interruption": noStopReport(), "context": routing}
			}
			p.send(m)
			s := p.c.(*socketPeer)
			if _, _, err := s.ws.Read(s.ctx); websocket.CloseStatus(err) != 1002 {
				t.Fatal(err)
			}
		})
	}
}

func TestVoiceSocketExactHelloNumbers(t *testing.T) {
	for _, shared := range []bool{false, true} {
		for _, raw := range []string{
			`{"type":"hello","request_id":1.00000000000000001,"version":4}`,
			`{"type":"hello","request_id":1,"version":4.00000000000000001}`,
			`{"type":"hello","request_id":1.00000000000000001,"version":3}`,
		} {
			t.Run(fmt.Sprintf("shared=%t/%s", shared, raw), func(t *testing.T) {
				f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
					if shared {
						return &sharedFixtureListener{Listener: ln}
					}
					return ln
				}, nil, nil)
				s := dialSocket(t, f.ln).c.(*socketPeer)
				s.text(t, []byte(raw))
				if _, _, err := s.ws.Read(s.ctx); websocket.CloseStatus(err) != 1002 {
					t.Fatal(err)
				}
			})
		}
	}
}

func TestVoiceSocketUpgradeBoundary(t *testing.T) {
	for _, header := range []string{"raw", "Origin: https://example.com", "Sec-WebSocket-Extensions: permessage-deflate", "Sec-WebSocket-Protocol: voice"} {
		t.Run(header, func(t *testing.T) {
			ln := socketService(t, Deterministic(DeterministicReply, nil).config)
			c, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second)
			if err != nil {
				t.Fatal(err)
			}
			defer c.Close()
			c.SetDeadline(time.Now().Add(time.Second))
			raw := fmt.Sprintf("GET /voice HTTP/1.1\r\nHost: %s\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n%s\r\n\r\n", ln.Addr(), header)
			if header == "raw" {
				raw = `{"type":"hello","request_id":1,"version":3}` + "\n"
			}
			if _, err = io.WriteString(c, raw); err != nil {
				t.Fatal(err)
			}
			expectFrontendClosed(t, c)
		})
	}
}

func TestVoiceSocketMessageBounds(t *testing.T) {
	p := dialSocket(t, socketService(t, Deterministic(DeterministicReply, nil).config))
	s := p.c.(*socketPeer)
	const hello = `{"type":"hello","request_id":1,"version":4`
	w, err := s.ws.Writer(s.ctx, websocket.MessageText)
	if err != nil {
		t.Fatal(err)
	}
	for _, part := range []string{hello, strings.Repeat(" ", maxLine-len(hello)-1), "}"} {
		if _, err := io.WriteString(w, part); err != nil {
			t.Fatal(err)
		}
	}
	if err := w.Close(); err != nil {
		t.Fatal(err)
	}
	p.read("hello_reply")
	op := beginOperation(p)
	requestTurn(p, op, 4, 1, false)
	chunk := testPCM(maxFrame, 9)
	for n := 0; n < maxUtterance; n += maxFrame {
		sendInputFrame(p, op, 1, n, chunk)
	}
	heartbeat(p)
	sendInputFrame(p, op, 1, maxUtterance, chunk[:2])
	if m := p.read("input_aborted"); m["reason"] != "invalid_input" {
		t.Fatal(m)
	}
	p.status(op, false, false)
	endInput(p, op, 5, 1, maxUtterance)
	expectInputReply(p, 5, "stale")
}

func TestVoiceSocketHistoryBytes(t *testing.T) {
	history := sharedConversation{}
	history.Open()
	payload := object{"text": "한"}
	frame := sharedEvent{id: history.ID(), seq: 1, payload: payload}
	raw, _ := json.Marshal(frame.wire("conversation_history"))
	payload["text"] = "한" + strings.Repeat(" ", maxLine-len(raw))
	if _, ok := history.append(payload, nil, 0); !ok || history.Bytes() != maxLine {
		t.Fatal("exact-size UTF-8 payload should fit without LF")
	}
}

func TestVoiceSocketCombinedAvailabilityLimit(t *testing.T) {
	for _, tc := range []struct {
		size int
		want string
	}{
		{maxLine, "ok"}, {maxLine + 1, "invalid"},
	} {
		s := &voiceService{peers: make(map[*voiceAttachment]struct{})}
		s.shared.Open()
		var reply object
		provider := func() *voiceAttachment {
			p := &voiceAttachment{
				attachment: &attachment{hello: true, send: func(m object) error {
					if m["type"] == "capability_publish_reply" {
						reply = m
					}
					return nil
				}},
				capabilityNegotiated: true, capabilityProvider: newConversationID(),
				capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})},
			}
			s.peers[p] = struct{}{}
			return p
		}
		// Pad an existing provider so that the combined availability frame,
		// rather than the incoming clock publication, hits the wire limit.
		other, publisher := provider(), provider()
		padding := object{"id": "fixture", "description": "한"}
		other.publication = &capabilityPublication{peer: other, descriptors: []object{padding}}
		clock := object{"id": deviceClockCapability, "readOnly": true, "tool": deviceClockTool}
		next := &capabilityPublication{peer: publisher, descriptors: []object{clock}}
		raw, err := json.Marshal(s.capabilityAvailability(publisher, next, true, true))
		if err != nil {
			t.Fatal(err)
		}
		padding["description"] = "한" + strings.Repeat(" ", tc.size-len(raw))
		request, err := json.Marshal(object{"type": capabilityPublish, "request_id": 1, "context": object{}, "capabilities": []any{clock}})
		if err != nil {
			t.Fatal(err)
		}
		cmd, err := decodeShared(request, true)
		if err != nil {
			t.Fatal(err)
		}
		if err := s.publishCapabilities(publisher, cmd); err != nil || reply["result"] != tc.want {
			t.Fatalf("size=%d: %v %v", tc.size, reply, err)
		}
	}
}

func TestVoiceSocketReconnectRetiresOperationBeforeHello(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 6*time.Second)
	defer cancel()
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	provider := Deterministic(DeterministicReply, nil)

	tr, err := provider.Transport(ctx, ln)
	if err != nil {
		t.Fatal(err)
	}
	workers := tr.Start(ctx)
	defer func() { cancel(); tr.Stop(); workers.Wait() }()
	step := func() any {
		t.Helper()
		event, err := tr.Next()
		if err != nil || event == nil {
			t.Fatal("missing transport event", err)
		}
		tr.Dispatch(event)
		return event
	}
	// A shared activity owner retires the previous operation after TCP
	// accept but before the reconnecting media client sends its HTTP GET.
	opCtx, stop := context.WithCancel(ctx)
	defer stop()
	tr.state = conversation{id: newConversationID(), nextInput: 3}
	tr.operation = &voiceOperation{state: tr.state, ctx: opCtx, cancel: stop, provider: provider.config.immediate}
	conn, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	step()
	tr.retireActivityVoice()
	if event := step(); tr.current == nil || len(tr.fences) != 0 {
		t.Fatalf("expected retirement fence, got %T", event)
	}
	p := upgradePeer(t, conn)
	if err := tr.current.status("operation_ended"); err != nil {
		t.Fatal(err)
	}
	p.send(object{"type": "hello", "version": 4, "request_id": 1})
	step()
	if m := p.read("hello_reply"); m["result"] != "ok" {
		t.Fatal(m)
	}
	if m := p.read("status"); m["reason"] != "connected" || m["operation_id"] != nil {
		t.Fatal(m)
	}
}

func TestVoiceSocketManagedStop(t *testing.T) {
	for _, stopFirst := range []bool{false, true} {
		t.Run(map[bool]string{true: "stop wins", false: "hello wins"}[stopFirst], func(t *testing.T) {
			var mu sync.Mutex
			ready := true
			entered, retired := make(chan struct{}), make(chan struct{})
			var joined, started atomic.Int32
			cfg := Deterministic(DeterministicReply, &Lifecycle{Admit: func(conn net.Conn, reply func() error) (func(), error) {
				close(entered)
				mu.Lock()
				defer mu.Unlock()
				if !ready {
					return nil, net.ErrClosed
				}
				if err := reply(); err != nil {
					return nil, err
				}
				joined.Add(1)
				return func() { joined.Add(-1) }, nil
			}}).config
			cfg.afterVoiceCommand = func(c command) {
				if c.kind == "start" {
					started.Add(1)
				}
			}
			cfg.writerSettled = func(net.Conn) { close(retired) }
			p := dialSocket(t, socketService(t, cfg))
			s := p.c.(*socketPeer)
			if stopFirst {
				mu.Lock()
				release := sync.OnceFunc(mu.Unlock)
				defer release()
				p.send(object{"type": "hello", "request_id": 1, "version": 4})
				waitSignal(t, s.ctx, entered)
				p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
				p.send(object{"type": "start", "request_id": 3})
				ready = false
				release()
				_, _, err := s.ws.Read(s.ctx)
				if err == nil || s.ctx.Err() != nil {
					t.Fatal("Stop allowed a reply or failed to close", err)
				}
			} else {
				socketHello(p)
				p.status(nil, false, false)
				mu.Lock()
				ready = false
				mu.Unlock()
				if joined.Load() != 1 {
					t.Fatal("missing managed membership")
				}
				p.c.Close()
			}
			waitSignal(t, s.ctx, retired)
			if joined.Load() != 0 || started.Load() != 0 {
				t.Fatal("unexpected operation or retained membership")
			}
		})
	}
}

func TestVoiceSocketSupervised(t *testing.T) {
	for name, route := range map[string]func(context.Context) context.Context{"frontend": WithSupervisedFrontend, "relay": WithSupervisedRelay} {
		t.Run(name, func(t *testing.T) {
			reader, pipe := io.Pipe()
			defer reader.Close()
			defer pipe.Close()
			var attempts atomic.Int32
			ctx, retire := WithFrontendLifetime(route(t.Context()), reader, func(conn net.Conn) bool { return attempts.Add(1) > 1 })
			defer retire()
			cfg := Deterministic(DeterministicReply, nil).config

			ln, err := net.Listen("tcp4", "127.0.0.1:0")
			if err != nil {
				t.Fatal(err)
			}
			t.Cleanup(startTestVoice(t, ctx, func(ctx context.Context) error { return serveTestVoice(ctx, ln, cfg) }))
			denied, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second)
			if err != nil {
				t.Fatal(err)
			}
			defer denied.Close()
			expectFrontendClosed(t, denied)
			wrong := dialSocket(t, ln)
			wrong.send(object{"type": "hello", "request_id": 7, "version": 3})
			if m := wrong.read("hello_reply"); m["request_id"] != float64(7) || m["version"] != float64(4) || m["reason"] != "unsupported_version" {
				t.Fatal(m)
			}
			s := wrong.c.(*socketPeer)
			if _, _, err = s.ws.Read(s.ctx); websocket.CloseStatus(err) != 1002 {
				t.Fatal(err)
			}
			p := v4Peer(t, ln)
			p.status(nil, false, false)
			snapshot := p.read("conversation_snapshot")
			expectSharedFrame(p, "conversation_ready", snapshot, "0")
			pipe.Close()
			s = p.c.(*socketPeer)
			if _, _, err = s.ws.Read(s.ctx); err == nil || s.ctx.Err() != nil {
				t.Fatal("launcher retirement did not close peer")
			}
		})
	}
}

func TestVoiceSocketInputChecks(t *testing.T) {
	for _, kind := range []string{"duplicate", "gap", "final count", "stale operation", "wrong stream", "wrong direction", "JSON audio", "too large"} {
		t.Run(kind, func(t *testing.T) {
			f := newRealtimeFixtureWithConfig(t, nil, nil, nil)
			p := v4Peer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			requestTurn(p, op, 4, 1, false)
			pcm := testPCM(12, 5)
			sendInputFrame(p, op, 1, 0, pcm)
			f.wsCommand("input_audio_buffer.append")
			s := p.c.(*socketPeer)
			var code websocket.StatusCode
			switch kind {
			case "duplicate", "gap", "final count":
				if kind == "final count" {
					endInput(p, op, 5, 1, 11)
					expectInputReply(p, 5, "invalid")
				} else {
					sendInputFrame(p, op, 1, map[string]int{"gap": 13, "duplicate": 0}[kind], pcm)
					p.read("input_aborted")
				}
				p.status(op, false, false)
				f.wsCommand("input_audio_buffer.clear")
				requestTurn(p, op, 6, 2, true)
				f.provider(f.cleared())
				f.wsBarrier()
				sendTurn(p, op, 7, 2, pcm)
				f.create(pcm)
				p.reply(8)
				return
			case "stale operation":
				sendInputFrame(p, newConversationID(), 1, 12, pcm)
			case "wrong stream":
				sendInputFrame(p, op, 2, 12, pcm)
			case "JSON audio":
				code = 1002
				p.send(object{"type": "input_audio", "operation_id": op, "utterance_id": 1, "start_sample": 12, "pcm_base64": "AAA="})
			case "wrong direction", "too large":
				code = 1002
				raw, err := (voicepcm.Frame{Kind: voicepcm.Output, OperationID: op.(string), StreamID: 1, Samples: []int16{1}}).Encode()
				if err != nil {
					t.Fatal(err)
				}
				if kind == "too large" {
					raw = make([]byte, 987)
					code = 1009
				}
				if err = s.ws.Write(s.ctx, websocket.MessageBinary, raw); err != nil {
					t.Fatal(err)
				}
			}
			if _, _, err := s.ws.Read(s.ctx); err == nil || s.ctx.Err() != nil || code != 0 && websocket.CloseStatus(err) != code {
				t.Fatalf("expected rejection: %v", err)
			}
			f.wsCommand("input_audio_buffer.clear")
		})
	}
}

func TestVoiceSocketDeleteCorrection(t *testing.T) {
	for _, mode := range []string{"confirmed", "unconfirmed", "closed"} {
		t.Run(mode, func(t *testing.T) {
			clock := newInterruptionClock()
			ping := make(chan struct{}, 1)
			f := newRealtimeTransportFixture(t, nil, nil, func(c *serviceConfig) { clock.configure(c) }, realtimeTestTransport{
				onPing: func(context.Context, []byte) bool { ping <- struct{}{}; return mode != "closed" },
			})
			p := v4Peer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			startAnswer(f, p, op)
			earlier := sendAnswer(f, p, op, 24, true)
			p.send(object{"type": "playback", "operation_id": op, "output_id": earlier, "played_samples": 24, "state": "complete"})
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
			stopAndStart(p, op, 8, 3, object{"kind": "position_unavailable", "output_id": output})
			p.status(op, false, false)
			edit := assertEdit(f, "conversation.item.delete", "assistant-r2", 0)
			if mode == "confirmed" {
				f.provider(editACK(edit, "history-1"))
			} else {
				clock.expire(true)
				waitSignal(t, f.ctx, ping)
				if mode == "closed" {
					f.wire.CloseNow()
					expectInputReply(p, 8, "not_ready")
					if status := p.read("status"); status["operation_id"] != nil || status["reason"] != "provider_lost" {
						t.Fatal(status)
					}
					return
				}
			}
			assertSuccessor(f, p, op, 8, 3)
			f.noCreate()
		})
	}
}

func outputBytes(t *testing.T, m object) []byte {
	t.Helper()
	pcm, err := binary.Append(nil, binary.LittleEndian, m["samples"])
	if err != nil {
		t.Fatal(err)
	}
	return pcm
}

// Inspect complete unmasked server writes in the physical delivery gates.
func isOutputFrame(b []byte, id, offset int) bool {
	if len(b) < 2 || b[0] != 0x82 {
		return false
	}
	header := 2
	if b[1] == 126 {
		header = 4
	}
	if len(b) < header {
		return false
	}
	f, err := voicepcm.Decode(b[header:])
	return err == nil && f.Kind == voicepcm.Output && (id == 0 || int(f.StreamID) == id) && (offset < 0 || int(f.StartSample) == offset)
}
