package voice

import (
	"bufio"
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/coder/websocket"
)

type realtimeFixture struct {
	t        *testing.T
	ctx      context.Context
	ln       net.Listener
	wire     *websocket.Conn
	peers    <-chan *websocket.Conn
	commands chan object
	deadline chan time.Time
}

func newRealtimeFixture(t *testing.T, wrap func(net.Listener) net.Listener) *realtimeFixture {
	return newRealtimeFixtureWithSetup(t, wrap, nil)
}

func newRealtimeFixtureWithSetup(t *testing.T, wrap func(net.Listener) net.Listener, afterDial func()) *realtimeFixture {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 6*time.Second)
	t.Cleanup(cancel)
	peers := make(chan *websocket.Conn, 1)
	httpServer := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ws, err := websocket.Accept(w, r, nil)
		if err == nil {
			peers <- ws
		}
	}))
	t.Cleanup(httpServer.Close)
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	if wrap != nil {
		ln = wrap(ln)
	}
	f := &realtimeFixture{t: t, ctx: ctx, ln: ln, commands: make(chan object, 32), deadline: make(chan time.Time, 1), peers: peers}
	connect := func(ctx context.Context, _ object) (*websocket.Conn, error) {
		ws, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(httpServer.URL, "http"), nil)
		if err == nil && afterDial != nil {
			afterDial()
		}
		return ws, err
	}
	stop := startTestVoice(t, ctx, func(ctx context.Context) error {
		return serveRealtime(ctx, ln, connect, func() (<-chan time.Time, func()) { return f.deadline, func() {} })
	})
	t.Cleanup(stop)
	return f
}

func startTestVoice(t *testing.T, ctx context.Context, run func(context.Context) error) func() {
	t.Helper()
	ctx, cancel := context.WithCancel(ctx)
	done := make(chan error, 1)
	go func() { done <- run(ctx) }()
	return func() {
		cancel()
		select {
		case err := <-done:
			if err != nil {
				t.Error(err)
			}
		case <-time.After(2 * time.Second):
			t.Error("service did not stop")
		}
	}
}

func (f *realtimeFixture) watch(peers <-chan *websocket.Conn) {
	select {
	case f.wire = <-peers:
	case <-f.ctx.Done():
		f.t.Fatal("local WS did not connect")
	}
	f.t.Cleanup(func() { f.wire.CloseNow() })
	go func() {
		defer close(f.commands)
		for {
			_, raw, err := f.wire.Read(f.ctx)
			if err != nil {
				return
			}
			var m object
			if json.Unmarshal(raw, &m) != nil {
				return
			}
			select {
			case f.commands <- m:
			case <-f.ctx.Done():
				return
			}
		}
	}()
}

func realPeer(t *testing.T, ln net.Listener) peer {
	t.Helper()
	c, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { c.Close() })
	c.SetDeadline(time.Now().Add(4 * time.Second))
	p := peer{t, c, bufio.NewReaderSize(c, maxLine)}
	p.send(object{"type": "hello", "request_id": 1, "version": 3})
	p.read("hello_reply")
	return p
}

func readyPeer(p peer, op any) {
	p.status(op, false, false)
	p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	p.reply(2)
	p.status(op, false, false)
}

func beginOperation(p peer) any {
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	return op
}

func requestTurn(p peer, op any, request, utterance int, busy bool) {
	p.t.Helper()
	p.send(object{"type": "utterance_start", "request_id": request, "operation_id": op, "utterance_id": utterance, "interruption": object{"kind": "none"}})
	if busy {
		m := p.read("reply")
		if m["result"] != "busy" || m["request_id"] != float64(request) {
			p.t.Fatalf("want busy: %v", m)
		}
		return
	}
	p.reply(request)
	p.status(op, true, false)
}

