package voice

import (
	"bufio"
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"io"
	"net"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
	"testing/synctest"
	"time"
)

type peer struct {
	t *testing.T
	c net.Conn
	r *bufio.Reader
}

type failingCloseListener struct {
	net.Listener
	listenerErr   error
	connectionErr error
}

func (l failingCloseListener) Accept() (net.Conn, error) {
	c, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	return failingCloseConn{Conn: c, failure: l.connectionErr}, nil
}

func (l failingCloseListener) Close() error {
	return errors.Join(l.Listener.Close(), l.listenerErr)
}

type failingCloseConn struct {
	net.Conn
	failure error
}

func (c failingCloseConn) Close() error {
	return errors.Join(c.Conn.Close(), c.failure)
}

func TestManagedVoicePropagatesShutdownFailures(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	listenerErr := errors.New("injected listener cleanup failure")
	connectionErr := errors.New("injected connection cleanup failure")
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	done := make(chan error, 1)
	go func() {
		done <- ServeManaged(ctx, failingCloseListener{ln, listenerErr, connectionErr}, DeterministicReply, Lifecycle{})
	}()
	conn, err := net.DialTimeout("tcp", ln.Addr().String(), 3*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if err := conn.SetDeadline(time.Now().Add(3 * time.Second)); err != nil {
		t.Fatal(err)
	}
	p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	p.send(object{"type": "hello", "request_id": 1, "version": 3})
	p.read("hello_reply")
	p.status(nil, false, false)
	cancel()
	select {
	case err := <-done:
		if !errors.Is(err, listenerErr) || !errors.Is(err, connectionErr) {
			t.Fatalf("shutdown lost a cleanup failure: %v", err)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("voice did not finish shutdown")
	}
}

func (p peer) send(m object) {
	m = scopedFixture(m)
	p.t.Helper()
	if socket, ok := p.c.(*socketPeer); ok {
		raw, err := json.Marshal(m)
		if err != nil {
			p.t.Fatal(err)
		}
		socket.text(p.t, raw)
		return
	}
	if err := encode(p.c, m); err != nil {
		p.t.Fatal(err)
	}
}
func (p peer) read(kind string) object {
	p.t.Helper()
	if socket, ok := p.c.(*socketPeer); ok {
		return socket.read(p.t, kind)
	}
	b, err := readLine(p.r)
	if err != nil {
		p.t.Fatal(err)
	}
	var m object
	if err = json.Unmarshal(b, &m); err != nil {
		p.t.Fatal(err)
	}
	if m["type"] != kind {
		p.t.Fatalf("expected %s, got %s", kind, b)
	}
	return m
}
func (p peer) reply(id int) object {
	p.t.Helper()
	m := p.read("reply")
	if m["request_id"] != float64(id) || m["result"] != "ok" {
		p.t.Fatalf("request %d: %v", id, m)
	}
	return m
}
func (p peer) status(op any, input, output bool) {
	p.t.Helper()
	m := p.read("status")
	if m["operation_id"] != op || m["input_active"] != input || m["output_active"] != output {
		p.t.Fatalf("unexpected status %v", m)
	}
}

func TestGeneralRoundTrip(t *testing.T) {
	t.Run("without PTT context", func(t *testing.T) {
		testGeneralRoundTrip(t, nil)
	})
	t.Run("direct TX4", func(t *testing.T) {
		testGeneralRoundTrip(t, turnPTTContext("TX4", "SystemAgent"))
	})
	t.Run("radio fallback", func(t *testing.T) {
		testGeneralRoundTrip(t, object{"recipient_class": "Tanker"})
	})
}

func turnPTTContext(channel, recipientType string) object {
	return object{"ptt_channel": object{
		"channel": channel, "recipient_type": recipientType,
		"radio_name": nil, "frequency_mhz": nil, "recipient": nil, "recipient_category": nil,
	}}
}

func testGeneralRoundTrip(t *testing.T, routing object) {
	// Distinct input chunks catch buffer reuse. The reply also spans a frame boundary.
	wantInput := []byte{1, 0, 2, 0, 3, 0, 4, 0}
	wantReply := append(bytes.Repeat([]byte{0x34, 0x12}, maxFrame), 0xfe, 0xff)
	commits := make(chan []byte, 2)
	provider := func(ctx context.Context, pcm []byte) ([]byte, error) {
		commits <- bytes.Clone(pcm)
		return DeterministicReply(ctx, pcm)
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	var serveErr error
	go func() { defer close(done); serveErr = Serve(ctx, ln, provider) }()
	t.Cleanup(func() {
		cancel()
		select {
		case <-done:
		case <-time.After(5 * time.Second):
			t.Error("Serve did not return")
		}
	})
	c, err := net.DialTimeout("tcp", ln.Addr().String(), 3*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { c.Close() })
	if err = c.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	p := peer{t, c, bufio.NewReaderSize(c, maxLine)}
	p.send(object{"type": "hello", "request_id": 1, "version": 3})
	h := p.read("hello_reply")
	if h["request_id"] != float64(1) || h["version"] != float64(3) || h["result"] != "ok" || h["mode"] != "general" {
		t.Fatal(h)
	}
	p.status(nil, false, false)
	p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	p.reply(2)
	p.status(nil, false, false)
	p.send(object{"type": "start", "request_id": 3})
	op := p.reply(3)["operation_id"]
	if !operation(op) {
		t.Fatal(op)
	}
	p.status(op, false, false)
	input := object{"type": "utterance_start", "request_id": 4, "operation_id": op, "utterance_id": 1, "interruption": object{"kind": "none"}}
	if routing != nil {
		input["context"] = routing
	}
	p.send(input)
	p.reply(4)
	status := p.read("status")
	if status["operation_id"] != op || status["input_active"] != true || status["output_active"] != false ||
		status["mode"] != "general" || status["core"] != "not_applicable" {
		t.Fatalf("unexpected status after General admission: %v", status)
	}
	if routing["recipient_class"] != nil {
		assertGeneralFallbackBusy(p, op, 20, 2, noStopReport())
	}
	for i := 0; i < len(wantInput); i += 4 {
		p.send(object{"type": "input_audio", "operation_id": op, "utterance_id": 1, "start_sample": i / 2, "pcm_base64": base64.StdEncoding.EncodeToString(wantInput[i : i+4])})
	}
	p.send(object{"type": "utterance_end", "request_id": 5, "operation_id": op, "utterance_id": 1, "final_samples": len(wantInput) / 2})
	p.reply(5)
	p.status(op, false, true)
	if len(commits) != 1 || !bytes.Equal(<-commits, wantInput) {
		t.Fatal("provider must commit original PCM exactly once")
	}
	var output any
	var received []byte
	for len(received) < len(wantReply) {
		m := p.read("output_audio")
		if output == nil {
			output = m["output_id"]
		}
		if !integer(output, 1, maxID) || m["output_id"] != output || m["operation_id"] != op || m["start_sample"] != float64(len(received)/2) {
			t.Fatal(m)
		}
		frame, err := base64.StdEncoding.DecodeString(m["pcm_base64"].(string))
		if err != nil || len(frame) == 0 || len(frame)%2 != 0 || len(frame) > maxFrame*2 {
			t.Fatal("invalid output frame")
		}
		received = append(received, frame...)
	}
	if !bytes.Equal(received, wantReply) {
		t.Fatal("wrong output PCM")
	}
	end := p.read("output_done")
	if end["operation_id"] != op || end["output_id"] != output || end["final_samples"] != float64(len(received)/2) {
		t.Fatal(end)
	}
	if routing["recipient_class"] != nil {
		assertGeneralFallbackBusy(p, op, 21, 2, noStopReport())
		p.send(object{"type": "outcomes", "request_id": 22, "operation_id": op})
		outcomes := p.read("outcomes_snapshot")
		if outcomes["retention"] != "not_retained" || len(outcomes["records"].([]any)) != 0 {
			t.Fatalf("General fallback received Core outcomes: %v", outcomes)
		}
	}
	p.send(object{"type": "playback", "operation_id": op, "output_id": output, "played_samples": 1, "state": "playing"})
	p.status(op, false, true)
	p.send(object{"type": "playback", "operation_id": op, "output_id": output, "played_samples": len(received) / 2, "state": "complete"})
	p.status(op, false, false)
	p.send(object{"type": "end", "request_id": 6, "operation_id": op})
	if p.reply(6)["operation_id"] != nil {
		t.Fatal("End kept old operation")
	}
	p.status(nil, false, false)
	t.Run("End before reading Start reply", func(t *testing.T) {
		p := peer{t, c, p.r}
		p.send(object{"type": "start", "request_id": 7})
		p.send(object{"type": "end", "request_id": 8, "operation_id": nil})
		started := p.reply(7)["operation_id"]
		if !operation(started) || started == op {
			t.Fatalf("expected fresh operation, got %v", started)
		}
		p.status(started, false, false)
		p.reply(8)
		p.status(nil, false, false)

		p.send(object{"type": "end", "request_id": 9, "operation_id": nil})
		p.reply(9)
		p.status(nil, false, false)

		p.send(object{"type": "start", "request_id": 10})
		fresh := p.reply(10)["operation_id"]
		if !operation(fresh) || fresh == started {
			t.Fatalf("expected fresh operation after cancellation, got %v", fresh)
		}
		p.status(fresh, false, false)
		p.send(object{"type": "end", "request_id": 11, "operation_id": started})
		reply := p.read("reply")
		if reply["request_id"] != float64(11) || reply["result"] != "stale" || reply["operation_id"] != fresh {
			t.Fatalf("stale End changed current operation: %v", reply)
		}
		if routing != nil {
			for i, rejected := range []object{
				turnPTTContext("TX1", "SystemAgent"),
				turnPTTContext("TX4", "Radio"),
			} {
				requestID := 12 + i
				p.send(object{"type": "utterance_start", "request_id": requestID, "operation_id": fresh, "utterance_id": 1,
					"interruption": object{"kind": "none"}, "context": rejected})
				reply := p.read("reply")
				if reply["request_id"] != float64(requestID) || reply["result"] != "not_ready" || reply["reason"] != "unsupported_turn" {
					t.Fatalf("unsupported General context %v: %v", rejected, reply)
				}
			}
		}
	})
	cancel()
	select {
	case <-done:
		if serveErr != nil {
			t.Fatal(serveErr)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("server shutdown timed out")
	}
	if _, err = p.r.ReadByte(); !errors.Is(err, io.EOF) {
		t.Fatalf("peer still open: %v", err)
	}
	if conn, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second); err == nil {
		conn.Close()
		t.Fatal("listener still accepts")
	}
}

func assertGeneralFallbackBusy(p peer, op any, request, utterance int, interruption object) {
	p.t.Helper()
	stopAndStartWithContext(p, op, request, utterance, interruption, object{"recipient_class": "Tanker"})
	reply := p.read("reply")
	if reply["request_id"] != float64(request) || reply["operation_id"] != op ||
		reply["result"] != "busy" || reply["reason"] != "media_active" {
		p.t.Fatalf("expected busy radio fallback in General: %v", reply)
	}
}

func TestSharedClientWireCases(t *testing.T) {
	b, err := os.ReadFile(filepath.Join("..", "..", "..", "contracts", "fixtures", "rio-voice-v3.json"))
	if err != nil {
		t.Fatal(err)
	}
	var fixtures struct {
		Wire []struct {
			ID, Direction string
			Message       json.RawMessage
			Valid         bool
		} `json:"wire_cases"`
	}
	if err = json.Unmarshal(b, &fixtures); err != nil {
		t.Fatal(err)
	}
	var count int
	for _, f := range fixtures.Wire {
		if f.Direction == "client" {
			count++
			t.Run(f.ID, func(t *testing.T) {
				_, err := decode(f.Message)
				if (err == nil) != f.Valid {
					t.Fatalf("accepted=%v, want %v", err == nil, f.Valid)
				}
			})
		}
	}
	if count == 0 {
		t.Fatal("missing shared client wire cases")
	}
}

func TestFraming(t *testing.T) {
	for _, tc := range []struct {
		name, data string
		ok         bool
	}{
		{"exact", strings.Repeat("a", maxLine-1) + "\n", true},
		{"oversize", strings.Repeat("a", maxLine) + "\n", false},
		{"truncated", "{}", false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			_, err := readLine(bufio.NewReaderSize(strings.NewReader(tc.data), maxLine))
			if (err == nil) != tc.ok {
				t.Fatal(err)
			}
		})
	}
	r := bufio.NewReaderSize(io.MultiReader(strings.NewReader("{"), strings.NewReader("}\n{}\n")), maxLine)
	for range 2 {
		b, err := readLine(r)
		if err != nil || string(b) != "{}" {
			t.Fatal(string(b), err)
		}
	}
}

func TestStalledWriterReturnsDeadlineError(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		server, unread := net.Pipe()
		defer server.Close()
		defer unread.Close()
		err := writeMessage(server, object{"type": "heartbeat"}, time.Millisecond)
		if !errors.Is(err, os.ErrDeadlineExceeded) {
			t.Fatal(err)
		}
	})
}

