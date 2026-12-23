package voice

import (
	"bufio"
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
)

type realtimeFixture struct {
	t         *testing.T
	ctx       context.Context
	ln        net.Listener
	wire      *websocket.Conn
	peers     <-chan *websocket.Conn
	commands  chan object
	deadline  chan time.Time
	ackNumber int
	observed  struct {
		sync.Mutex
		state   fixtureState
		changed chan struct{}
	}
}

func newRealtimeFixture(t *testing.T, wrap func(net.Listener) net.Listener) *realtimeFixture {
	return newRealtimeFixtureWithSetup(t, wrap, nil)
}

func newRealtimeFixtureWithSetup(t *testing.T, wrap func(net.Listener) net.Listener, afterDial func()) *realtimeFixture {
	t.Helper()
	return newRealtimeFixtureWithConfig(t, wrap, afterDial, nil)
}

func newRealtimeFixtureWithConfig(t *testing.T, wrap func(net.Listener) net.Listener, afterDial func(), configure func(*serviceConfig)) *realtimeFixture {
	return newRealtimeTransportFixture(t, wrap, afterDial, configure, realtimeTestTransport{})
}

type realtimeTestTransport struct {
	fixtureOrigin string
	ownedProvider bool
	eventDriven   bool // Keep the transport alive until the test cancels it.
	tls           bool
	timeout       time.Duration
	wrapSocket    func(net.Conn) net.Conn
	onPing        func(context.Context, []byte) bool
}