func sendTurn(p peer, op any, request, utterance int, pcm []byte) {
	p.t.Helper()
	requestTurn(p, op, request, utterance, false)
	for start := 0; start < len(pcm); start += maxFrame * 2 {
		p.send(object{"type": "input_audio", "operation_id": op, "utterance_id": utterance, "start_sample": start / 2, "pcm_base64": base64.StdEncoding.EncodeToString(pcm[start:min(start+maxFrame*2, len(pcm))])})
	}
	p.send(object{"type": "utterance_end", "request_id": request + 1, "operation_id": op, "utterance_id": utterance, "final_samples": len(pcm) / 2})
}

func (f *realtimeFixture) create(want []byte) string {
	f.t.Helper()
	read := func() object {
		select {
		case m, ok := <-f.commands:
			if !ok {
				f.t.Fatal("WS closed before create")
			}
			return m
		case <-f.ctx.Done():
			f.t.Fatal("missing WS command")
			return nil
		}
	}
	var got []byte
	m := read()
	for m["type"] == "input_audio_buffer.append" {
		chunk, err := base64.StdEncoding.DecodeString(m["audio"].(string))
		if err != nil {
			f.t.Fatal(err)
		}
		got = append(got, chunk...)
		m = read()
	}
	if !bytes.Equal(want, got) || m["type"] != "input_audio_buffer.commit" {
		f.t.Fatal("append bytes or commit order differ")
	}
	m = read()
	if m["type"] != "response.create" {
		f.t.Fatal(m)
	}
	return m["response"].(object)["metadata"].(object)["turn"].(string)
}

func (f *realtimeFixture) provider(m object) {
	f.t.Helper()
	if err := writeRealtime(f.ctx, f.wire, m); err != nil {
		f.t.Fatal(err)
	}
}

func (f *realtimeFixture) wsBarrier() {
	f.t.Helper()
	if err := f.wire.Ping(f.ctx); err != nil {
		f.t.Fatal(err)
	}
}

func (f *realtimeFixture) noCreate() {
	f.t.Helper()
	select {
	case m, ok := <-f.commands:
		if ok {
			f.t.Fatalf("unexpected WS command: %v", m)
		}
	default:
	}
}

func heartbeat(p peer) {
	p.send(object{"type": "heartbeat"})
	p.read("heartbeat")
}

func responseCreated(id, token string) object {
	return object{"type": "response.created", "response": object{"id": id, "metadata": object{"turn": token}}}
}
func responsePCM(id string, pcm []byte) object {
	return object{"type": "response.output_audio.delta", "response_id": id, "item_id": "assistant-" + id, "content_index": 0, "delta": base64.StdEncoding.EncodeToString(pcm)}
}
func responsePartDone(id string) object {
	return object{"type": "response.output_audio.done", "response_id": id, "item_id": "assistant-" + id, "content_index": 0}
}
func responseTerminal(id string) object {
	return object{"type": "response.done", "response": object{"id": id, "status": "completed", "output": []object{{"id": "assistant-" + id, "type": "message", "role": "assistant", "status": "completed", "content": []object{{"type": "output_audio", "transcript": ""}}}}}}
}

func testPCM(n, step int) []byte {
	pcm := make([]byte, n*2)
	for i := 0; i < n; i++ {
		s := uint16(i*step + 17)
		pcm[2*i] = byte(s)
		pcm[2*i+1] = byte(s >> 8)
	}
	return pcm
}

