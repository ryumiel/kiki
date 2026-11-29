package voice

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"net/http/httputil"
	"net/url"
	"os"
	"strconv"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

type lifecycleFixture struct {
	route       *DCSRoute
	selected    atomic.Int32
	seat        atomic.Bool
	streams     chan context.CancelFunc
	first       coreBinding
	replacement coreBinding
}

func newLifecycleFixture(t *testing.T) *lifecycleFixture {
	t.Helper()
	binary := os.Getenv("KIKI_RIO_TEST_CORE")
	if binary == "" {
		t.Skip("set KIKI_RIO_TEST_CORE for lifecycle checks against the native fixture")
	}
	a := nativeDCSFixture(t, binary, "ready")
	b := nativeDCSFixture(t, binary, "ready")
	first, err := a.readContext(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	second, err := b.readContext(context.Background())
	if err != nil || first.Binding.sameMission(second.Binding) {
		t.Fatalf("expected distinct native Core instances: %v", err)
	}
	fixture := &lifecycleFixture{first: first.Binding, replacement: second.Binding, streams: make(chan context.CancelFunc, 4)}
	var state, control [2]*httputil.ReverseProxy
	for i, route := range []*DCSRoute{a, b} {
		httpURL, _ := url.Parse(route.state)
		wsURL, _ := url.Parse("http" + strings.TrimPrefix(route.control, "ws"))
		state[i] = httputil.NewSingleHostReverseProxy(httpURL)
		control[i] = httputil.NewSingleHostReverseProxy(wsURL)
		state[i].ModifyResponse = fixture.shiftSeat
	}
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		i := fixture.selected.Load()
		if strings.EqualFold(r.Header.Get("Upgrade"), "websocket") {
			control[i].ServeHTTP(w, r)
			return
		}
		if r.URL.Path == "/v1/stream" {
			ctx, cancel := context.WithCancel(r.Context())
			defer cancel()
			select {
			case fixture.streams <- cancel:
			case <-ctx.Done():
				return
			}
			state[i].ServeHTTP(w, r.WithContext(ctx))
			return
		}
		state[i].ServeHTTP(w, r)
	}))
	t.Cleanup(server.Close)
	fixture.route, err = NewDCSRoute("ws"+strings.TrimPrefix(server.URL, "http"), server.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	return fixture
}

func (f *lifecycleFixture) shiftSeat(response *http.Response) error {
	path := response.Request.URL.Path
	if !f.seat.Load() || response.StatusCode != 200 || path != "/v1/state" && path != "/v1/context/snapshot" {
		return nil
	}
	var wire object
	if err := json.NewDecoder(response.Body).Decode(&wire); err != nil {
		return err
	}
	response.Body.Close()
	owner := wire
	if path == "/v1/state" {
		owner = wire["context"].(object)
	}
	binding := owner["binding"].(object)
	binding["player_revision"] = binding["player_revision"].(float64) + 1
	raw, err := json.Marshal(wire)
	if err != nil {
		return err
	}
	response.Body = io.NopCloser(bytes.NewReader(raw))
	response.ContentLength = int64(len(raw))
	response.Header.Set("Content-Length", strconv.Itoa(len(raw)))
	return nil
}

func lifecycleVoice(t *testing.T, route *DCSRoute, configure func(*serviceConfig)) (*realtimeFixture, peer, any) {
	t.Helper()
	f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) {
		c.mode, c.dcs = "dcs", route
		if configure != nil {
			configure(c)
		}
	})
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	return f, p, op
}

func finishDCSNoTool(f *realtimeFixture, p peer, op any, create object, id string) {
	f.t.Helper()
	f.provider(responseCreated(id, create["metadata"].(object)["turn"].(string)))
	f.provider(object{"type": "response.done", "response": object{"id": id, "status": "completed", "output": []object{}}})
	p.status(op, false, false)
}

func expectDCSOperationRetired(f *realtimeFixture, p peer) {
	f.t.Helper()
	for {
		status := p.read("status")
		if status["operation_id"] == nil {
			if status["reason"] != "context_changed" {
				f.t.Fatalf("unexpected operation retirement: %v", status)
			}
			break
		}
		if status["reason"] != "context_changed" {
			f.t.Fatalf("unexpected status while retiring: %v", status)
		}
	}
	select {
	case m, open := <-f.commands:
		if open {
			f.t.Fatalf("unexpected continuation after mission replacement: %v", m)
		}
	case <-f.ctx.Done():
		f.t.Fatal("old provider session did not close")
	}
}

func TestDCSIdleMissionReplacementEndsOperation(t *testing.T) {
	core := newLifecycleFixture(t)
	f, p, op := lifecycleVoice(t, core.route, nil)
	create := dcsTestTurn(f, p, op, 4, 1, nil)
	finishDCSNoTool(f, p, op, create, "old-mission")
	select {
	case disconnect := <-core.streams:
		core.selected.Store(1)
		disconnect()
	case <-f.ctx.Done():
		t.Fatal("context stream did not connect")
	}
	expectDCSOperationRetired(f, p)
	p.send(object{"type": "start", "request_id": 6})
	if next := p.reply(6)["operation_id"]; next == op || next == nil {
		t.Fatalf("fresh Start did not create a new operation: %v", next)
	}
	p.read("status")
}