func newRealtimeTransportFixture(t *testing.T, wrap func(net.Listener) net.Listener, afterDial func(), configure func(*serviceConfig), transport realtimeTestTransport) *realtimeFixture {
	t.Helper()
	timeout := transport.timeout
	if timeout == 0 {
		timeout = 6 * time.Second
	}
	var ctx context.Context
	var cancel context.CancelFunc
	if transport.eventDriven {
		ctx, cancel = context.WithCancel(t.Context())
	} else {
		ctx, cancel = context.WithTimeout(context.Background(), timeout)
	}
	t.Cleanup(cancel)
	if transport.fixtureOrigin != "" {
		ctx = context.WithValue(ctx, memory.FixtureOriginKey{}, transport.fixtureOrigin)
	}
	peers := make(chan *websocket.Conn, 1)
	handler := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ws, err := websocket.Accept(w, r, &websocket.AcceptOptions{OnPingReceived: transport.onPing})
		if err == nil {
			peers <- ws
		}
	})
	var httpServer *httptest.Server
	if transport.tls {
		httpServer = httptest.NewTLSServer(handler)
	} else {
		httpServer = httptest.NewServer(handler)
	}
	t.Cleanup(httpServer.Close)
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	if wrap != nil {
		ln = wrap(ln)
	}
	f := &realtimeFixture{t: t, ctx: ctx, ln: ln, commands: make(chan object, 32), deadline: make(chan time.Time, 1), peers: peers}
	client := httpServer.Client()
	if transport.wrapSocket != nil {
		rt := client.Transport.(*http.Transport).Clone()
		dial := rt.DialContext
		if dial == nil {
			dial = (&net.Dialer{}).DialContext
		}
		rt.DialContext = func(ctx context.Context, network, address string) (net.Conn, error) {
			conn, err := dial(ctx, network, address)
			if err != nil {
				return nil, err
			}
			return transport.wrapSocket(conn), nil
		}
		client = &http.Client{Transport: rt}
		t.Cleanup(rt.CloseIdleConnections)
	}
	connect := func(ctx context.Context, _ object) (*websocket.Conn, error) {
		dialClient := client
		if transport.ownedProvider {
			dialClient = providerUpgradeClient(ctx, client)
		}
		ws, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(httpServer.URL, "http"), &websocket.DialOptions{HTTPClient: dialClient})
		if err == nil && afterDial != nil {
			afterDial()
		}
		return ws, err
	}
	stop := startTestVoice(t, ctx, func(ctx context.Context) error {
		deadline := func() (<-chan time.Time, func()) { return f.deadline, func() {} }
		cfg := realtimeServiceConfig(connect, deadline)
		cfg.afterVoiceStep = f.observeStep
		cfg.turnPolicy = kikiapp.GeneralPolicy()
		if configure != nil {
			configure(&cfg)
		}
		if r := cfg.fixtureMemory; r != nil && r.StartGit != nil {
			// A watcher binds replacement registrations from the service context.
			ctx = context.WithValue(ctx, memory.GitStartKey{}, r.StartGit)
		}
		ctx = interaction.WithPolicy(ctx, cfg.turnPolicy)
		cfg.turnPolicy = interaction.Policy{}
		if cfg.clientPolicy {
			return serveVoice(WithClientPolicy(ctx), ln, cfg)
		}
		return serveTestVoice(ctx, ln, cfg)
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
	wire := f.wire
	f.t.Cleanup(func() { wire.CloseNow() })
	commands := f.commands
	go func() {
		defer close(commands)
		var staged []byte
		for {
			_, raw, err := wire.Read(f.ctx)
			if err != nil {
				return
			}
			var m object
			if json.Unmarshal(raw, &m) != nil {
				return
			}
			switch m["type"] {
			case "input_audio_buffer.append":
				chunk, err := base64.StdEncoding.DecodeString(m["audio"].(string))
				if err != nil {
					return
				}
				staged = append(staged, chunk...)
			case "input_audio_buffer.clear":
				staged = nil
			case "input_audio_buffer.commit":
				m["captured_pcm"] = staged
				staged = nil
			}
			select {
			case commands <- m:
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
	return connectedPeer(t, c)
}

func connectedPeer(t *testing.T, c net.Conn) peer {
	t.Helper()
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
		sendInputFrame(p, op, utterance, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
	}
	endInput(p, op, request+1, utterance, len(pcm)/2)
}

func (f *realtimeFixture) wsCommand(kind string) object {
	f.t.Helper()
	for {
		select {
		case m, ok := <-f.commands:
			if ok && kind == "input_audio_buffer.commit" && m["type"] == "session.update" {
				session, _ := m["session"].(object)
				tools, _ := session["tools"].([]any)
				if len(tools) == len(realTimerTools) && len(withoutRealTimerTools(tools)) == 0 {
					continue
				}
			}
			if !ok || m["type"] != kind {
				f.t.Fatalf("expected WS %s, got %v", kind, m)
			}
			return m
		case <-f.ctx.Done():
			f.t.Fatalf("missing WS command %s", kind)
			return nil
		}
	}
}

func (f *realtimeFixture) commit(want []byte) object {
	f.t.Helper()
	return f.commitAfterDeletes(want)
}

func (f *realtimeFixture) commitAfterDeletes(want []byte, retired ...string) object {
	f.t.Helper()
	for remaining := len(want); remaining > 0; {
		m := f.wsCommand("input_audio_buffer.append")
		pcm, err := base64.StdEncoding.DecodeString(m["audio"].(string))
		if err != nil || len(pcm) == 0 || len(pcm) > remaining {
			f.t.Fatalf("invalid staged frame: %v", m)
		}
		remaining -= len(pcm)
	}
	for _, id := range retired {
		if m := f.wsCommand("conversation.item.delete"); m["item_id"] != id {
			f.t.Fatal("wrong retired item", m)
		}
		f.provider(object{"type": "conversation.item.deleted", "item_id": id})
	}
	m := f.wsCommand("input_audio_buffer.commit")
	if !bytes.Equal(want, m["captured_pcm"].([]byte)) {
		f.t.Fatal("committed PCM differs from input")
	}
	return m
}

func (f *realtimeFixture) committed(item string) object {
	f.ackNumber++
	return object{"type": "input_audio_buffer.committed", "event_id": fmt.Sprintf("server-%d", f.ackNumber), "item_id": item}
}

func (f *realtimeFixture) responseCreate() string {
	return f.wsCommand("response.create")["response"].(object)["metadata"].(object)["turn"].(string)
}

func (f *realtimeFixture) create(want []byte) string {
	f.t.Helper()
	f.commit(want)
	f.provider(f.committed(fmt.Sprintf("pilot-%d", f.ackNumber+1)))
	return f.responseCreate()
}

func writeRealtime(ctx context.Context, conn *websocket.Conn, m object) error {
	ctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	raw, err := json.Marshal(m)
	if err != nil {
		return err
	}
	return conn.Write(ctx, websocket.MessageText, raw)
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
			token := f.create(input)
			p.reply(5)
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
			next := f.create(input)
			p.reply(9)
			if next == token {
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
	f.provider(responseCreated("r1", f.create(pcm)))
	p.reply(5)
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
	entered    chan struct{}
	release    chan struct{}
	afterWrite bool
	failure    error
}

func (c *gatedWrite) Write(b []byte) (int, error) {
	if !c.match(b) {
		return c.Conn.Write(b)
	}
	if c.afterWrite {
		n, err := c.Conn.Write(b)
		if err == nil && n == len(b) {
			close(c.entered)
			<-c.release
		}
		return n, err
	}
	close(c.entered)
	<-c.release
	if c.failure != nil {
		return 0, c.failure
	}
	return c.Conn.Write(b)
}

type firstWriteListener struct {
	match func([]byte) bool
	net.Listener
	first            bool
	afterWrite       bool
	failure          error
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
		return &gatedWrite{Conn: c, entered: l.entered, release: l.release, match: match,
			afterWrite: l.afterWrite, failure: l.failure}, nil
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
	f.commit(pcm)
	f.provider(f.committed("pilot-a"))
	select {
	case <-entered:
	case <-f.ctx.Done():
		t.Fatal("retired writer was never in flight")
	}
	token := f.responseCreate()
	f.provider(responseCreated("r1", token))
	f.wsBarrier()
	if err := a.c.(*net.TCPConn).CloseWrite(); err != nil {
		t.Fatal(err)
	}
	b := f.replacementPeer()
	readyPeer(b, op)
	requestTurn(b, op, 4, 2, true)
	if cancel := f.wsCommand("response.cancel"); cancel["response_id"] != "r1" {
		t.Fatal(cancel)
	}
	f.provider(responseTerminal("r1"))
	f.wsBarrier()
	requestTurn(b, op, 5, 2, true)
	f.noCreate()
	releaseOnce()
	request := 6
	f.awaitAdmission(b, op, request)
	b.send(object{"type": "input_audio", "operation_id": op, "utterance_id": 2, "start_sample": 0, "pcm_base64": base64.StdEncoding.EncodeToString(pcm)})
	b.send(object{"type": "utterance_end", "request_id": request + 1, "operation_id": op, "utterance_id": 2, "final_samples": len(pcm) / 2})
	tokB := f.create(pcm)
	b.reply(request + 1)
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

// Capture a coherent state at the end of an actor turn. Subscribing and
// reading the latest state share the lock so an early transition cannot be lost.
type fixtureState struct {
	attached, detached, admitted bool
}

func (f *realtimeFixture) observeStep(attached, admitted bool) {
	o := &f.observed
	o.Lock()
	defer o.Unlock()
	next := fixtureState{
		attached: attached,
		detached: !attached && (o.state.attached || o.state.detached),
		admitted: admitted,
	}
	if next != o.state {
		o.state = next
		if o.changed != nil {
			close(o.changed)
			o.changed = nil
		}
	}
}

func (f *realtimeFixture) awaitState(ctx context.Context, label string, match func(fixtureState) bool) {
	f.t.Helper()
	o := &f.observed
	for {
		o.Lock()
		state := o.state
		if o.changed == nil {
			o.changed = make(chan struct{})
		}
		changed := o.changed
		o.Unlock()
		if match(state) {
			return
		}
		select {
		case <-changed:
		case <-ctx.Done():
			f.t.Fatalf("missing %s, last actor state %+v", label, state)
		}
	}
}

func (f *realtimeFixture) replacementPeer() peer {
	f.t.Helper()
	f.awaitState(f.ctx, "peer detach", func(s fixtureState) bool { return s.detached })
	return realPeer(f.t, f.ln)
}

func (f *realtimeFixture) awaitAdmission(p peer, op any, next int) {
	f.t.Helper()
	ctx, cancel := context.WithTimeout(f.ctx, time.Second)
	defer cancel()
	f.awaitState(ctx, "writer settlement", func(s fixtureState) bool { return s.admitted })
	requestTurn(p, op, next, 2, false)
}

func TestRealtimeLiveTerminalWithoutPCMIsNotAnEmptyTurn(t *testing.T) {
	f := newRealtimeFixture(t, nil)
	a := realPeer(t, f.ln)
	op := beginOperation(a)
	f.watch(f.peers)
	pcm := testPCM(7, 17)
	sendTurn(a, op, 4, 1, pcm)
	f.provider(responseCreated("r1", f.create(pcm)))
	a.reply(5)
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
	b := f.replacementPeer()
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
	f.provider(responseCreated("r1", f.create(pcm)))
	a.reply(5)
	f.provider(responsePCM("r1", pcm))
	a.status(op, false, true)
	a.read("output_audio")
	f.provider(responseTerminal("r1"))
	f.wsBarrier()
	requestTurn(a, op, 6, 2, true)
	a.c.Close()
	b := f.replacementPeer()
	readyPeer(b, op)
	request := 4
	f.awaitAdmission(b, op, request)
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
	f.provider(responseCreated("r1", f.create(in)))
	p.reply(5)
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
			token := f.create(pcm)
			p.reply(5)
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
			next := f.create(pcm)
			p.reply(7)
			if next == token {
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
	f.awaitState(f.ctx, "peer detach", func(s fixtureState) bool { return s.detached })
	b, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer b.Close()
	if addr := awaitTestValue(t, f.ctx, started); addr != b.LocalAddr().String() {
		t.Fatalf("unexpected replacement reader %s", addr)
	}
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
	f.provider(responseCreated("r1", f.create(pcm)))
	p.reply(5)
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
	handled := make(chan struct{})
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &firstWriteListener{Listener: ln, entered: entered, release: release, match: func(b []byte) bool {
			return bytes.Contains(b, []byte(`"type":"output_done"`))
		}}
	}, nil, func(cfg *serviceConfig) {
		cfg.afterVoiceCommand = func(cmd command) {
			if cmd.kind == "utterance_start" && cmd.num("request_id") == 6 {
				close(handled)
			}
		}
	})
	t.Cleanup(free)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	pcm := testPCM(9, 31)
	sendTurn(p, op, 4, 1, pcm)
	f.provider(responseCreated("r1", f.create(pcm)))
	p.reply(5)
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
	waitSignal(t, f.ctx, handled)
	f.wsBarrier()
	f.noCreate()
	free()
	if final := p.read("output_done"); final["output_id"] != id {
		t.Fatal(final)
	}
	if reply := p.read("reply"); reply["result"] != "busy" || reply["request_id"] != float64(6) {
		t.Fatal(reply)
	}
	p.status(op, false, false)
	sendTurn(p, op, 7, 2, pcm)
	f.create(pcm)
	p.reply(8)
	f.noCreate()
}

func TestRealtimeRejectsNonCanonicalResponseToken(t *testing.T) {
	f := newRealtimeFixture(t, nil)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	pcm := testPCM(7, 23)
	sendTurn(p, op, 4, 1, pcm)
	token := f.create(pcm)
	p.reply(5)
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

func sendInputFrame(p peer, op any, utterance, offset int, pcm []byte) {
	if socket, ok := p.c.(*socketPeer); ok {
		socket.input(p.t, op.(string), utterance, offset, pcm)
		return
	}
	p.send(object{"type": "input_audio", "operation_id": op, "utterance_id": utterance, "start_sample": offset, "pcm_base64": base64.StdEncoding.EncodeToString(pcm)})
}

func endInput(p peer, op any, request, utterance, samples int) {
	p.send(object{"type": "utterance_end", "request_id": request, "operation_id": op, "utterance_id": utterance, "final_samples": samples})
}

func abortInput(p peer, op any, request, utterance int) {
	p.send(object{"type": "input_abort", "request_id": request, "operation_id": op, "utterance_id": utterance})
}

func expectInputReply(p peer, id int, result string) {
	p.t.Helper()
	m := p.read("reply")
	if m["request_id"] != float64(id) || m["result"] != result {
		p.t.Fatalf("request %d wanted %s: %v", id, result, m)
	}
}

func finishEmptyResponse(f *realtimeFixture, p peer, op any, id, token string) {
	f.provider(responseCreated(id, token))
	f.provider(object{"type": "response.done", "response": object{"id": id, "status": "completed", "output": []object{}}})
	p.status(op, false, false)
}

func providerCommandError(m object) object {
	return object{"type": "error", "error": object{"event_id": m["event_id"], "code": "invalid_request", "message": "synthetic failure"}}
}

func (f *realtimeFixture) cleared() object {
	f.ackNumber++
	return object{"type": "input_audio_buffer.cleared", "event_id": fmt.Sprintf("server-%d", f.ackNumber)}
}

func (f *realtimeFixture) expectClosed() {
	f.t.Helper()
	select {
	case m, ok := <-f.commands:
		if ok {
			f.t.Fatalf("unexpected command before provider close: %v", m)
		}
	case <-f.ctx.Done():
		f.t.Fatal("provider did not close")
	}
}

func TestRealtimeInputCommitGate(t *testing.T) {
	f := newRealtimeFixture(t, nil)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	pcm := testPCM(8, 11)
	requestTurn(p, op, 4, 1, false)
	sendInputFrame(p, op, 1, 0, pcm)
	appendA := f.wsCommand("input_audio_buffer.append")
	heartbeat(p)
	f.wsBarrier()
	f.noCreate()
	endInput(p, op, 5, 1, len(pcm)/2)
	commitA := f.wsCommand("input_audio_buffer.commit")
	if !bytes.Equal(pcm, commitA["captured_pcm"].([]byte)) {
		t.Fatal("committed PCM differs")
	}
	ackA := f.committed("item-a")
	f.provider(f.cleared())
	f.wsBarrier()
	requestTurn(p, op, 6, 2, true)
	heartbeat(p)
	f.noCreate()
	f.provider(ackA)
	p.reply(5)
	tokenA := f.responseCreate()
	f.provider(responseCreated("response-a", tokenA))
	f.provider(responsePCM("response-a", pcm))
	p.status(op, false, true)
	output := p.read("output_audio")["output_id"]
	f.provider(responsePartDone("response-a"))
	f.provider(responseTerminal("response-a"))
	p.read("output_done")
	p.send(object{"type": "playback", "operation_id": op, "output_id": output, "state": "complete", "played_samples": len(pcm) / 2})
	p.status(op, false, false)

	pcmB := testPCM(9, 23)
	sendTurn(p, op, 7, 2, pcmB)
	f.commit(pcmB)
	f.provider(ackA)
	f.provider(f.committed("item-a"))
	f.provider(providerCommandError(appendA))
	f.provider(providerCommandError(commitA))
	f.wsBarrier()
	requestTurn(p, op, 9, 3, true)
	f.noCreate()
	f.provider(f.committed("item-b"))
	p.reply(8)
	tokenB := f.responseCreate()
	if tokenB == tokenA {
		t.Fatal("provider generation token reused")
	}
	finishEmptyResponse(f, p, op, "response-b", tokenB)
	f.noCreate()
}

func TestRealtimeInputClearGate(t *testing.T) {
	for _, kind := range []string{"abort", "offset", "size", "readiness"} {
		t.Run(kind, func(t *testing.T) {
			f := newRealtimeFixture(t, nil)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			pcm := testPCM(8, 13)
			requestTurn(p, op, 4, 1, false)
			abortInput(p, op, 5, 1)
			p.reply(5)
			p.status(op, false, false)
			f.wsBarrier()
			f.noCreate()
			requestTurn(p, op, 6, 2, false)
			sendInputFrame(p, op, 2, 0, pcm)
			f.wsCommand("input_audio_buffer.append")
			switch kind {
			case "abort":
				abortInput(p, op, 7, 2)
				p.reply(7)
			case "offset":
				sendInputFrame(p, op, 2, 12, pcm)
				p.read("input_aborted")
			case "size":
				endInput(p, op, 7, 2, 0)
				expectInputReply(p, 7, "invalid")
			case "readiness":
				p.send(object{"type": "media_ready", "request_id": 7, "ready": false})
				p.reply(7)
			}
			p.status(op, false, false)
			f.wsCommand("input_audio_buffer.clear")
			if kind == "readiness" {
				p.send(object{"type": "media_ready", "request_id": 8, "ready": true})
				p.reply(8)
				p.status(op, false, false)
			}
			requestTurn(p, op, 9, 3, true)
			firstClear := f.cleared()
			f.provider(firstClear)
			f.wsBarrier()

			requestTurn(p, op, 10, 3, false)
			sendInputFrame(p, op, 3, 0, pcm)
			f.wsCommand("input_audio_buffer.append")
			abortInput(p, op, 11, 3)
			p.reply(11)
			p.status(op, false, false)
			f.wsCommand("input_audio_buffer.clear")
			f.provider(firstClear)
			f.wsBarrier()
			requestTurn(p, op, 12, 4, true)
			f.noCreate()
			f.provider(f.cleared())
			f.wsBarrier()
			sendTurn(p, op, 13, 4, pcm)
			token := f.create(pcm)
			p.reply(14)
			finishEmptyResponse(f, p, op, "new-response", token)
		})
	}
}

func observeWriter(t *testing.T, f *realtimeFixture, ended <-chan string, p peer) {
	t.Helper()
	select {
	case address := <-ended:
		if address != p.c.LocalAddr().String() {
			t.Fatalf("wrong retired writer: %s", address)
		}
	case <-f.ctx.Done():
		t.Fatal("writer did not retire at the owner")
	}
}

func TestRealtimeInputDetachClearsActualStaging(t *testing.T) {
	ended := make(chan string, 4)
	f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) {
		c.writerSettled = func(conn net.Conn) { ended <- conn.RemoteAddr().String() }
	})
	a := realPeer(t, f.ln)
	op := beginOperation(a)
	f.watch(f.peers)
	pcmA, pcmB := testPCM(8, 13), testPCM(18, 71)
	requestTurn(a, op, 4, 1, false)
	sendInputFrame(a, op, 1, 0, pcmA)
	m := f.wsCommand("input_audio_buffer.append")
	if m["audio"] != base64.StdEncoding.EncodeToString(pcmA) {
		t.Fatal("A did not stage its PCM")
	}
	if err := a.c.(*net.TCPConn).CloseWrite(); err != nil {
		t.Fatal(err)
	}
	// Either observation can have arrived first. The callback is after
	// writerEnd processed, so B's busy here proves the independent clear gate.
	f.wsCommand("input_audio_buffer.clear")
	observeWriter(t, f, ended, a)
	b := f.replacementPeer()
	readyPeer(b, op)
	requestTurn(b, op, 4, 2, true)
	f.wsBarrier()
	f.noCreate()

	f.provider(f.cleared())
	f.wsBarrier()
	sendTurn(b, op, 5, 2, pcmB)
	f.commit(pcmB)
	requestTurn(b, op, 7, 3, true)
	f.noCreate()
	f.provider(f.committed("item-b"))
	b.reply(6)
	finishEmptyResponse(f, b, op, "response-b", f.responseCreate())
	f.wsBarrier()
	f.noCreate()
}

func TestRealtimeInputRetiredCommit(t *testing.T) {
	for _, detach := range []bool{false, true} {
		t.Run(fmt.Sprintf("detach=%t", detach), func(t *testing.T) {
			ended := make(chan string, 4)
			f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) {
				c.writerSettled = func(conn net.Conn) { ended <- conn.RemoteAddr().String() }
			})
			a := realPeer(t, f.ln)
			op := beginOperation(a)
			f.watch(f.peers)
			pcm := testPCM(8, 13)
			sendTurn(a, op, 4, 1, pcm)
			f.commit(pcm)
			b := a
			if detach {
				if err := a.c.(*net.TCPConn).CloseWrite(); err != nil {
					t.Fatal(err)
				}
				observeWriter(t, f, ended, a)
				b = f.replacementPeer()
				readyPeer(b, op)
			} else {
				a.send(object{"type": "media_ready", "request_id": 6, "ready": false})
				expectInputReply(a, 5, "not_ready")
				a.reply(6)
				a.status(op, false, false)
				a.send(object{"type": "media_ready", "request_id": 7, "ready": true})
				a.reply(7)
				a.status(op, false, false)
			}
			requestTurn(b, op, 8, 2, true)
			f.provider(f.committed("retired-item"))
			f.provider(pilotFinal("retired-item", "retired"))
			f.wsBarrier()
			heartbeat(b)
			f.noCreate()
			sendTurn(b, op, 9, 2, pcm)
			f.commitAfterDeletes(pcm, "retired-item")
			f.provider(f.committed("accepted-item"))
			token := f.responseCreate()
			b.reply(10)
			finishEmptyResponse(f, b, op, "new-response", token)
			f.noCreate()
		})
	}
}

func TestRealtimeInputRetirementBeforeCreateDispatch(t *testing.T) {
	writerEntered, releaseWriter := make(chan struct{}), make(chan struct{})
	createEntered, releaseCreate := make(chan struct{}), make(chan struct{})
	writerDone := sync.OnceFunc(func() { close(releaseWriter) })
	createDone := sync.OnceFunc(func() { close(releaseCreate) })
	ended := make(chan string, 4)
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &firstWriteListener{Listener: ln, entered: writerEntered, release: releaseWriter}
	}, nil, func(c *serviceConfig) {
		c.writerSettled = func(conn net.Conn) { ended <- conn.RemoteAddr().String() }
		c.beforeProviderWrite = func(ctx context.Context, id providerActionID) bool {
			if id.kind == providerCreate && id.turn == 1 {
				close(createEntered)
				select {
				case <-releaseCreate:
				case <-ctx.Done():
					return false
				}
			}
			return true
		}
	})
	t.Cleanup(createDone)
	t.Cleanup(writerDone)
	a := realPeer(t, f.ln)
	op := beginOperation(a)
	f.watch(f.peers)
	pcm := testPCM(8, 13)
	sendTurn(a, op, 4, 1, pcm)
	f.commit(pcm)
	f.provider(f.committed("item-a"))
	for _, event := range []<-chan struct{}{writerEntered, createEntered} {
		select {
		case <-event:
		case <-f.ctx.Done():
			t.Fatal("expected independent create and TCP writer barriers")
		}
	}
	if err := a.c.(*net.TCPConn).CloseWrite(); err != nil {
		t.Fatal(err)
	}
	b := f.replacementPeer()
	readyPeer(b, op)
	createDone()
	requestTurn(b, op, 4, 2, true)
	f.wsBarrier()
	f.noCreate()
	writerDone()
	observeWriter(t, f, ended, a)
	request := 5
	f.awaitAdmission(b, op, request)
	sendInputFrame(b, op, 2, 0, pcm)
	endInput(b, op, request+1, 2, len(pcm)/2)
	token := f.create(pcm)
	b.reply(request + 1)
	finishEmptyResponse(f, b, op, "response-b", token)
	f.noCreate()
}