func TestRealtimeExactPCMAndDrain(t *testing.T) {
	for _, first := range []string{"part", "terminal"} {
		t.Run(first, func(t *testing.T) {
			f := newRealtimeFixture(t, nil)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			input, output := testPCM(507, 11), testPCM(681, 37)
			sendTurn(p, op, 4, 1, input)
			p.reply(5)
			token := f.create(input)
			f.provider(responseCreated("r1", token))
			f.provider(responsePCM("r1", output))
			p.status(op, false, true)
			var got []byte
			var id any
			for len(got) < len(output) {
				frame := p.read("output_audio")
				if id == nil {
					id = frame["output_id"]
				}
				chunk, err := base64.StdEncoding.DecodeString(frame["pcm_base64"].(string))
				if err != nil || len(chunk) == 0 || len(chunk) > 2*maxFrame || frame["output_id"] != id || frame["operation_id"] != op || frame["start_sample"] != float64(len(got)/2) {
					t.Fatalf("invalid frame %v", frame)
				}
				got = append(got, chunk...)
			}
			if !bytes.Equal(got, output) {
				t.Fatal("WS output PCM changed")
			}
			wrong := responsePartDone("r1")
			wrong["content_index"] = 1
			f.provider(wrong)
			if first == "part" {
				f.provider(responsePartDone("r1"))
			} else {
				f.provider(responseTerminal("r1"))
			}
			f.wsBarrier()
			requestTurn(p, op, 6, 2, true)
			f.noCreate()
			if first == "part" {
				f.provider(responseTerminal("r1"))
			} else {
				f.provider(responsePartDone("r1"))
			}
			final := p.read("output_done")
			if final["operation_id"] != op || final["output_id"] != id || final["final_samples"] != float64(len(output)/2) {
				t.Fatal(final)
			}
			requestTurn(p, op, 7, 2, true)
			p.send(object{"type": "playback", "operation_id": op, "output_id": id, "state": "complete", "played_samples": len(output) / 2})
			p.status(op, false, false)
			sendTurn(p, op, 8, 2, input)
			p.reply(9)
			if f.create(input) == token {
				t.Fatal("response token reused")
			}
			heartbeat(p)
			f.noCreate()
		})
	}
}

func TestRealtimeMissingPartAbortsBeforeIdle(t *testing.T) {
	f := newRealtimeFixture(t, nil)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	pcm := testPCM(6, 13)
	sendTurn(p, op, 4, 1, pcm)
	p.reply(5)
	f.provider(responseCreated("r1", f.create(pcm)))
	f.provider(responsePCM("r1", pcm))
	p.status(op, false, true)
	id := p.read("output_audio")["output_id"]
	f.provider(responseTerminal("r1"))
	f.wsBarrier()
	requestTurn(p, op, 6, 2, true)
	f.deadline <- time.Now()
	abort := p.read("output_abort")
	if abort["operation_id"] != op || abort["output_id"] != id {
		t.Fatal(abort)
	}
	p.status(nil, false, false)
	select {
	case _, ok := <-f.commands:
		if ok {
			t.Fatal("unexpected provider command before close")
		}
	case <-f.ctx.Done():
		t.Fatal("provider did not close")
	}
	// The receiver has closed. A buffered TCP write can still report success.
	_ = writeRealtime(f.ctx, f.wire, responsePartDone("r1"))
	heartbeat(p)
}

type gatedWrite struct {
	match func([]byte) bool
	net.Conn
	entered chan struct{}
	release chan struct{}
}

func (c *gatedWrite) Write(b []byte) (int, error) {
	if c.match(b) {
		close(c.entered)
		<-c.release
	}
	return c.Conn.Write(b)
}

type firstWriteListener struct {
	match func([]byte) bool
	net.Listener
	first            bool
	entered, release chan struct{}
}

func (l *firstWriteListener) Accept() (net.Conn, error) {
	c, err := l.Listener.Accept()
	if err == nil && !l.first {
		l.first = true
		match := l.match
		if match == nil {
			match = func(b []byte) bool {
				return bytes.Contains(b, []byte(`"request_id":5`)) && bytes.Contains(b, []byte(`"type":"reply"`))
			}
		}
		return &gatedWrite{Conn: c, entered: l.entered, release: l.release, match: match}, nil
	}
	return c, err
}