func TestInvalidInputDiscardsSamplesAndReportsStatus(t *testing.T) {
	const op = "0123456789abcdef0123456789abcdef"
	frame := func(offset int) object {
		return object{"type": "input_audio", "start_sample": offset, "pcm_base64": "AQA="}
	}
	aborted := object{"type": "input_aborted", "operation_id": op, "utterance_id": 1, "reason": "invalid_input"}
	for _, tc := range []struct {
		name       string
		buffered   int
		message    object
		wantResult object
	}{
		{"skipped offset", 1, frame(2), aborted},
		{"duplicate offset", 1, frame(0), aborted},
		{"utterance limit", maxUtterance, frame(maxUtterance), aborted},
		{"wrong final count", 1,
			object{"type": "utterance_end", "request_id": 5, "final_samples": 2},
			object{"type": "reply", "operation_id": op, "result": "invalid", "request_id": float64(5), "reason": "sample_count_mismatch"},
		},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var messages []object
			a := attachment{
				session: &conversation{id: op, nextInput: 2}, hello: true, ready: true,
				input: 1, samples: make([]byte, tc.buffered*2),
				submit: func(command, []byte) error { t.Fatal("discarded input committed"); return nil },
				send:   func(m object) error { messages = append(messages, m); return nil },
			}
			tc.message["operation_id"], tc.message["utterance_id"] = op, 1
			line, err := json.Marshal(tc.message)
			if err != nil {
				t.Fatal(err)
			}
			c, err := decode(line)
			if err != nil {
				t.Fatal(err)
			}
			if err = a.handle(c); err != nil {
				t.Fatal(err)
			}

			if a.input != 0 || a.samples != nil || len(messages) != 2 {
				t.Fatalf("input after discard: id=%d, bytes=%d, messages=%v", a.input, len(a.samples), messages)
			}
			if !reflect.DeepEqual(messages[0], tc.wantResult) {
				t.Fatalf("first message = %v, want %v", messages[0], tc.wantResult)
			}
			status := messages[1]
			if status["type"] != "status" || status["operation_id"] != op || status["input_active"] != false {
				t.Fatalf("status after discard: %v", status)
			}
		})
	}
}

func TestProviderFailureDoesNotExposeDetails(t *testing.T) {
	const op = "0123456789abcdef0123456789abcdef"
	a := attachment{
		session: &conversation{id: op, nextInput: 2}, hello: true, ready: true,
		input: 1, samples: []byte{1, 0},
		submit: func(command, []byte) error { return errors.New("sensitive provider detail") },
		send:   func(object) error { return nil },
	}
	c := command{kind: "utterance_end", data: object{"utterance_id": float64(1), "final_samples": float64(1)}}
	err := a.handle(c)
	if err == nil || strings.Contains(err.Error(), "sensitive provider detail") {
		t.Fatalf("provider failure was not sanitized: %v", err)
	}
}