func TestRealtimeInputMissingOrRejectedSettlement(t *testing.T) {
	for _, kind := range []string{"commit", "clear", "append"} {
		for _, rejection := range []bool{false, true} {
			if kind == "append" && !rejection {
				continue
			}
			t.Run(fmt.Sprintf("%s/rejected=%t", kind, rejection), func(t *testing.T) {
				f := newRealtimeFixture(t, nil)
				p := realPeer(t, f.ln)
				op := beginOperation(p)
				f.watch(f.peers)
				pcm := testPCM(8, 13)
				requestTurn(p, op, 4, 1, false)
				sendInputFrame(p, op, 1, 0, pcm)
				action := f.wsCommand("input_audio_buffer.append")
				switch kind {
				case "commit":
					endInput(p, op, 5, 1, len(pcm)/2)
					action = f.wsCommand("input_audio_buffer.commit")
				case "clear":
					abortInput(p, op, 5, 1)
					p.reply(5)
					p.status(op, false, false)
					action = f.wsCommand("input_audio_buffer.clear")
				}
				if rejection {
					f.provider(providerCommandError(action))
				} else {
					requestTurn(p, op, 6, 2, true)
					heartbeat(p)
					f.deadline <- time.Now()
				}
				if kind == "commit" {
					expectInputReply(p, 5, "not_ready")
				}
				if kind == "append" {
					notice := p.read("input_aborted")
					if notice["utterance_id"] != float64(1) || notice["operation_id"] != op {
						t.Fatal(notice)
					}
					p.status(op, false, false)
				}
				p.status(nil, false, false)
				f.expectClosed()
				_ = writeRealtime(f.ctx, f.wire, f.committed("late"))
				heartbeat(p)
				p.send(object{"type": "start", "request_id": 8})
				fresh := p.reply(8)["operation_id"]
				if fresh == nil || fresh == op {
					t.Fatal("fresh Start did not replace lost operation")
				}
				p.status(fresh, false, false)
				f.commands = make(chan object, 32)
				f.watch(f.peers)
				sendTurn(p, fresh, 9, 1, pcm)
				token := f.create(pcm)
				p.reply(10)
				finishEmptyResponse(f, p, fresh, "fresh-response", token)
			})
		}
	}
}