func TestRealtimeDetachedTerminalRespectsWriterAndEpoch(t *testing.T) {
	entered, release := make(chan struct{}), make(chan struct{})
	releaseOnce := sync.OnceFunc(func() { close(release) })
	f := newRealtimeFixture(t, func(ln net.Listener) net.Listener {
		return &firstWriteListener{Listener: ln, entered: entered, release: release}
	})
	t.Cleanup(releaseOnce)
	a := realPeer(t, f.ln)
	op := beginOperation(a)
	f.watch(f.peers)
	pcm := testPCM(7, 17)
	sendTurn(a, op, 4, 1, pcm)
	token := f.create(pcm)
	f.provider(responseCreated("r1", token))
	f.wsBarrier()
	select {
	case <-entered:
	case <-f.ctx.Done():
		t.Fatal("retired writer was never in flight")
	}
	if err := a.c.(*net.TCPConn).CloseWrite(); err != nil {
		t.Fatal(err)
	}
	b := replacementPeer(t, f.ln, f.ctx)
	readyPeer(b, op)
	requestTurn(b, op, 4, 2, true)
	f.provider(responseTerminal("r1"))
	f.wsBarrier()
	requestTurn(b, op, 5, 2, true)
	f.noCreate()
	releaseOnce()
	request := 6
	awaitAdmission(t, b, op, &request)
	b.send(object{"type": "input_audio", "operation_id": op, "utterance_id": 2, "start_sample": 0, "pcm_base64": base64.StdEncoding.EncodeToString(pcm)})
	b.send(object{"type": "utterance_end", "request_id": request + 1, "operation_id": op, "utterance_id": 2, "final_samples": len(pcm) / 2})
	b.reply(request + 1)
	tokB := f.create(pcm)
	if tokB == token {
		t.Fatal("old response token reused")
	}
	f.provider(responsePCM("r1", pcm))
	f.provider(object{"type": "response.done", "response": object{"id": "r1", "status": "failed", "output": "stale malformed payload"}})
	f.provider(object{"type": "error", "error": object{"event_id": "rio-" + token}})
	f.wsBarrier()
	requestTurn(b, op, request+2, 3, true)
	f.provider(responseCreated("r2", tokB))
	f.provider(responsePCM("r2", pcm))
	b.status(op, false, true)
	id := b.read("output_audio")["output_id"]
	f.provider(responsePartDone("r2"))
	f.provider(responseTerminal("r2"))
	if final := b.read("output_done"); final["output_id"] != id {
		t.Fatal(final)
	}
	heartbeat(b)
	f.noCreate()
}

func replacementPeer(t *testing.T, ln net.Listener, ctx context.Context) peer {
	t.Helper()
	for ctx.Err() == nil {
		c, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second)
		if err == nil {
			c.SetDeadline(time.Now().Add(3 * time.Second))
			if encode(c, object{"type": "hello", "request_id": 1, "version": 3}) == nil {
				r := bufio.NewReaderSize(c, maxLine)
				line, err := readLine(r)
				if err == nil {
					var m object
					if json.Unmarshal(line, &m) != nil || m["type"] != "hello_reply" {
						c.Close()
						t.Fatalf("unexpected replacement Hello: %s", line)
					}
					t.Cleanup(func() { c.Close() })
					return peer{t, c, r}
				}
			}
			c.Close()
		}
		time.Sleep(time.Millisecond)
	}
	t.Fatal("replacement never received Hello")
	return peer{}
}
func awaitAdmission(t *testing.T, p peer, op any, next *int) {
	t.Helper()
	until := time.Now().Add(time.Second)
	for time.Now().Before(until) {
		p.send(object{"type": "utterance_start", "request_id": *next, "operation_id": op, "utterance_id": 2, "interruption": object{"kind": "none"}})
		m := p.read("reply")
		if m["request_id"] != float64(*next) {
			t.Fatal(m)
		}
		if m["result"] == "ok" {
			p.status(op, true, false)
			return
		}
		if m["result"] != "busy" {
			t.Fatal(m)
		}
		(*next)++
		time.Sleep(time.Millisecond)
	}
	t.Fatal("no admission after writer settlement")
}

func TestRealtimeLiveTerminalWithoutPCMIsNotAnEmptyTurn(t *testing.T) {
	f := newRealtimeFixture(t, nil)
	a := realPeer(t, f.ln)
	op := beginOperation(a)
	f.watch(f.peers)
	pcm := testPCM(7, 17)
	sendTurn(a, op, 4, 1, pcm)
	a.reply(5)
	f.provider(responseCreated("r1", f.create(pcm)))
	f.provider(responseTerminal("r1"))
	a.status(nil, false, false)
	heartbeat(a)
	f.noCreate()
}