func TestDCSReplacementBetweenCommitAndAck(t *testing.T) {
	core := newLifecycleFixture(t)
	f, p, op := lifecycleVoice(t, core.route, nil)
	requestTurn(p, op, 4, 1, false)
	pcm := testPCM(8, 13)
	sendInputFrame(p, op, 1, 0, pcm)
	endInput(p, op, 5, 1, len(pcm)/2)
	installed, _ := dcsCommit(f, pcm).(string)
	if !strings.Contains(installed, *core.first.Mission) || strings.Contains(installed, *core.replacement.Mission) {
		t.Fatalf("wrong binding installed before commit: %s", installed)
	}
	// Only subsequent HTTP/control requests use the replacement. The SSE
	// connection remains on the first Core while its provider ACK is released.
	core.selected.Store(1)
	f.provider(f.committed("committed-under-first-core"))
	p.reply(5)
	expectDCSOperationRetired(f, p)
}

func TestDCSStaleReadAtContinuationWriter(t *testing.T) {
	core := newLifecycleFixture(t)
	waiting := make(chan struct{})
	release := make(chan struct{})
	var creates int
	f, p, op := lifecycleVoice(t, core.route, func(c *serviceConfig) {
		c.beforeProviderWrite = func(ctx context.Context, id providerActionID) bool {
			if id.kind == providerCreate {
				creates++
				if creates == 2 {
					close(waiting)
					select {
					case <-release:
					case <-ctx.Done():
						return false
					}
				}
			}
			return true
		}
	})
	create := dcsTestTurn(f, p, op, 4, 1, nil)
	proposeDCSTool(f, create["metadata"].(object)["turn"].(string), "seat-stale", "query_flight_state", `{}`)
	select {
	case <-waiting:
	case <-f.ctx.Done():
		t.Fatal("read result did not reach the writer barrier")
	}
	core.seat.Store(true)
	close(release)
	if status := p.read("status"); status["reason"] != "context_changed" || status["operation_id"] != op {
		t.Fatalf("seat change did not retire only the turn: %v", status)
	}
	f.noCreate()
	create = dcsTestTurn(f, p, op, 6, 2, nil, "call-item-seat-stale")
	if instructions := create["instructions"].(string); !strings.Contains(instructions, `"player_revision":2`) {
		t.Fatalf("fresh turn lacked the replacement seat binding: %s", instructions)
	}
	finishDCSNoTool(f, p, op, create, "same-discussion")
}

func TestDCSCoreActionResultAtRetirement(t *testing.T) {
	for _, alreadySent := range []bool{false, true} {
		name := "early context rejection"
		if alreadySent {
			name = "already sent action survives End"
		}
		t.Run(name, func(t *testing.T) {
			exerciseDCSActionRetirement(t, alreadySent)
		})
	}
}