func TestRealtimeInputUnsentActionsRecoverAfterClear(t *testing.T) {
	for _, kind := range []providerActionKind{providerCommit, providerAppend} {
		t.Run(fmt.Sprint(kind), func(t *testing.T) {
			f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) {
				c.beforeProviderWrite = func(_ context.Context, id providerActionID) bool {
					return id.turn != 1 || id.kind != kind || (kind == providerAppend && id.appendIndex == 1)
				}
			})
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			pcm := testPCM(9, 13)
			requestTurn(p, op, 4, 1, false)
			sendInputFrame(p, op, 1, 0, pcm)
			f.wsCommand("input_audio_buffer.append")
			if kind == providerCommit {
				endInput(p, op, 5, 1, len(pcm)/2)
				expectInputReply(p, 5, "not_ready")
			} else {
				sendInputFrame(p, op, 1, len(pcm)/2, pcm)
				m := p.read("input_aborted")
				if m["operation_id"] != op || m["utterance_id"] != float64(1) {
					t.Fatal(m)
				}
				p.status(op, false, false)
				sendInputFrame(p, op, 1, len(pcm), pcm)
				endInput(p, op, 5, 1, 3*len(pcm)/2)
				expectInputReply(p, 5, "stale")
			}
			f.wsCommand("input_audio_buffer.clear")
			requestTurn(p, op, 6, 2, true)
			f.wsBarrier()
			f.noCreate()
			f.provider(f.cleared())
			f.wsBarrier()
			if kind == providerCommit {
				p.status(op, false, false)
			}
			sendTurn(p, op, 7, 2, pcm)
			token := f.create(pcm)
			p.reply(8)
			finishEmptyResponse(f, p, op, "recovered", token)
		})
	}
}