func TestRealtimeNullEndDisposesPendingSetup(t *testing.T) {
	entered, release := make(chan struct{}), make(chan struct{})
	free := sync.OnceFunc(func() { close(release) })
	f := newRealtimeFixtureWithSetup(t, nil, func() {
		close(entered)
		<-release
	})
	t.Cleanup(free)
	a := realPeer(t, f.ln)
	readyPeer(a, nil)
	a.send(object{"type": "start", "request_id": 3})
	select {
	case <-entered:
	case <-f.ctx.Done():
		t.Fatal("setup never connected")
	}
	f.watch(f.peers)
	a.c.Close()
	b := replacementPeer(t, f.ln, f.ctx)
	heartbeat(b) // No authoritative reconnect status before settlement.
	b.send(object{"type": "end", "request_id": 2, "operation_id": nil})
	b.reply(2)
	b.status(nil, false, false)
	free()
	select {
	case _, ok := <-f.commands:
		if ok {
			t.Fatal("unexpected command on canceled setup socket")
		}
	case <-f.ctx.Done():
		t.Fatal("late successful WebSocket was not disposed")
	}
	heartbeat(b)
}

func TestRealtimeDetachAfterTerminalBeforePartDone(t *testing.T) {
	f := newRealtimeFixture(t, nil)
	a := realPeer(t, f.ln)
	op := beginOperation(a)
	f.watch(f.peers)
	pcm := testPCM(7, 23)
	sendTurn(a, op, 4, 1, pcm)
	a.reply(5)
	f.provider(responseCreated("r1", f.create(pcm)))
	f.provider(responsePCM("r1", pcm))
	a.status(op, false, true)
	a.read("output_audio")
	f.provider(responseTerminal("r1"))
	f.wsBarrier()
	requestTurn(a, op, 6, 2, true)
	a.c.Close()
	b := replacementPeer(t, f.ln, f.ctx)
	readyPeer(b, op)
	request := 4
	awaitAdmission(t, b, op, &request)
	heartbeat(b)
	f.noCreate()
}

func TestRealtimeProviderLossAbortsWhileFinalIsQueued(t *testing.T) {
	entered, release := make(chan struct{}), make(chan struct{})
	free := sync.OnceFunc(func() { close(release) })
	f := newRealtimeFixture(t, func(ln net.Listener) net.Listener {
		return &firstWriteListener{Listener: ln, entered: entered, release: release, match: func(b []byte) bool {
			return bytes.Contains(b, []byte(`"type":"output_audio"`)) && bytes.Contains(b, []byte(`"start_sample":480`))
		}}
	})
	t.Cleanup(free)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	in, out := testPCM(7, 17), testPCM(550, 31)
	sendTurn(p, op, 4, 1, in)
	p.reply(5)
	f.provider(responseCreated("r1", f.create(in)))
	f.provider(responsePCM("r1", out))
	p.status(op, false, true)
	id := p.read("output_audio")["output_id"]
	select {
	case <-entered:
	case <-f.ctx.Done():
		t.Fatal("second audio write never started")
	}
	f.provider(responsePartDone("r1"))
	f.provider(responseTerminal("r1"))
	f.wsBarrier()
	// The reader reports failure. Only the service closes the real WS, so
	// wait for closure before letting the already-in-flight TCP write return.
	f.provider(object{"type": "error"})
	select {
	case _, ok := <-f.commands:
		if ok {
			t.Fatal("unexpected command before provider close")
		}
	case <-f.ctx.Done():
		t.Fatal("provider did not close")
	}
	free()
	if tail := p.read("output_audio"); tail["output_id"] != id {
		t.Fatal(tail)
	}
	abort := p.read("output_abort")
	if abort["operation_id"] != op || abort["output_id"] != id {
		t.Fatal(abort)
	}
	p.status(nil, false, false)
	heartbeat(p)
}