func exerciseDCSActionRetirement(t *testing.T, alreadySent bool) {
	t.Helper()
	gotTrace := make(chan any, 1)
	settle := make(chan struct{})
	snapshot := object{"observation_id": "fixture:1", "binding": object{"core_instance_id": "fixture", "mission_id": "original", "generation": 1, "player_revision": 1}, "lifecycle": object{"status": "active"}}
	var toolWrites atomic.Int32
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/v1/state":
			json.NewEncoder(w).Encode(object{"context": snapshot})
		case "/v1/context/snapshot":
			json.NewEncoder(w).Encode(snapshot)
		case "/v1/stream":
			testContextStream(w, r, snapshot)
		case "/":
			ws, err := websocket.Accept(w, r, nil)
			if err != nil {
				return
			}
			defer ws.CloseNow()
			ctx, stop := context.WithTimeout(r.Context(), 2*time.Second)
			defer stop()
			if _, err := coreRead(ctx, ws); err != nil {
				return
			}
			writeJSONMessage(ctx, ws, object{"type": "handshake", "version": coreVersion, "role": "core"})
			probe, err := coreRead(ctx, ws)
			if err != nil {
				return
			}
			writeJSONMessage(ctx, ws, object{"type": "health_ack", "timestamp": probe["timestamp"]})
			req, err := coreRead(ctx, ws)
			if err != nil || req["type"] != "tool_request" {
				return
			}
			toolWrites.Add(1)
			trace := req["payload"].(object)["trace_id"]
			if alreadySent {
				gotTrace <- trace
				select {
				case <-settle:
				case <-ctx.Done():
					return
				}
				writeJSONMessage(ctx, ws, object{"type": "tool_response", "payload": object{
					"version": coreVersion, "trace_id": trace, "outcome": "executed", "executed": true,
				}})
				return
			}
			writeJSONMessage(ctx, ws, object{"type": "tool_response", "payload": object{
				"version": coreVersion, "trace_id": trace, "outcome": "blocked", "executed": false, "blocked_reason": "context_changed",
			}})
		}
	}))
	t.Cleanup(core.Close)
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	f, p, op := lifecycleVoice(t, route, nil)
	create := dcsTestTurn(f, p, op, 4, 1, nil)
	proposeDCSTool(f, create["metadata"].(object)["turn"].(string), "early", "execute_comm", `{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}`)
	if alreadySent {
		var trace any
		select {
		case trace = <-gotTrace:
		case <-f.ctx.Done():
			t.Fatal("missing initial Core write")
		}
		p.send(object{"type": "end", "request_id": 6, "operation_id": op})
		p.reply(6)
		p.status(nil, false, false)
		close(settle)
		outcome := p.read("outcome")["record"].(object)
		if outcome["operation_id"] != op || outcome["trace_id"] != trace || outcome["result"] != "executed" || toolWrites.Load() != 1 {
			t.Fatalf("already-sent result lost its original authority: %v, writes %d", outcome, toolWrites.Load())
		}
		p.send(object{"type": "outcomes", "request_id": 7, "operation_id": op})
		if retention := p.read("outcomes_snapshot")["retention"]; retention != "retained" {
			t.Fatalf("old operation's outcome was not retained: %v", retention)
		}
		f.noCreate()
		return
	}
	outcome := p.read("outcome")["record"].(object)
	if outcome["operation_id"] != op || outcome["reason"] != "context_changed" || outcome["result"] != "rejected" || toolWrites.Load() != 1 {
		t.Fatalf("missing or repeated correlated outcome: %v, writes %d", outcome, toolWrites.Load())
	}
	if status := p.read("status"); status["reason"] != "context_changed" || status["operation_id"] != op {
		t.Fatalf("early rejection did not retire only the turn: %v", status)
	}
	f.noCreate()
}

func TestDCSContextGapResynchronizes(t *testing.T) {
	first := object{"observation_id": "fixture:1", "binding": object{
		"core_instance_id": "fixture", "mission_id": "original", "generation": 1, "player_revision": 1,
	}, "lifecycle": object{"status": "active"}}
	second := object{"observation_id": "fixture:2", "binding": object{
		"core_instance_id": "fixture", "mission_id": "original", "generation": 1, "player_revision": 2,
	}, "lifecycle": object{"status": "active"}}
	var subsequent atomic.Bool
	gap := make(chan struct{})
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/v1/context/snapshot":
			if subsequent.Load() {
				json.NewEncoder(w).Encode(second)
			} else {
				json.NewEncoder(w).Encode(first)
			}
		case "/v1/stream":
			w.Header().Set("Content-Type", "text/event-stream")
			if subsequent.Load() {
				writeTestContextEvent(w, second, 3)
			} else {
				writeTestContextEvent(w, first, 1)
				select {
				case <-gap:
					subsequent.Store(true)
					writeTestContextEvent(w, second, 3)
				case <-r.Context().Done():
				}
			}
			<-r.Context().Done()
		}
	}))
	defer core.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	observations := make(chan *coreContext, 8)
	initial := make(chan struct{})
	go route.watchContext(ctx, initial, func(c *coreContext) bool {
		select {
		case observations <- c:
			return true
		case <-ctx.Done():
			return false
		}
	})
	next := func() *coreContext {
		t.Helper()
		select {
		case observation := <-observations:
			return observation
		case <-ctx.Done():
			t.Fatal("missing lifecycle observation")
			return nil
		}
	}
	for range 2 {
		if c := next(); c == nil || c.Binding.Revision != 1 {
			t.Fatalf("missing verified initial context: %v", c)
		}
	}
	close(gap)
	if next() != nil {
		t.Fatal("stream gap adopted the unverified replacement")
	}
	if c := next(); c == nil || c.Binding.Revision != 2 {
		t.Fatalf("snapshot did not resynchronize the player revision: %v", c)
	}
}

func TestDCSIdleHealthRefreshesWithoutToolDispatch(t *testing.T) {
	core := newLifecycleFixture(t)
	f, p, op := lifecycleVoice(t, core.route, nil)
	stale := time.Now().Add(-2 * providerIOTimeout).UnixNano()
	core.route.readyAt.Store(stale)
	tick := time.NewTicker(15 * time.Millisecond)
	defer tick.Stop()
	deadline := time.NewTimer(3 * time.Second)
	defer deadline.Stop()
	for core.route.readyAt.Load() <= stale {
		select {
		case <-tick.C:
		case <-deadline.C:
			t.Fatal("idle operation did not renew Core control readiness")
		}
	}
	p.send(object{"type": "media_ready", "request_id": 4, "ready": true})
	p.reply(4)
	status := p.read("status")
	if status["operation_id"] != op || status["core"] != "ready" {
		t.Fatalf("healthy Core was reported unavailable during an idle operation: %v", status)
	}
	f.noCreate()
}