func pilotFinal(item, text string) object {
	return object{"type": "conversation.item.input_audio_transcription.completed", "item_id": item, "content_index": 0, "transcript": text}
}

func expectPilotFinal(p peer, op any, text string) {
	p.t.Helper()
	m := p.read("transcript")
	if len(m) != 5 || m["operation_id"] != op || m["speaker"] != "pilot" || m["final"] != true || m["text"] != text {
		p.t.Fatal(m)
	}
}

func TestRealtimeInputPilotFinalAssociation(t *testing.T) {
	f := newRealtimeFixture(t, nil)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	pcm := testPCM(8, 13)
	sendTurn(p, op, 4, 1, pcm)
	f.commit(pcm)
	f.provider(pilotFinal("unrelated", "wrong"))
	f.provider(pilotFinal("item-a", strings.Repeat("é", 4097)))
	bad := pilotFinal("item-a", "malformed")
	bad["transcript"] = false
	f.provider(bad)
	f.provider(object{"type": "conversation.item.input_audio_transcription.failed", "item_id": "item-a"})
	f.provider(pilotFinal("item-a", "A before acknowledgement"))
	f.wsBarrier()
	heartbeat(p)
	f.provider(f.committed("item-a"))
	p.reply(5)
	expectPilotFinal(p, op, "A before acknowledgement")
	finishEmptyResponse(f, p, op, "response-a", f.responseCreate())
	f.provider(pilotFinal("item-a", "duplicate"))
	f.wsBarrier()
	heartbeat(p)

	sendTurn(p, op, 6, 2, pcm)
	f.commit(pcm)
	f.provider(pilotFinal("item-a", "old"))
	f.provider(f.committed("item-b"))
	p.reply(7)
	finishEmptyResponse(f, p, op, "response-b", f.responseCreate())
	f.provider(pilotFinal("item-b", "B after response"))
	expectPilotFinal(p, op, "B after response")

	sendTurn(p, op, 8, 3, pcm)
	f.commit(pcm)
	f.provider(f.committed("item-c"))
	p.reply(9)
	finishEmptyResponse(f, p, op, "response-c", f.responseCreate())
	requestTurn(p, op, 10, 4, false)
	f.provider(pilotFinal("item-c", "C after next admission"))
	f.wsBarrier()
	heartbeat(p)
}