func TestRealtimeNoAudioRequiresExplicitValidOutput(t *testing.T) {
	for _, tc := range []struct {
		name    string
		present bool
		output  any
		valid   bool
	}{
		{name: "missing"},
		{name: "null", present: true},
		{name: "malformed", present: true, output: []object{{}}},
		{name: "unfinished-text", present: true, output: []object{{"id": "a1", "type": "message", "role": "assistant", "status": "in_progress", "content": []object{{"type": "output_text", "text": "partial"}}}}},
		{name: "missing-text", present: true, output: []object{{"id": "a1", "type": "message", "role": "assistant", "status": "completed", "content": []object{{"type": "output_text"}}}}},
		{name: "missing-transcript", present: true, output: []object{{"id": "a1", "type": "message", "role": "assistant", "status": "completed", "content": []object{{"type": "output_audio"}}}}},
		{name: "empty", present: true, output: []object{}, valid: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newRealtimeFixture(t, nil)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			pcm := testPCM(7, 17)
			sendTurn(p, op, 4, 1, pcm)
			p.reply(5)
			token := f.create(pcm)
			f.provider(responseCreated("r1", token))
			terminal := object{"id": "r1", "status": "completed"}
			if tc.present {
				terminal["output"] = tc.output
			}
			f.provider(object{"type": "response.done", "response": terminal})
			if !tc.valid {
				p.status(nil, false, false)
				heartbeat(p)
				f.noCreate()
				return
			}
			f.wsBarrier()
			p.status(op, false, false)
			sendTurn(p, op, 6, 2, pcm)
			p.reply(7)
			if f.create(pcm) == token {
				t.Fatal("token reused")
			}
		})
	}
}

type readStartListener struct {
	net.Listener
	started chan string
}

func (l readStartListener) Accept() (net.Conn, error) {
	c, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	return &readStartConnection{Conn: c, started: l.started}, nil
}

type readStartConnection struct {
	net.Conn
	once    sync.Once
	started chan string
}

func (c *readStartConnection) Read(b []byte) (int, error) {
	c.once.Do(func() { c.started <- c.RemoteAddr().String() })
	return c.Conn.Read(b)
}

func TestRealtimeProviderLossBeforeReplacementHello(t *testing.T) {
	started := make(chan string, 16)
	f := newRealtimeFixture(t, func(ln net.Listener) net.Listener { return readStartListener{Listener: ln, started: started} })
	a := realPeer(t, f.ln)
	beginOperation(a)
	f.watch(f.peers)
	<-started
	a.c.Close()
	var b net.Conn
	for f.ctx.Err() == nil {
		c, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
		if err != nil {
			t.Fatal(err)
		}
		select {
		case addr := <-started:
			if addr == c.LocalAddr().String() {
				b = c
			}
		case <-time.After(20 * time.Millisecond):
		}
		if b != nil {
			break
		}
		c.Close()
	}
	if b == nil {
		t.Fatal("replacement reader did not start")
	}
	defer b.Close()
	b.SetDeadline(time.Now().Add(time.Second))
	f.provider(object{"type": "error"})
	select {
	case _, ok := <-f.commands:
		if ok {
			t.Fatal("unexpected command before WS close")
		}
	case <-f.ctx.Done():
		t.Fatal("provider never closed")
	}
	p := peer{t, b, bufio.NewReaderSize(b, maxLine)}
	p.send(object{"type": "hello", "request_id": 1, "version": 3})
	p.read("hello_reply")
	p.status(nil, false, false)
	heartbeat(p)
}

func TestRealtimeProviderLossAfterWrittenFinalDoesNotAbort(t *testing.T) {
	f := newRealtimeFixture(t, nil)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	pcm := testPCM(9, 23)
	sendTurn(p, op, 4, 1, pcm)
	p.reply(5)
	f.provider(responseCreated("r1", f.create(pcm)))
	f.provider(responsePCM("r1", pcm))
	p.status(op, false, true)
	id := p.read("output_audio")["output_id"]
	f.provider(responsePartDone("r1"))
	f.provider(responseTerminal("r1"))
	if done := p.read("output_done"); done["output_id"] != id {
		t.Fatal(done)
	}
	f.provider(object{"type": "error"})
	// No abort follows an already delivered final, even before device drain.
	p.status(nil, false, false)
	heartbeat(p)
}

func TestRealtimeEarlyDrainWaitsForFinalWrite(t *testing.T) {
	entered, release := make(chan struct{}), make(chan struct{})
	free := sync.OnceFunc(func() { close(release) })
	f := newRealtimeFixture(t, func(ln net.Listener) net.Listener {
		return &firstWriteListener{Listener: ln, entered: entered, release: release, match: func(b []byte) bool {
			return bytes.Contains(b, []byte(`"type":"output_done"`))
		}}
	})
	t.Cleanup(free)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	pcm := testPCM(9, 31)
	sendTurn(p, op, 4, 1, pcm)
	p.reply(5)
	f.provider(responseCreated("r1", f.create(pcm)))
	f.provider(responsePCM("r1", pcm))
	p.status(op, false, true)
	id := p.read("output_audio")["output_id"]
	f.provider(responsePartDone("r1"))
	f.provider(responseTerminal("r1"))
	select {
	case <-entered:
	case <-f.ctx.Done():
		t.Fatal("final write did not start")
	}
	p.send(object{"type": "playback", "operation_id": op, "output_id": id, "state": "complete", "played_samples": len(pcm) / 2})
	p.send(object{"type": "utterance_start", "request_id": 6, "operation_id": op, "utterance_id": 2, "interruption": object{"kind": "none"}})
	// The write is held. Sending a later WebSocket control frame also
	// verifies that upstream remains responsive while the device writer is held.
	f.wsBarrier()
	select {
	case m := <-f.commands:
		t.Fatalf("premature provider command: %v", m)
	case <-time.After(35 * time.Millisecond):
	}
	free()
	if final := p.read("output_done"); final["output_id"] != id {
		t.Fatal(final)
	}
	if reply := p.read("reply"); reply["result"] != "busy" || reply["request_id"] != float64(6) {
		t.Fatal(reply)
	}
	p.status(op, false, false)
	sendTurn(p, op, 7, 2, pcm)
	p.reply(8)
	f.create(pcm)
	f.noCreate()
}

func TestRealtimeRejectsNonCanonicalResponseToken(t *testing.T) {
	f := newRealtimeFixture(t, nil)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	pcm := testPCM(7, 23)
	sendTurn(p, op, 4, 1, pcm)
	p.reply(5)
	token := f.create(pcm)
	f.provider(responseCreated("wrong", "0"+token))
	f.provider(responsePCM("wrong", pcm))
	f.wsBarrier()
	heartbeat(p)
	f.provider(responseCreated("exact", token))
	f.provider(responsePCM("exact", pcm))
	p.status(op, false, true)
	p.read("output_audio")
	f.provider(responsePartDone("exact"))
	f.provider(responseTerminal("exact"))
	p.read("output_done")
}

func TestDeterministicReadinessRevocationSettlesPendingReply(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	t.Cleanup(cancel)
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	entered, release := make(chan struct{}), make(chan struct{})
	free := sync.OnceFunc(func() { close(release) })
	stop := startTestVoice(t, ctx, func(ctx context.Context) error {
		return Serve(ctx, ln, func(ctx context.Context, pcm []byte) ([]byte, error) {
			close(entered)
			<-release
			return DeterministicReply(ctx, pcm)
		})
	})
	t.Cleanup(stop)
	t.Cleanup(free)
	p := realPeer(t, ln)
	op := beginOperation(p)
	sendTurn(p, op, 4, 1, testPCM(7, 23))
	select {
	case <-entered:
	case <-ctx.Done():
		t.Fatal("responder never started")
	}
	p.send(object{"type": "media_ready", "request_id": 6, "ready": false})
	retired := p.read("reply")
	if retired["request_id"] != float64(5) || retired["operation_id"] != op || retired["result"] != "not_ready" {
		t.Fatal(retired)
	}
	p.reply(6)
	p.status(op, false, false)
	free()
	heartbeat(p)
}