func TestRealtimePilotFinalRejectsMalformedSourceUnicode(t *testing.T) {
	for _, tc := range []struct {
		name, malformed, valid, want string
		provisional                  bool
	}{
		{name: "provisional-unpaired-high", malformed: `"\ud800"`, valid: `"\ufffd � \ud83d\ude80"`, want: "� � 🚀", provisional: true},
		{name: "settled-unpaired-low", malformed: `"\udc00"`, valid: `""`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newRealtimeFixture(t, nil)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			pcm := testPCM(11, 13)
			sendTurn(p, op, 4, 1, pcm)
			f.commit(pcm)
			const item = "pilot-item"
			ack := func() {
				f.provider(f.committed(item))
				p.reply(5)
			}
			if !tc.provisional {
				ack()
			}
			for _, transcript := range []string{tc.malformed, tc.valid} {
				frame := pilotFinal(item, "")
				frame["transcript"] = json.RawMessage(transcript)
				f.provider(frame)
			}
			if tc.provisional {
				ack()
			}
			expectPilotFinal(p, op, tc.want)
			finishEmptyResponse(f, p, op, "reply-after-final", f.responseCreate())
			f.provider(pilotFinal(item, "duplicate"))
			f.wsBarrier()
			heartbeat(p)
		})
	}
}

func TestRealtimeInputDeadlineCoversUnsentCommit(t *testing.T) {
	for _, reason := range []string{"owner-timer", "before-write", "at-claim"} {
		t.Run(reason, func(t *testing.T) {
			entered, release := make(chan struct{}), make(chan struct{})
			done := sync.OnceFunc(func() { close(release) })
			var advance atomic.Bool
			var claimClock atomic.Int32
			f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) {
				c.inputNow = func() time.Time {
					now := time.Now()
					if claimClock.CompareAndSwap(1, 2) {
						return now
					}
					if claimClock.CompareAndSwap(2, 0) || advance.Load() {
						return now.Add(inputTimeout + time.Second)
					}
					return now
				}
				c.beforeProviderWrite = func(ctx context.Context, id providerActionID) bool {
					if id.turn == 1 && id.kind == providerCommit {
						close(entered)
						select {
						case <-release:
						case <-ctx.Done():
							return false
						}
					}
					return true
				}
			})
			t.Cleanup(done)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			pcm := testPCM(11, 13)
			sendTurn(p, op, 4, 1, pcm)
			f.wsCommand("input_audio_buffer.append")
			requireSignal(t, f.ctx, entered, "commit at pre-send barrier")
			f.provider(f.committed("unsolicited-item"))
			f.wsBarrier()
			heartbeat(p)
			f.noCreate()
			switch reason {
			case "owner-timer":
				f.deadline <- time.Now()
			case "before-write":
				// The cutoff has passed, but the owner's timer has not become
				// readable. The transport must refuse to begin the commit.
				advance.Store(true)
				done()
			case "at-claim":
				// The first clock sample passes the preflight check. The next
				// sample reaches the cutoff at the dispatch claim, with the
				// owner timer still silent. A commit here would be the first
				// unexpected frame instead of the recovery clear.
				claimClock.Store(1)
				done()
				f.wsCommand("input_audio_buffer.clear")
			}
			expectInputReply(p, 5, "not_ready")
			requestTurn(p, op, 6, 2, true)
			done()
			if reason != "at-claim" {
				f.wsCommand("input_audio_buffer.clear")
			}
			f.provider(f.cleared())
			f.wsBarrier()
			p.status(op, false, false)
			sendTurn(p, op, 7, 2, pcm)
			f.commit(pcm)
			// A previously observed unsolicited item cannot settle a later
			// commit, even when the server event ID is different.
			f.provider(f.committed("unsolicited-item"))
			f.wsBarrier()
			requestTurn(p, op, 9, 3, true)
			f.noCreate()
			f.provider(f.committed("valid-item"))
			p.reply(8)
			finishEmptyResponse(f, p, op, "recovered-response", f.responseCreate())
		})
	}
}
func requireSignal(t *testing.T, ctx context.Context, ch <-chan struct{}, description string) {
	t.Helper()
	select {
	case <-ch:
	case <-ctx.Done():
		t.Fatalf("did not observe %s", description)
	}
}

func TestRealtimeInputEarlyACKCannotAcquireDispatch(t *testing.T) {
	for _, kind := range []providerActionKind{providerCommit, providerClear} {
		t.Run(fmt.Sprint(kind), func(t *testing.T) {
			writeEntered, allowWrite := make(chan struct{}), make(chan struct{})
			factReceived, forwardFact := make(chan struct{}), make(chan struct{})
			resumeWrite := sync.OnceFunc(func() { close(allowWrite) })
			resumeFacts := sync.OnceFunc(func() { close(forwardFact) })
			var heldKind providerFactKind
			if kind == providerCommit {
				heldKind = factCommitted
			} else {
				heldKind = factCleared
			}
			holdFirstFact := sync.OnceFunc(func() { close(factReceived) })
			f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) {
				c.beforeProviderWrite = func(ctx context.Context, id providerActionID) bool {
					if id.turn != 1 || id.kind != kind {
						return true
					}
					close(writeEntered)
					select {
					case <-allowWrite:
						return true
					case <-ctx.Done():
						return false
					}
				}
				c.beforeProviderFact = func(ctx context.Context, f providerFact) {
					if f.kind == heldKind {
						holdFirstFact()
						select {
						case <-forwardFact:
						case <-ctx.Done():
						}
					}
				}
			})
			t.Cleanup(resumeWrite)
			t.Cleanup(resumeFacts)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			pcm := testPCM(9, 19)
			requestTurn(p, op, 4, 1, false)
			sendInputFrame(p, op, 1, 0, pcm)
			f.wsCommand("input_audio_buffer.append")
			if kind == providerCommit {
				endInput(p, op, 5, 1, len(pcm)/2)
			} else {
				abortInput(p, op, 5, 1)
				p.reply(5)
				p.status(op, false, false)
			}
			requireSignal(t, f.ctx, writeEntered, "actual provider write held before dispatch")
			if kind == providerCommit {
				f.provider(f.committed("early-item"))
			} else {
				f.provider(f.cleared())
			}
			requireSignal(t, f.ctx, factReceived, "ACK received by WS adapter before dispatch")
			resumeWrite()
			if kind == providerCommit {
				f.wsCommand("input_audio_buffer.commit")
			} else {
				f.wsCommand("input_audio_buffer.clear")
			}
			resumeFacts()
			f.wsBarrier()
			requestTurn(p, op, 6, 2, true)
			f.noCreate()
			if kind == providerCommit {
				f.provider(f.committed("actual-item"))
				p.reply(5)
				finishEmptyResponse(f, p, op, "response-a", f.responseCreate())
			} else {
				f.provider(f.cleared())
				f.wsBarrier()
				sendTurn(p, op, 7, 2, pcm)
				token := f.create(pcm)
				p.reply(8)
				finishEmptyResponse(f, p, op, "response-b", token)
			}
		})
	}
}

func TestRealtimeInputReadyDeadlineBeatsWaitingACK(t *testing.T) {
	for _, kind := range []providerActionKind{providerCommit, providerClear} {
		t.Run(fmt.Sprint(kind), func(t *testing.T) {
			ownerPaused, resumeOwner := make(chan struct{}), make(chan struct{})
			factReceived := make(chan struct{})
			release := sync.OnceFunc(func() { close(resumeOwner) })
			pauseFirstWriterEnd := sync.OnceFunc(func() {
				close(ownerPaused)
				<-resumeOwner
			})
			f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) {
				c.writerSettled = func(net.Conn) { pauseFirstWriterEnd() }
				c.beforeProviderFact = func(_ context.Context, f providerFact) {
					if f.kind == factCommitted || f.kind == factCleared {
						close(factReceived)
					}
				}
			})
			t.Cleanup(release)
			a := realPeer(t, f.ln)
			op := beginOperation(a)
			f.watch(f.peers)
			pcm := testPCM(9, 19)
			requestTurn(a, op, 4, 1, false)
			sendInputFrame(a, op, 1, 0, pcm)
			f.wsCommand("input_audio_buffer.append")
			if kind == providerCommit {
				endInput(a, op, 5, 1, len(pcm)/2)
				f.wsCommand("input_audio_buffer.commit")
			} else {
				abortInput(a, op, 5, 1)
				a.reply(5)
				a.status(op, false, false)
				f.wsCommand("input_audio_buffer.clear")
			}
			if err := a.c.(*net.TCPConn).CloseWrite(); err != nil {
				t.Fatal(err)
			}
			requireSignal(t, f.ctx, ownerPaused, "serialized owner at actual writer settlement")
			f.deadline <- time.Now()
			if kind == providerCommit {
				f.provider(f.committed("late"))
			} else {
				f.provider(f.cleared())
			}
			requireSignal(t, f.ctx, factReceived, "late ACK ready to be forwarded")
			release()
			f.expectClosed()
			b := f.replacementPeer()
			readyPeer(b, nil)
			heartbeat(b)
		})
	}
}
