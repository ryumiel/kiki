package voice

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/http/httputil"
	"net/url"
	"os"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
)

type lifecycleFixture struct {
	useFixtureStream  atomic.Bool
	fixtureSnapshots  chan object
	querySeatMode     atomic.Int32
	queryCount        atomic.Int32
	toolCalls         atomic.Int32
	referenceRevision uint64
	route             *DCSRoute
	selected          atomic.Int32
	seat              atomic.Bool
	laterObservation  atomic.Bool
	radioStale        atomic.Bool
	streams           chan context.CancelFunc
	// Outage-only tests leave the stream suspended through teardown. A
	// recovery test releases it after verifying the interrupted state.
	reconnect   chan struct{}
	first       coreBinding
	replacement coreBinding
}

func newLifecycleFixture(t *testing.T, counters ...*atomic.Int32) *lifecycleFixture {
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
	if err != nil || first.Binding.SameMission(second.Binding) {
		t.Fatalf("expected distinct native Core instances: %v", err)
	}
	fixture := &lifecycleFixture{first: first.Binding, replacement: second.Binding, streams: make(chan context.CancelFunc, 4), fixtureSnapshots: make(chan object, 1), referenceRevision: first.ReferenceRevision}
	fixture.reconnect = make(chan struct{}, 1)
	var state, control [2]*httputil.ReverseProxy
	routes := [2]*DCSRoute{a, b}
	for i, route := range routes {
		httpURL, _ := url.Parse(route.state)
		wsURL, _ := url.Parse("http" + strings.TrimPrefix(route.control, "ws"))
		state[i] = httputil.NewSingleHostReverseProxy(httpURL)
		control[i] = httputil.NewSingleHostReverseProxy(wsURL)
		state[i].ModifyResponse = fixture.shiftSeat
	}
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		i := fixture.selected.Load()
		if r.URL.Path == "/v1/tools/call" && r.Method == http.MethodPost && len(counters) != 0 {
			counters[0].Add(1)
		}
		if strings.EqualFold(r.Header.Get("Upgrade"), "websocket") {
			control[i].ServeHTTP(w, r)
			return
		}
		if r.URL.Path == "/v1/stream" {
			if fixture.useFixtureStream.Load() {
				if r.Header.Get("Authorization") != "Bearer "+fixtureToken {
					http.Error(w, "fixture authentication required", http.StatusUnauthorized)
					return
				}
				var snapshot object
				if a.readJSON(r.Context(), "/v1/context/snapshot", nil, maxLine, &snapshot) != nil {
					http.Error(w, "native snapshot unavailable", http.StatusServiceUnavailable)
					return
				}
				w.Header().Set("Content-Type", "text/event-stream")
				writeTestContextEvent(w, snapshot, 0)
				for sequence := 1; ; sequence++ {
					select {
					case next := <-fixture.fixtureSnapshots:
						writeTestContextEvent(w, next, sequence)
					case <-r.Context().Done():
						return
					}
				}
			}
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
	fixture.route.reconnect = fixture.reconnect
	return fixture
}

func (f *lifecycleFixture) shiftSeat(response *http.Response) error {
	path := response.Request.URL.Path
	if path == "/v1/tools/call" {
		f.toolCalls.Add(1)
	}
	if path == "/v1/tools/call" && f.querySeatMode.Load() != 0 && response.StatusCode == http.StatusOK {
		return f.shiftMissionQuery(response)
	}
	if (!f.seat.Load() && !f.laterObservation.Load() && !f.radioStale.Load()) || response.StatusCode != 200 || path != "/v1/state" && path != "/v1/context/snapshot" && path != "/v1/tools" {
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
	if path == "/v1/tools" {
		if f.seat.Load() {
			binding := owner["binding"].(object)["mission"].(object)
			binding["player_revision"] = binding["player_revision"].(float64) + 1
		}
		raw, err := json.Marshal(wire)
		if err != nil {
			return err
		}
		response.Body = io.NopCloser(bytes.NewReader(raw))
		response.ContentLength = int64(len(raw))
		response.Header.Set("Content-Length", strconv.Itoa(len(raw)))
		return nil
	}
	binding := owner["binding"].(object)
	if f.seat.Load() {
		binding["player_revision"] = binding["player_revision"].(float64) + 1
	}
	if f.laterObservation.Load() {
		owner["observation_id"] = "writer-observation-after-release"
	}
	if f.radioStale.Load() {
		validity := owner["observation_validity"].(object)
		validity["vaicom_state"] = validity["vaicom_state"].(string) + ":withdrawn"
		for _, entry := range owner["sources"].([]any) {
			source := entry.(object)
			if source["source_id"] == "vaicom_state" {
				source["stale"] = true
			}
		}
	}
	raw, err := json.Marshal(wire)
	if err != nil {
		return err
	}
	response.Body = io.NopCloser(bytes.NewReader(raw))
	response.ContentLength = int64(len(raw))
	response.Header.Set("Content-Length", strconv.Itoa(len(raw)))
	return nil
}

func fixtureOwnedListener(route *DCSRoute, wrap func(net.Listener) net.Listener) func(net.Listener) net.Listener {
	return func(listener net.Listener) net.Listener {
		return pilotOwnedListener{Listener: wrap(listener), ctx: context.Background(), client: route.client}
	}
}

func lifecycleVoice(t *testing.T, route *DCSRoute, configure func(*serviceConfig)) (*realtimeFixture, peer, any) {
	t.Helper()
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return pilotOwnedListener{Listener: ln, ctx: context.Background(), client: route.client}
	}, nil, func(c *serviceConfig) {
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

func lifecycleVoiceManual(t *testing.T, route *DCSRoute) (*realtimeFixture, peer, any) {
	t.Helper()
	f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) {
		c.mode, c.dcs = "dcs", route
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

func TestDCSIdleMissionReplacementPreservesOperation(t *testing.T) {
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
	if status := p.read("status"); status["operation_id"] != op || status["core"] != "unavailable" {
		t.Fatalf("stream interruption lost conversation: %v", status)
	}
	core.reconnect <- struct{}{}
	if status := p.read("status"); status["operation_id"] != op || status["core"] == "unavailable" {
		t.Fatalf("replacement context did not restore the same conversation: %v", status)
	}
	create = dcsTestTurn(f, p, op, 6, 2, nil)
	if instructions := create["instructions"].(string); !strings.Contains(instructions, *core.replacement.Mission) {
		t.Fatalf("next turn did not use replacement context: %s", instructions)
	}
	finishDCSNoTool(f, p, op, create, "replacement-mission")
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
	create := f.wsCommand("response.create")["response"].(object)
	if tools, _ := create["tools"].([]any); len(withoutRealTimerTools(tools)) != 0 {
		t.Fatalf("old pilot turn acquired replacement flight authority: %v", tools)
	}
	finishDCSNoTool(f, p, op, create, "interrupted-mission")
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
	create = dcsTestTurn(f, p, op, 6, 2, nil, "call-item-seat-stale", "pilot-1")
	if instructions := create["instructions"].(string); !strings.Contains(instructions, `"player_revision":2`) {
		t.Fatalf("fresh turn lacked the replacement seat binding: %s", instructions)
	}
	finishDCSNoTool(f, p, op, create, "same-discussion")
}

func TestDCSCoreActionResultAtRetirement(t *testing.T) {
	for _, scenario := range []string{"early", "end", "media_revocation"} {
		t.Run(scenario, func(t *testing.T) { exerciseDCSActionRetirement(t, scenario) })
	}
}

func exerciseDCSActionRetirement(t *testing.T, scenario string) {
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
		case "/v1/tools":
			json.NewEncoder(w).Encode(object{
				"binding": object{"instance": "fixture", "mission": object{"mission": "original", "generation": 1, "player_revision": 1}},
				"tools":   []object{{"id": "execute_comm", "readOnly": false, "tool": coremodule.ActionToolDescriptors[0]}},
			})
		case "/v1/tools/call":
			var request object
			if json.NewDecoder(r.Body).Decode(&request) != nil || request["name"] != "execute_comm" {
				http.Error(w, "invalid action", http.StatusBadRequest)
				return
			}
			toolWrites.Add(1)
			trace := request["trace_id"]
			if scenario != "early" {
				gotTrace <- trace
				select {
				case <-settle:
				case <-r.Context().Done():
					return
				}
				if scenario == "end" {
					json.NewEncoder(w).Encode(object{"version": coreVersion, "trace_id": trace, "outcome": "executed", "executed": true})
					return
				}
			}
			w.WriteHeader(http.StatusConflict)
			json.NewEncoder(w).Encode(object{"error": object{"code": "BINDING_CHANGED"}})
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
			_, _ = coreRead(ctx, ws)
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
	if scenario == "end" {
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
	if scenario == "media_revocation" {
		select {
		case <-gotTrace:
		case <-f.ctx.Done():
			t.Fatal("missing initial Core write")
		}
		p.send(object{"type": "media_ready", "request_id": 6, "ready": false})
		p.reply(6)
		p.status(op, false, false)
		close(settle)
	}
	outcome := p.read("outcome")["record"].(object)
	if outcome["operation_id"] != op || outcome["reason"] != "context_changed" || outcome["result"] != "rejected" || toolWrites.Load() != 1 {
		t.Fatalf("missing or repeated correlated outcome: %v, writes %d", outcome, toolWrites.Load())
	}
	status := p.read("status")
	if status["reason"] == "core_health_changed" && scenario != "media_revocation" {
		status = p.read("status")
	}
	if status["reason"] != "context_changed" && status["reason"] != "core_health_changed" || status["operation_id"] != op {
		t.Fatalf("early rejection did not retire only the turn: %v", status)
	}
	f.noCreate()
	if scenario == "media_revocation" {
		p.send(object{"type": "media_ready", "request_id": 7, "ready": true})
		p.reply(7)
		p.status(op, false, false)
		successor := dcsTestTurn(f, p, op, 8, 2, nil, "call-item-early")
		tools, _ := successor["tools"].([]any)
		if len(withoutRealTimerTools(tools)) != 0 {
			t.Fatalf("retired action rejection did not fence the still-current Binding: %v", successor)
		}
	}
}

func TestDCSContextSubscriptionRecovers(t *testing.T) {
	for _, mode := range []string{"manual", "supervised"} {
		for _, fault := range []string{"disconnect", "sequence_gap", "resync_required"} {
			t.Run(mode+"/"+fault, func(t *testing.T) {
				checkContextRecovery(t, mode, fault)
			})
		}
	}
}

func checkContextRecovery(t *testing.T, mode, fault string) {
	first := object{"observation_id": "fixture:1", "binding": object{
		"core_instance_id": "fixture", "mission_id": "original", "generation": 1, "player_revision": 1,
	}, "lifecycle": object{"status": "active"}}
	second := object{"observation_id": "fixture:2", "binding": object{
		"core_instance_id": "fixture", "mission_id": "original", "generation": 1, "player_revision": 2,
	}, "lifecycle": object{"status": "active"}}
	var subsequent atomic.Bool
	gap := make(chan struct{})
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer "+fixtureToken {
			http.Error(w, "wrong credential", http.StatusUnauthorized)
			return
		}
		switch r.URL.Path {
		case "/v1/context/snapshot":
			if subsequent.Load() {
				json.NewEncoder(w).Encode(second)
			} else {
				json.NewEncoder(w).Encode(first)
			}
		case "/v1/stream":
			if r.URL.RawQuery != "subscribe=context" {
				t.Errorf("unexpected subscription %s", r.URL)
				http.Error(w, "expected context subscription", http.StatusBadRequest)
				return
			}
			w.Header().Set("Content-Type", "text/event-stream")
			if subsequent.Load() {
				writeTestContextEvent(w, second, 3)
			} else {
				writeTestContextEvent(w, first, 1)
				select {
				case <-gap:
					subsequent.Store(true)
					switch fault {
					case "disconnect":
						return
					case "sequence_gap":
						writeTestContextEvent(w, second, 3)
					case "resync_required":
						io.WriteString(w, "data: {\"type\":\"status\",\"payload\":{\"kind\":\"resync_required\"}}\n\n")
						w.(http.Flusher).Flush()
					}
				case <-r.Context().Done():
				}
			}
			<-r.Context().Done()
		}
	}))
	defer core.Close()
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	control := "ws" + strings.TrimPrefix(core.URL, "http")
	var route *DCSRoute
	var err error
	if mode == "supervised" {
		route, err = NewSupervisedDCSRoute(control, core.URL)
		if err == nil {
			route.client.Transport = core.Client().Transport
			route.streamClient.Transport = core.Client().Transport
		}
		ctx = context.WithValue(ctx, coreAttachmentContextKey{}, &integrationDCSConn{ctx: ctx, token: fixtureToken})
	} else {
		route, err = NewDCSRoute(control, core.URL, fixtureToken)
	}
	if err != nil {
		t.Fatal(err)
	}
	reconnect := make(chan struct{}, 1)
	route.reconnect = reconnect
	observations := make(chan *coreContext, 8)
	initial := make(chan struct{})
	go watchCoreContext(ctx, route, initial, func(c *coreContext) bool {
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
	reconnect <- struct{}{}
	for range 2 {
		if c := next(); c == nil || c.Binding.Revision != 2 {
			t.Fatalf("recovery snapshot or reconnected stream has wrong revision: %v", c)
		}
	}
}

func TestDCSIdleHealthRefreshesWithoutToolDispatch(t *testing.T) {
	core := newLifecycleFixture(t)
	tick, refreshed := make(chan time.Time, 1), make(chan struct{})
	stale := time.Now().Add(-2 * providerIOTimeout).UnixNano()
	f, p, op := lifecycleVoice(t, core.route, func(cfg *serviceConfig) {
		cfg.coreProbeTick = func(interval time.Duration) (<-chan time.Time, func()) {
			if interval != 2*time.Second {
				t.Errorf("unexpected health interval %s", interval)
			}
			return tick, func() {}
		}
		cfg.afterCoreProbe = func() { close(refreshed) }
	})
	core.route.readyAt.Store(stale)
	tick <- time.Now()
	ctx, cancel := context.WithTimeout(f.ctx, 3*time.Second)
	defer cancel()
	waitSignal(t, ctx, refreshed)
	if core.route.readyAt.Load() <= stale {
		t.Fatal("idle operation did not renew Core control readiness")
	}
	p.send(object{"type": "media_ready", "request_id": 4, "ready": true})
	for {
		raw, err := p.readRaw()
		if err != nil {
			t.Fatal(err)
		}
		var event object
		if err := json.Unmarshal(raw, &event); err != nil {
			t.Fatal(err)
		}
		if event["type"] == "reply" && event["request_id"] == float64(4) && event["result"] == "ok" {
			break
		}
		if event["type"] != "status" || event["reason"] != "core_health_changed" {
			t.Fatalf("unexpected readiness event: %v", event)
		}
	}
	status := p.read("status")
	if status["operation_id"] != op || status["core"] != "ready" {
		t.Fatalf("healthy Core was reported unavailable during an idle operation: %v", status)
	}
	f.noCreate()
}

func TestDCSUnverifiedEchoCannotExecuteInNativeCore(t *testing.T) {
	core := newLifecycleFixture(t)
	f, p, op := lifecycleVoiceManual(t, core.route)
	hint := object{"ptt_channel": object{
		"channel": "TX2", "radio_name": "SIMULATED UHF", "frequency_mhz": 265,
		"recipient": "Texaco", "recipient_type": "Radio", "recipient_category": "Tanker",
	}}
	create := dcsTestTurn(f, p, op, 4, 1, hint)
	instructions := create["instructions"].(string)
	if !strings.Contains(instructions, "Unverified routing hint") || !strings.Contains(instructions, "Texaco") {
		t.Fatalf("wire-compatible hint did not remain read-only: %s", instructions)
	}
	for _, tool := range create["tools"].([]any) {
		if strings.HasPrefix(tool.(object)["name"].(string), "execute_") {
			t.Fatalf("unverified attachment received an action tool: %v", tool)
		}
	}
	proposeDCSTool(f, create["metadata"].(object)["turn"].(string), "echo", "execute_comm",
		`{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}`)
	result := settleDCSTool(f, p, op, "echo", "Action unavailable.")
	if result["outcome"] != "rejected" || result["reason"] != "client_action_unavailable" || result["trace_id"] != nil {
		t.Fatalf("unverified hint or echo reached Core action dispatch: %v", result)
	}
}

func TestDCSSeatChangeDuringCommitPreservesOrdinaryInput(t *testing.T) {
	core := newLifecycleFixture(t)
	f, p, op := lifecycleVoice(t, core.route, nil)
	first := dcsTestTurn(f, p, op, 4, 1, nil)
	finishDCSNoTool(f, p, op, first, "completed-discussion")

	requestTurn(p, op, 6, 2, false)
	pcm := testPCM(8, 13)
	sendInputFrame(p, op, 2, 0, pcm)
	endInput(p, op, 7, 2, len(pcm)/2)
	dcsCommit(f, pcm)
	select {
	case disconnect := <-core.streams:
		core.seat.Store(true)
		disconnect()
	case <-f.ctx.Done():
		t.Fatal("context stream unavailable")
	}
	if status := p.read("status"); status["operation_id"] != op || status["core"] != "unavailable" {
		t.Fatalf("outage lost conversation: %v", status)
	}
	f.provider(f.committed("ordinary-seat-item"))
	p.reply(7)
	create := f.wsCommand("response.create")["response"].(object)
	finishDCSNoTool(f, p, op, create, "ordinary-discussion")
	core.reconnect <- struct{}{}
	if status := p.read("status"); status["operation_id"] != op || status["core"] != "ready" {
		t.Fatalf("seat did not resynchronize: %v", status)
	}
	replacement := dcsTestTurn(f, p, op, 8, 3, nil)
	finishDCSNoTool(f, p, op, replacement, "same-discussion")
}

func TestDCSWriterKeepsReleaseObservation(t *testing.T) {
	core := newLifecycleFixture(t)
	holding := make(chan struct{})
	release := make(chan struct{})
	f, p, op := lifecycleVoice(t, core.route, func(c *serviceConfig) {
		c.beforeProviderWrite = func(ctx context.Context, id providerActionID) bool {
			if id.kind != providerCommit {
				return true
			}
			close(holding)
			select {
			case <-release:
				return true
			case <-ctx.Done():
				return false
			}
		}
	})
	requestTurn(p, op, 4, 1, false)
	pcm := testPCM(8, 13)
	sendInputFrame(p, op, 1, 0, pcm)
	endInput(p, op, 5, 1, len(pcm)/2)
	select {
	case <-holding:
	case <-f.ctx.Done():
		t.Fatal("commit did not reach its writer barrier")
	}
	core.laterObservation.Store(true)
	snapshot, err := core.route.readContext(f.ctx)
	if err != nil || snapshot.Observation != "writer-observation-after-release" || !snapshot.Binding.Matches(core.first) {
		t.Fatalf("missing newer same-Binding observation: %v %v", snapshot, err)
	}
	close(release)
	installed, _ := dcsCommit(f, pcm).(string)
	if !strings.Contains(installed, *core.first.Mission) || strings.Contains(installed, snapshot.Observation) {
		t.Fatalf("commit replaced the release-time observation: %s", installed)
	}
}

func TestDCSLateRejectionFencesLastBindingAcrossGap(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	core := httptest.NewServer(http.NotFoundHandler())
	defer core.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	mission := "fixture-mission"
	old := coreContext{Binding: coreBinding{Instance: "fixture", Mission: &mission, Sequence: 1, Revision: 1}}
	old.Lifecycle.Status = "active"
	op := &voiceOperation{ctx: ctx, state: conversation{id: "old-operation"}, dcsLast: &old}
	service := &voiceService{ctx: ctx, operation: op, config: serviceConfig{dcs: route}, events: make(chan any, 2)}
	defer func() { cancel(); service.workers.Wait() }()
	turn := &dcsTurn{}
	fixtureCoreTurn(turn).Baseline.Store(&old)
	call := &calls.Call{CallID: "late-rejection"}
	g := &generation{dcs: turn, origin: &voiceAttachment{}}
	g.tools.Admit(call, nil, false)
	g.retire()
	result := object{"outcome": "blocked", "reason": "context_changed", "trace_id": "one", "intent": "COMMS.TANKER_REQUEST_REFUEL"}
	service.onDCSToolResult(dcsToolResult{operation: op, generation: g, call: call, result: result})
	service.updateDCSContext(op, &old)
	if op.dcsCurrent != nil || op.dcsFenced == nil || !old.Binding.Matches(*op.dcsFenced) {
		t.Fatal("same Binding reclaimed authority after gap-first Core rejection")
	}
	if len(service.outcomes) != 1 || service.outcomes[0].wire["trace_id"] != "one" {
		t.Fatal("sent action's correlated result was lost")
	}
	replacement := old
	replacement.Binding.Revision++
	service.updateDCSContext(op, &replacement)
	other := &generation{dcs: turn, origin: g.origin}
	otherCall := &calls.Call{CallID: "other-old-rejection"}
	other.tools.Admit(otherCall, nil, false)
	other.retire()
	service.onDCSToolResult(dcsToolResult{operation: op, generation: other, call: otherCall, result: object{"reason": "context_changed"}})
	if service.operation != op || op.dcsCurrent != &replacement || op.dcsFenced != nil {
		t.Fatal("old rejection withdrew a newer same-mission seat")
	}
}

func TestDCSSeatChangeAfterAckPreservesOrdinaryInput(t *testing.T) {
	core := newLifecycleFixture(t)
	holding := make(chan struct{})
	release := make(chan struct{})
	f, p, op := lifecycleVoice(t, core.route, func(c *serviceConfig) {
		var creates int
		c.beforeProviderWrite = func(ctx context.Context, id providerActionID) bool {
			if id.kind != providerCreate {
				return true
			}
			creates++
			if creates != 2 {
				return true
			}
			close(holding)
			select {
			case <-release:
				return true
			case <-ctx.Done():
				return false
			}
		}
	})
	first := dcsTestTurn(f, p, op, 4, 1, nil)
	finishDCSNoTool(f, p, op, first, "completed-discussion")
	requestTurn(p, op, 6, 2, false)
	pcm := testPCM(8, 13)
	sendInputFrame(p, op, 2, 0, pcm)
	endInput(p, op, 7, 2, len(pcm)/2)
	dcsCommit(f, pcm)
	f.provider(f.committed("ordinary-seat-item"))
	p.reply(7)
	select {
	case <-holding:
	case <-f.ctx.Done():
		t.Fatal("acknowledged input did not reach the response writer")
	}
	core.seat.Store(true)
	close(release)
	create := f.wsCommand("response.create")["response"].(object)
	finishDCSNoTool(f, p, op, create, "ordinary-discussion")
	replacement := dcsTestTurn(f, p, op, 8, 3, nil)
	finishDCSNoTool(f, p, op, replacement, "same-discussion")
}

func TestDCSCancelledTerminalExactOffline(t *testing.T) {
	scenarios := []struct {
		name             string
		output           []object
		retired          string
		live             bool
		reject           bool
		announced        string
		completedReplay  bool
		conflictingPilot bool
		conflictingTool  bool
	}{
		{name: "empty_retired_output", output: []object{}},
		{name: "completed_response_replay", completedReplay: true, output: []object{}},
		{name: "incomplete_function", retired: "abandoned-call", output: []object{{
			"id": "abandoned-call", "type": "function_call", "status": "incomplete",
			"call_id": "abandoned-call-id", "name": "execute_comm",
			"arguments": "{\"intent\":\"COMMS.TANKER_REQUEST_REFUEL\",\"recipient\":",
		}}},
		{name: "partial_assistant_text", retired: "abandoned-text", announced: "abandoned-text", output: []object{{
			"id": "abandoned-text", "type": "message", "role": "assistant", "status": "incomplete",
			"content": []object{{"type": "output_text", "text": "The abandoned request"}},
		}}},
		{name: "previous_item_conflict", reject: true, output: []object{{
			"id": "pilot-1", "type": "message", "role": "assistant", "status": "incomplete",
			"content": []object{{"type": "output_text", "text": "Conflicting item"}},
		}}},
		{name: "omitted_announced_item", reject: true, announced: "omitted-text", output: []object{}},
		{name: "completed_text_after_seat_retirement", retired: "obsolete-completed-text", output: []object{{
			"id": "obsolete-completed-text", "type": "message", "role": "assistant", "status": "completed",
			"content": []object{{"type": "output_text", "text": "Outdated answer"}},
		}}},
		{name: "live_current_action", live: true},
		{name: "prior_action_result_as_pilot", live: true, conflictingPilot: true},
		{name: "wrong_completed_tool_identity", live: true, conflictingTool: true},
	}
	for _, scenario := range scenarios {
		t.Run(scenario.name, func(t *testing.T) {
			var toolRequests atomic.Int32
			core := newLifecycleFixture(t, &toolRequests)
			var wantDispatches int32
			if !scenario.live || !scenario.conflictingTool {
				wantDispatches = 1
			}
			defer func() {
				if got := toolRequests.Load(); got != wantDispatches {
					t.Errorf("Core tool requests = %d, want %d", got, wantDispatches)
				} else {
					t.Logf("Core tool requests = %d", got)
				}
			}()
			f, p, op := lifecycleVoice(t, core.route, nil)
			first := dcsTestTurn(f, p, op, 4, 1, nil)
			finishDCSNoTool(f, p, op, first, "completed-discussion")
			if scenario.completedReplay {
				f.provider(object{"type": "response.done", "response": object{
					"id": "completed-discussion", "status": "cancelled",
					"output": []object{{"id": "pilot-2", "type": "message", "role": "assistant"}},
				}})
				f.wsBarrier()
			}
			next := dcsTestTurn(f, p, op, 6, 2, nil)
			token := next["metadata"].(object)["turn"].(string)
			if scenario.live {
				const args = `{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}`
				if scenario.conflictingTool {
					f.provider(responseCreated("first-live", token))
					terminal := dcsToolTerminal("live", "execute_comm", args)
					terminal["response"].(object)["metadata"] = object{"turn": "999"}
					f.provider(terminal)
					if status := p.read("status"); status["operation_id"] != nil || status["reason"] != "provider_lost" {
						t.Fatalf("conflicting completed tool identity was accepted: %v", status)
					}
					return
				}
				proposeDCSTool(f, token, "live", "execute_comm", args)
				outcome := p.read("outcome")["record"].(object)
				result := settleDCSTool(f, p, op, "live", "Core confirmed the request.")
				if outcome["operation_id"] != op || outcome["result"] != "executed" || outcome["trace_id"] == "" || result["trace_id"] != outcome["trace_id"] {
					t.Fatalf("live outcome was not linked to Core: %v %v", result, outcome)
				}
				if scenario.conflictingPilot {
					assertDCSRejectsPriorActionResultAsInput(f, p, op, token)
				}
				return
			}
			next = qualifyingRead(f, next, "seat-audio-read")
			f.provider(object{"type": "response.created", "response": object{"id": "unanswered-response", "metadata": next["metadata"]}})
			if scenario.announced != "" {
				f.provider(object{"type": "response.output_item.done", "response_id": "unanswered-response",
					"item": object{"id": scenario.announced, "type": "message", "role": "assistant"}})
			}
			f.wsBarrier()
			select {
			case disconnect := <-core.streams:
				core.seat.Store(true)
				disconnect()
			case <-f.ctx.Done():
				t.Fatal("context stream unavailable")
			}
			if status := p.read("status"); status["operation_id"] != op || status["reason"] != "context_changed" {
				t.Fatalf("seat change did not retire only the unanswered response: %v", status)
			}
			if stop := f.wsCommand("response.cancel"); stop["response_id"] != "unanswered-response" {
				t.Fatalf("unexpected provider cancellation: %v", stop)
			}
			f.provider(object{"type": "response.done", "response": object{"id": "unrelated-response", "status": "cancelled", "output": []object{{"id": "unrelated-item", "type": "message", "role": "assistant"}}}})
			terminalStatus := "cancelled"
			if scenario.name == "completed_text_after_seat_retirement" {
				terminalStatus = "completed"
			}
			f.provider(object{"type": "response.done", "response": object{"id": "unanswered-response", "status": terminalStatus, "output": scenario.output}})
			if scenario.name == "partial_assistant_text" {
				// The terminal response is already settled. Its replay cannot
				// acquire ownership of the successor's actual pilot item.
				f.provider(object{"type": "response.done", "response": object{
					"id": "unanswered-response", "status": "cancelled",
					"output": []object{{"id": "pilot-3", "type": "message", "role": "assistant"}},
				}})
			}
			if scenario.reject {
				status := p.read("status")
				if status["operation_id"] == op && status["reason"] == "core_health_changed" {
					status = p.read("status")
				}
				if status["operation_id"] != nil || status["reason"] != "provider_lost" {
					t.Fatalf("conflicting terminal item identity did not fail closed: %v", status)
				}
				f.noCreate()
				return
			}
			f.wsBarrier()
			core.reconnect <- struct{}{}
			if status := p.read("status"); status["operation_id"] != op || status["reason"] != "core_health_changed" || status["core"] != "ready" {
				t.Fatalf("matched cancelled terminal did not preserve operation: %v", status)
			}
			if scenario.retired != "" {
				// Retired output must be deleted before this same operation commits again.
				assertCancelledItemsBeforeCommit(f, p, op, "pilot-2", scenario.retired)
			} else {
				assertDCSHistoryBeforeCommit(f, p, op, historyEdit{kind: providerDelete, part: assistantPart{item: "pilot-2"}})
			}
		})
	}
}

func assertDCSRejectsPriorActionResultAsInput(f *realtimeFixture, p peer, op any, token string) {
	f.t.Helper()
	p.send(object{"type": "utterance_start", "request_id": 8, "operation_id": op, "utterance_id": 3, "interruption": object{"kind": "none"}})
	p.reply(8)
	p.status(op, true, false)
	pcm := testPCM(8, 13)
	sendInputFrame(p, op, 3, 0, pcm)
	endInput(p, op, 9, 3, len(pcm)/2)
	dcsCommit(f, pcm)
	f.provider(f.committed("rio_dcs_" + token))
	if reply := p.read("reply"); reply["request_id"] != float64(9) || reply["result"] != "not_ready" || reply["reason"] != "provider_lost" {
		f.t.Fatalf("prior action result was admitted as a new pilot item: %v", reply)
	}
	f.noCreate()
}

func TestDCSMixedToolResponse(t *testing.T) {
	for _, tc := range []struct {
		name                                          string
		audioFirst, stream, lateClose, endBeforeDrain bool
		action                                        string
	}{
		{name: "audio_first", audioFirst: true, stream: true},
		{name: "call_first_late_audio_close", stream: true, lateClose: true},
		{name: "call_first_without_delta"},
		{name: "retired_before_drain", stream: true, endBeforeDrain: true},
		{name: "radio_call", stream: true, audioFirst: true, action: "execute_comm"},
		{name: "radio_preset", stream: true, action: "execute_jester"},
		{name: "mission_timer", stream: true, audioFirst: true, action: "start_mission_timer"},
		{name: "retire_pending_timer", stream: true, endBeforeDrain: true, action: "start_mission_timer"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			core := newLifecycleFixture(t)
			f, p, op := lifecycleVoice(t, core.route, nil)
			create := dcsTestTurn(f, p, op, 4, 1, nil)
			token := create["metadata"].(object)["turn"].(string)
			const id = "mixed-call"
			const response = "first-" + id
			baseline := core.toolCalls.Load()
			f.provider(responseCreated(response, token))
			var output object
			if tc.stream {
				pcm := responsePCM(response, testPCM(6, 9))
				f.provider(pcm)
				p.status(op, false, true)
				output = p.read("output_audio")
				if output["operation_id"] != op || output["start_sample"] != float64(0) ||
					base64.StdEncoding.EncodeToString(outputBytes(t, output)) != pcm["delta"] {
					t.Fatalf("unexpected streamed audio: %v", output)
				}
				if !tc.lateClose {
					f.provider(responsePartDone(response))
				}
			}
			mixed := dcsToolTerminal(id, "query_flight_state", "{}")
			switch tc.action {
			case "execute_comm":
				mixed = dcsToolTerminal(id, tc.action, `{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}`)
			case "execute_jester":
				mixed = dcsToolTerminal(id, tc.action, `{"intent":"JESTER.TUNE_ARC182_PRESET","channel":6}`)
			case "start_mission_timer":
				mixed = dcsToolTerminal(id, "start_mission_timer", `{"duration_seconds":300}`)
			}
			terminal := mixed["response"].(object)
			audio := responseTerminal(response)["response"].(object)["output"].([]object)[0]
			audio["content"].([]object)[0]["transcript"] = "One moment."
			call := terminal["output"].([]object)[0]
			terminal["output"] = []object{call, audio}
			if tc.audioFirst {
				terminal["output"] = []object{audio, call}
			}
			terminal["id"] = "stale-response"
			f.provider(mixed)
			terminal["id"] = response
			f.provider(mixed)
			f.provider(mixed)
			if tc.stream {
				if tc.lateClose {
					wrong := responsePartDone(response)
					wrong["content_index"] = 1
					f.provider(wrong)
					f.provider(responsePartDone(response))
				}
				if transcript := p.read("transcript"); transcript["operation_id"] != op ||
					transcript["text"] != "One moment." {
					t.Fatalf("unexpected initial transcript: %v", transcript)
				}
				if done := p.read("output_done"); done["output_id"] != output["output_id"] ||
					done["final_samples"] != float64(6) {
					t.Fatalf("unexpected initial completion: %v", done)
				}
				if tc.endBeforeDrain {
					p.send(object{"type": "end", "request_id": 6, "operation_id": op})
					p.reply(6)
					p.status(nil, false, false)
					f.noCreate()
					if core.toolCalls.Load() != baseline {
						t.Fatal("retired mixed output dispatched a Core call")
					}
					return
				}
				p.send(object{"type": "playback", "state": "complete", "operation_id": op, "output_id": output["output_id"], "played_samples": 6})
				p.status(op, false, false)
			}
			var receipt object
			if tc.action != "" {
				receipt = p.read("outcome")["record"].(object)
			}
			result := settleDCSTool(f, p, op, id, "Core result received.")
			data, _ := result["data"].(object)
			readings, _ := data["readings"].(object)
			radios, _ := readings["radios"].([]any)
			switch tc.action {
			case "execute_comm":
				if result["executed"] != true || receipt["trace_id"] != result["trace_id"] {
					t.Fatalf("lost radio execution: %v, %v", result, receipt)
				}
			case "execute_jester":
				// Device-free simulation supports COMMS execution only.
				if result["executed"] != false || result["blocked_reason"] != "NOT_IMPLEMENTED" || receipt["trace_id"] != result["trace_id"] {
					t.Fatalf("lost simulator rejection: %v, %v", result, receipt)
				}
			case "start_mission_timer":
				// The native fixture has no mission clock. Core must still reject the request.
				if result["outcome"] != "blocked" || result["executed"] != false || receipt["trace_id"] != result["trace_id"] || receipt["result"] != "rejected" {
					t.Fatalf("expected a correlated Core rejection for missing mission clock: %v, %v", result, receipt)
				}
			default:
				if result["status"] != "partial" || len(radios) != 1 || radios[0].(object)["frequency_mhz"] != float64(265) {
					t.Fatalf("unexpected Core observation: %v", result)
				}
			}
			if got := core.toolCalls.Load() - baseline; got != 1 {
				t.Fatalf("Core tool calls = %d, want exactly one dispatch", got)
			}
		})
	}
}

func TestDCSMixedResponsePreservesDrainedDiscussionOnSeatChange(t *testing.T) {
	core := newLifecycleFixture(t)
	terminalHandled := make(chan struct{}, 1)
	const followupID = "mixed-followup"
	f, p, op := lifecycleVoice(t, core.route, func(c *serviceConfig) {
		c.afterProviderFact = func(fact providerFact) {
			if fact.kind == factTerminal && fact.response == followupID {
				terminalHandled <- struct{}{}
			}
		}
	})
	create := dcsTestTurn(f, p, op, 4, 1, nil)
	const id = "drained-read"
	const response = "first-" + id
	f.provider(responseCreated(response, create["metadata"].(object)["turn"].(string)))
	f.provider(responsePCM(response, testPCM(4, 3)))
	p.status(op, false, true)
	output := p.read("output_audio")
	f.provider(responsePartDone(response))
	mixed := dcsToolTerminal(id, "query_flight_state", "{}")
	terminal := mixed["response"].(object)
	audio := responseTerminal(response)["response"].(object)["output"].([]object)[0]
	terminal["output"] = append(terminal["output"].([]object), audio)
	f.provider(mixed)
	p.read("output_done")
	p.send(object{"type": "playback", "state": "complete", "operation_id": op, "output_id": output["output_id"], "played_samples": 4})
	p.status(op, false, false)
	result := f.wsCommand("conversation.item.create")["item"].(object)
	followup := f.wsCommand("response.create")["response"].(object)
	f.provider(object{"type": "response.created", "response": object{"id": followupID, "metadata": followup["metadata"]}})
	f.wsBarrier()
	select {
	case disconnect := <-core.streams:
		core.seat.Store(true)
		disconnect()
	case <-f.ctx.Done():
		t.Fatal("Core context stream unavailable")
	}
	status := p.read("status")
	if status["operation_id"] != op || status["reason"] != "context_changed" {
		t.Fatalf("seat retirement ended the discussion: %v", status)
	}
	if stop := f.wsCommand("response.cancel"); stop["response_id"] != followupID {
		t.Fatalf("unexpected response cancellation: %v", stop)
	}
	f.provider(object{"type": "response.done", "response": object{"id": followupID, "status": "cancelled", "output": []object{}}})
	waitSignal(t, f.ctx, terminalHandled)
	if status["core"] != "ready" {
		core.reconnect <- struct{}{}
		status = p.read("status")
	}
	if status["operation_id"] != op || status["core"] != "ready" {
		t.Fatalf("seat did not resynchronize: %v", status)
	}
	assertDCSHistoryBeforeCommit(f, p, op,
		historyEdit{kind: providerDelete, part: assistantPart{item: "call-item-" + id}},
		historyEdit{kind: providerDelete, part: assistantPart{item: result["id"].(string)}})
}

func TestDCSMixedResponseRejectsInvalidCalls(t *testing.T) {
	for _, tc := range []struct {
		name   string
		change func(call, audio object) []object
	}{
		{name: "multiple_calls", change: func(call, audio object) []object {
			return []object{call, audio, dcsToolTerminal("second", "query_mission", "{}")["response"].(object)["output"].([]object)[0]}
		}},
		{name: "incomplete_call", change: func(call, audio object) []object {
			call["status"] = "incomplete"
			return []object{call, audio}
		}},
		{name: "unsupported_tool", change: func(call, audio object) []object {
			call["name"] = "unknown"
			return []object{call, audio}
		}},
		{name: "duplicate_item", change: func(call, audio object) []object {
			call["id"] = audio["id"]
			return []object{call, audio}
		}},
		{name: "wrong_audio_part", change: func(call, audio object) []object {
			audio["id"] = "wrong-audio"
			return []object{call, audio}
		}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var requests atomic.Int32
			core := newLifecycleFixture(t, &requests)
			f, p, op := lifecycleVoice(t, core.route, nil)
			create := dcsTestTurn(f, p, op, 4, 1, nil)
			const response = "first-mixed-invalid"
			baseline := core.toolCalls.Load()
			f.provider(responseCreated(response, create["metadata"].(object)["turn"].(string)))
			f.provider(responsePCM(response, testPCM(4, 3)))
			p.status(op, false, true)
			p.read("output_audio")
			invalid := dcsToolTerminal("mixed-invalid", "query_flight_state", "{}")
			terminal := invalid["response"].(object)
			audio := responseTerminal(response)["response"].(object)["output"].([]object)[0]
			terminal["output"] = tc.change(terminal["output"].([]object)[0], audio)
			f.provider(invalid)
			if abort := p.read("output_abort"); abort["reason"] != "provider_lost" {
				t.Fatalf("unexpected audio failure: %v", abort)
			}
			if status := p.read("status"); status["operation_id"] != nil || status["reason"] != "provider_lost" {
				t.Fatalf("unexpected failure status: %v", status)
			}
			f.noCreate()
			if core.toolCalls.Load() != baseline || requests.Load() != 0 {
				t.Fatal("invalid mixed output dispatched to Core")
			}
		})
	}
}

func TestDCSCompletedTerminalAllowsExactLateAudioClosure(t *testing.T) {
	core := newLifecycleFixture(t)
	f, p, op := lifecycleVoice(t, core.route, nil)
	create := dcsTestTurn(f, p, op, 4, 1, nil)
	const response = "completed-before-audio-done"
	f.provider(responseCreated(response, create["metadata"].(object)["turn"].(string)))
	f.provider(responsePCM(response, testPCM(4, 3)))
	p.status(op, false, true)
	output := p.read("output_audio")
	f.provider(object{"type": "response.done", "response": object{"id": response, "status": "completed", "output": []object{{
		"id": "assistant-" + response, "type": "message", "role": "assistant", "status": "completed",
		"content": []object{{"type": "output_audio", "transcript": "Completed audio"}},
	}}}})
	f.provider(object{"type": "error", "error": object{"event_id": "rio-" + create["metadata"].(object)["turn"].(string)}})
	f.provider(object{"type": "response.done", "response": object{"id": response, "status": object{"unexpected": true}}})
	wrongPart := responsePartDone(response)
	wrongPart["item_id"] = "unrelated-audio"
	f.provider(wrongPart)
	f.provider(responsePartDone(response))
	if transcript := p.read("transcript"); transcript["text"] != "Completed audio" {
		t.Fatalf("completed response lost exact late audio closure: %v", transcript)
	}
	p.read("output_done")
	p.send(object{"type": "playback", "state": "complete", "operation_id": op, "output_id": output["output_id"], "played_samples": 4})
	p.status(op, false, false)
	next := dcsTestTurn(f, p, op, 6, 2, nil)
	finishDCSNoTool(f, p, op, next, "same-discussion")
}

func TestDCSExactCreateErrorBeforeTerminalWins(t *testing.T) {
	core := newLifecycleFixture(t)
	f, p, op := lifecycleVoice(t, core.route, nil)
	create := dcsTestTurn(f, p, op, 4, 1, nil)
	token := create["metadata"].(object)["turn"].(string)
	f.provider(responseCreated("error-first", token))
	f.provider(object{"type": "error", "error": object{"event_id": "rio-" + token}})
	// The provider socket can already be closed after the error wins.
	_ = writeRealtime(f.ctx, f.wire, object{"type": "response.done",
		"response": object{"id": "error-first", "status": "completed", "output": []object{}}})
	if status := p.read("status"); status["operation_id"] != nil || status["reason"] != "provider_lost" {
		t.Fatalf("valid terminal displaced the first exact create error: %v", status)
	}
}

func assertCancelledItemsBeforeCommit(f *realtimeFixture, p peer, op any, pilotItem, assistantItem string) {
	f.t.Helper()
	assertDCSHistoryBeforeCommit(f, p, op,
		historyEdit{kind: providerDelete, part: assistantPart{item: pilotItem}},
		historyEdit{kind: providerDelete, part: assistantPart{item: assistantItem}})
}

func assertDCSHistoryBeforeCommit(f *realtimeFixture, p peer, op any, edits ...historyEdit) {
	f.t.Helper()
	p.send(object{"type": "utterance_start", "request_id": 8, "operation_id": op, "utterance_id": 3, "interruption": object{"kind": "none"}})
	p.reply(8)
	p.status(op, true, false)
	pcm := testPCM(8, 13)
	sendInputFrame(p, op, 3, 0, pcm)
	endInput(p, op, 9, 3, len(pcm)/2)
	f.wsCommand("input_audio_buffer.append")
	pending := make(map[string]historyEdit)
	for _, edit := range edits {
		pending[edit.part.item] = edit
	}
	for {
		select {
		case next := <-f.commands:
			switch next["type"] {
			case "conversation.item.delete", "conversation.item.truncate":
				item, _ := next["item_id"].(string)
				edit, expected := pending[item]
				if !expected && (item == "call-item-seat-audio-read" || item == "rio_dcs_1" || item == "rio_dcs_2") {
					f.provider(object{"type": "conversation.item.deleted", "item_id": item})
					continue
				}
				if !expected {
					f.t.Fatalf("unexpected provider history write: %v", next)
				}
				delete(pending, item)
				ack := object{"type": "conversation.item.deleted", "item_id": item}
				wrong := object{"type": "conversation.item.deleted", "item_id": "unrelated-item"}
				if edit.kind == providerTruncate {
					if next["type"] != "conversation.item.truncate" || next["content_index"] != float64(edit.part.index) ||
						next["audio_end_ms"] != float64(edit.endMS) {
						f.t.Fatalf("unexpected heard prefix edit: %v", next)
					}
					ack = object{"type": "conversation.item.truncated", "item_id": item, "content_index": edit.part.index, "audio_end_ms": edit.endMS}
					wrong = object{"type": "conversation.item.truncated", "item_id": item, "content_index": edit.part.index, "audio_end_ms": edit.endMS + 1}
					f.provider(object{"type": "conversation.item.deleted", "item_id": item})
					f.wsBarrier()
					f.noCreate()
				} else if next["type"] != "conversation.item.delete" {
					f.t.Fatalf("unexpected deletion: %v", next)
				}
				f.provider(wrong)
				f.wsBarrier()
				f.noCreate()
				f.provider(ack)
			case "conversation.item.create":
				item, _ := next["item"].(object)
				if item["type"] != "message" || item["role"] != "system" {
					f.t.Fatalf("unexpected provider context write: %v", next)
				}
			case "session.update":
			case "input_audio_buffer.commit":
				f.provider(f.committed("pilot-3"))
				p.reply(9)
				replacement := f.wsCommand("response.create")["response"].(object)
				finishDCSNoTool(f, p, op, replacement, "same-discussion")
				if len(pending) != 0 {
					f.t.Fatalf("same-discussion replacement commit completed with obsolete provider history retained: %v", pending)
				}
				return
			default:
				f.t.Fatalf("unexpected provider write before next commit: %v", next)
			}
		case <-f.ctx.Done():
			f.t.Fatalf("next commit unavailable, awaited history removals: %v", pending)
		}
	}
}

// qualifyingRead starts an actual Core read before the response under test.
// That gives generated speech the same flight-bound provenance as a readback.
func qualifyingRead(f *realtimeFixture, create object, id string) object {
	f.t.Helper()
	token := create["metadata"].(object)["turn"].(string)
	proposeDCSTool(f, token, id, "query_flight_state", "{}")
	result := f.wsCommand("conversation.item.create")["item"].(object)
	if result["type"] != "function_call_output" || result["call_id"] != "call-"+id {
		f.t.Fatalf("unexpected Core result: %v", result)
	}
	return f.wsCommand("response.create")["response"].(object)
}

func TestDCSRetiredSeatCorrectsAudioHistory(t *testing.T) {
	t.Run("unplayed", func(t *testing.T) { exerciseDCSRetiredAudio(t, 0, false) })
	t.Run("heard_prefix", func(t *testing.T) { exerciseDCSRetiredAudio(t, 48, false) })
	t.Run("normal_output_already_published", func(t *testing.T) { exerciseDCSRetiredAudio(t, 0, true) })
}

func exerciseDCSRetiredAudio(t *testing.T, played int, complete bool) {
	t.Helper()
	core := newLifecycleFixture(t)
	f, p, op := lifecycleVoice(t, core.route, nil)
	first := dcsTestTurn(f, p, op, 4, 1, nil)
	finishDCSNoTool(f, p, op, first, "completed-discussion")
	next := dcsTestTurn(f, p, op, 6, 2, nil)
	next = qualifyingRead(f, next, "seat-audio-read")
	const response = "seat-crossing-response"
	assistant := "assistant-" + response
	f.provider(object{"type": "response.created", "response": object{"id": response, "metadata": next["metadata"]}})
	f.provider(responsePCM(response, testPCM(96, 3)))
	p.status(op, false, true)
	output := p.read("output_audio")
	if played != 0 {
		p.send(object{"type": "playback", "state": "playing", "operation_id": op,
			"output_id": output["output_id"], "played_samples": played})
		p.status(op, false, true)
	}
	outputItem := object{"id": assistant, "type": "message", "role": "assistant", "status": "incomplete",
		"content": []object{{"type": "output_audio", "transcript": "Old-seat speech"}}}
	if complete {
		outputItem["status"] = "completed"
		f.provider(responsePartDone(response))
		f.provider(object{"type": "response.done", "response": object{"id": response, "status": "completed", "output": []object{outputItem}}})
		p.read("transcript")
		p.read("output_done")
	}
	f.wsBarrier()
	select {
	case disconnect := <-core.streams:
		core.seat.Store(true)
		disconnect()
	case <-f.ctx.Done():
		t.Fatal("context stream unavailable")
	}
	p.read("output_abort")
	if status := p.read("status"); status["operation_id"] != op || status["reason"] != "context_changed" {
		t.Fatalf("seat change did not preserve discussion: %v", status)
	}
	if !complete {
		if stop := f.wsCommand("response.cancel"); stop["response_id"] != response {
			t.Fatalf("unexpected provider cancellation: %v", stop)
		}
		f.provider(object{"type": "response.done", "response": object{"id": response, "status": "cancelled", "output": []object{outputItem}}})
	}
	core.reconnect <- struct{}{}
	if status := p.read("status"); status["operation_id"] != op || status["reason"] != "core_health_changed" || status["core"] != "ready" {
		t.Fatalf("seat did not resynchronize: %v", status)
	}
	switch {
	case complete:
		assertDCSHistoryBeforeCommit(f, p, op, historyEdit{kind: providerDelete, part: assistantPart{item: "call-item-seat-audio-read"}}, historyEdit{kind: providerDelete, part: assistantPart{item: "rio_dcs_2"}})
	case played > 0:
		assertDCSHistoryBeforeCommit(f, p, op, historyEdit{kind: providerDelete, part: assistantPart{item: "call-item-seat-audio-read"}}, historyEdit{kind: providerDelete, part: assistantPart{item: "rio_dcs_2"}}, historyEdit{kind: providerTruncate, part: assistantPart{item: assistant}, endMS: played / 24})
	default:
		assertDCSHistoryBeforeCommit(f, p, op, historyEdit{kind: providerDelete, part: assistantPart{item: "call-item-seat-audio-read"}}, historyEdit{kind: providerDelete, part: assistantPart{item: "rio_dcs_2"}}, historyEdit{kind: providerDelete, part: assistantPart{item: "pilot-2"}}, historyEdit{kind: providerDelete, part: assistantPart{item: assistant}})
	}
}

func TestDCSSeatCrossesAttachmentWriter(t *testing.T) {
	for _, name := range []string{"completion_queued_before_publication", "played_frame_write_still_returning", "fence_before_terminal", "completion_write_still_returning"} {
		t.Run(name, func(t *testing.T) {
			queuedFinal := name == "completion_queued_before_publication"
			publishedFinal := name == "completion_write_still_returning"
			fenceFirst := name == "fence_before_terminal"
			core := newLifecycleFixture(t)
			entered, release := make(chan struct{}), make(chan struct{})
			free := sync.OnceFunc(func() { close(release) })
			retired, played := make(chan struct{}, 1), make(chan struct{}, 1)
			terminalHandled := make(chan struct{}, 1)
			completions := make(chan *deliveryState, 1)
			f := newRealtimeFixtureWithConfig(t, fixtureOwnedListener(core.route, func(ln net.Listener) net.Listener {
				if queuedFinal {
					return &interruptionTCPListener{Listener: ln, entered: entered, release: release}
				}
				frameType := []byte(`"type":"output_audio"`)
				if publishedFinal {
					frameType = []byte(`"type":"output_done"`)
				}
				return &firstWriteListener{Listener: ln, entered: entered, release: release, afterWrite: true,
					match: func(b []byte) bool { return bytes.Contains(b, frameType) }}
			}), nil, func(c *serviceConfig) {
				c.mode, c.dcs = "dcs", core.route

				c.observeOutputCompletion = func(state *deliveryState) { completions <- state }
				c.afterDCSRetirement = func() { retired <- struct{}{} }
				c.afterProviderFact = func(fact providerFact) {
					if fact.kind == factTerminal && fact.response == "writer-crossing" {
						terminalHandled <- struct{}{}
					}
				}
				c.afterVoiceCommand = func(cmd command) {
					if cmd.kind == "playback" && cmd.data["state"] == "playing" {
						played <- struct{}{}
					}
				}
			})
			t.Cleanup(free)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			first := dcsTestTurn(f, p, op, 4, 1, nil)
			finishDCSNoTool(f, p, op, first, "completed-discussion")
			next := dcsTestTurn(f, p, op, 6, 2, nil)
			next = qualifyingRead(f, next, "seat-audio-read")
			const response = "writer-crossing"
			f.provider(object{"type": "response.created", "response": object{"id": response, "metadata": next["metadata"]}})
			f.provider(responsePCM(response, testPCM(48, 3)))
			p.status(op, false, true)
			output := p.read("output_audio")
			if queuedFinal {
				f.provider(responsePCM(response, testPCM(48, 7)))
			}
			if publishedFinal {
				f.provider(responsePartDone(response))
				f.provider(assistantTerminalText(response, "Already published answer"))
			}
			waitSignal(t, f.ctx, entered)
			switch {
			case queuedFinal:
				f.provider(responsePartDone(response))
				f.provider(assistantTerminalText(response, "Queued old answer"))
				awaitTestValue(t, f.ctx, completions)
			case publishedFinal:
				p.read("transcript")
				p.read("output_done")
			default:
				p.send(object{"type": "playback", "operation_id": op, "output_id": output["output_id"],
					"state": "playing", "played_samples": 48})
				waitSignal(t, f.ctx, played)
			}
			select {
			case disconnect := <-core.streams:
				core.seat.Store(true)
				disconnect()
			case <-f.ctx.Done():
				t.Fatal("context stream unavailable")
			}
			waitSignal(t, f.ctx, retired)
			terminal := object{"type": "response.done", "response": object{"id": response, "status": "cancelled", "output": []object{{
				"id": "assistant-" + response, "type": "message", "role": "assistant", "status": "incomplete",
				"content": []object{{"type": "output_audio", "transcript": "Only the reported prefix may survive"}},
			}}}}
			if !queuedFinal && !publishedFinal {
				if stop := f.wsCommand("response.cancel"); stop["response_id"] != response {
					t.Fatalf("unexpected cancel: %v", stop)
				}
				if !fenceFirst {
					f.provider(terminal)
					waitSignal(t, f.ctx, terminalHandled)
				}
			}
			free()
			if queuedFinal {
				p.read("output_audio")
			} else if !publishedFinal {
				p.status(op, false, true)
			}
			p.read("output_abort")
			if status := p.read("status"); status["operation_id"] != op || status["reason"] != "context_changed" {
				t.Fatalf("seat retirement did not preserve discussion: %v", status)
			}
			if fenceFirst {
				f.provider(terminal)
				waitSignal(t, f.ctx, terminalHandled)
			}
			core.reconnect <- struct{}{}
			if status := p.read("status"); status["operation_id"] != op || status["reason"] != "core_health_changed" || status["core"] != "ready" {
				t.Fatalf("seat did not resynchronize: %v", status)
			}
			switch {
			case queuedFinal:
				assertCancelledItemsBeforeCommit(f, p, op, "pilot-2", "assistant-"+response)
			case publishedFinal:
				assertDCSHistoryBeforeCommit(f, p, op)
			default:
				assertDCSHistoryBeforeCommit(f, p, op, historyEdit{kind: providerTruncate,
					part: assistantPart{item: "assistant-" + response}, endMS: 2})
			}
		})
	}
}

func TestDCSRetiredHistoryStaysWithAttachmentOperation(t *testing.T) {
	for _, name := range []string{"replacement_operation", "old_registered_fence", "saturated_writer_reconnect", "media_not_ready_before_seat_change"} {
		t.Run(name, func(t *testing.T) {
			saturated := name == "saturated_writer_reconnect"
			priorRetirement := name == "old_registered_fence"
			mediaLost := name == "media_not_ready_before_seat_change"
			core := newLifecycleFixture(t)
			entered, release := make(chan struct{}), make(chan struct{})
			free := sync.OnceFunc(func() { close(release) })
			commands := make(chan command, deliveryQueueSize+4)
			retired := make(chan struct{}, 2)
			detached := make(chan net.Conn, 1)
			completions := make(chan *deliveryState, 1)
			f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
				return &interruptionTCPListener{Listener: ln, entered: entered, release: release}
			}, nil, func(c *serviceConfig) {
				c.mode, c.dcs = "dcs", core.route

				c.observeOutputCompletion = func(state *deliveryState) { completions <- state }
				c.afterDCSRetirement = func() { retired <- struct{}{} }
				c.afterVoiceCommand = func(cmd command) {
					if cmd.kind == "end" || cmd.kind == "playback" ||
						cmd.kind == "start" && cmd.num("request_id") == 9 ||
						cmd.kind == "media_ready" && cmd.num("request_id") == 22 {
						commands <- cmd
					}
				}
				c.writerSettled = func(conn net.Conn) { detached <- conn }
			})
			t.Cleanup(free)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			first := dcsTestTurn(f, p, op, 4, 1, nil)
			finishDCSNoTool(f, p, op, first, "completed-discussion")
			next := dcsTestTurn(f, p, op, 6, 2, nil)
			next = qualifyingRead(f, next, "seat-audio-read")
			const response = "queued-before-attachment-change"
			f.provider(object{"type": "response.created", "response": object{"id": response, "metadata": next["metadata"]}})
			f.provider(responsePCM(response, testPCM(48, 3)))
			p.status(op, false, true)
			output := p.read("output_audio")
			f.provider(responsePCM(response, testPCM(48, 7)))
			waitSignal(t, f.ctx, entered)
			f.provider(responsePartDone(response))
			f.provider(assistantTerminalText(response, "Old queued answer"))
			awaitTestValue(t, f.ctx, completions)
			var disconnectActive context.CancelFunc
			select {
			case disconnectActive = <-core.streams:
			case <-f.ctx.Done():
				t.Fatal("initial Core context stream unavailable")
			}
			switch {
			case saturated:
				for i := 0; i < deliveryQueueSize-1; i++ {
					p.send(object{"type": "playback", "operation_id": op, "output_id": output["output_id"],
						"state": "playing", "played_samples": 0})
					awaitTestValue(t, f.ctx, commands)
				}
				core.seat.Store(true)
				// Interrupt the stream observed at Start, before a future reconnect.
				disconnectActive()
			case mediaLost:
				p.send(object{"type": "media_ready", "request_id": 22, "ready": false})
				awaitTestValue(t, f.ctx, commands)
				core.seat.Store(true)
				disconnectActive()
			default:
				if priorRetirement {
					core.seat.Store(true)
					disconnectActive()
					waitSignal(t, f.ctx, retired)
				}
				p.send(object{"type": "end", "request_id": 8, "operation_id": op})
				awaitTestValue(t, f.ctx, commands)
				oldOp, oldCommands := op, f.commands
				p.send(object{"type": "start", "request_id": 9})
				awaitTestValue(t, f.ctx, commands)
				free()
				p.read("output_audio")
				if priorRetirement {
					p.read("output_abort")
					if status := p.read("status"); status["operation_id"] != oldOp || status["reason"] != "context_changed" {
						t.Fatalf("old operation never entered DCS retirement: %v", status)
					}
				}
				p.reply(8)
				p.status(nil, false, false)
				op = p.reply(9)["operation_id"]
				if op == oldOp {
					t.Fatal("replacement Start reused the retired operation")
				}
				p.status(op, false, false)
				f.commands = make(chan object, 32)
				f.watch(f.peers)
				select {
				case m, open := <-oldCommands:
					if open {
						t.Fatalf("unexpected write to the ended provider: %v", m)
					}
				case <-f.ctx.Done():
					t.Fatal("ended provider did not close")
				}
				// The new provider independently issues the same pilot ID.
				current := dcsTestTurn(f, p, op, 10, 2, nil)
				finishDCSNoTool(f, p, op, current, "overlapping-pilot-id")
				if priorRetirement {
					current := dcsTestTurn(f, p, op, 12, 3, nil)
					finishDCSNoTool(f, p, op, current, "clean-following-turn")
					return
				}
			}
			if !saturated && !mediaLost {
				select {
				case disconnect := <-core.streams:
					core.seat.Store(true)
					disconnect()
				case <-f.ctx.Done():
					t.Fatal("replacement Core context stream unavailable")
				}
			}
			if !saturated && !mediaLost {
				if unavailable := p.read("status"); unavailable["operation_id"] != op || unavailable["core"] != "unavailable" {
					t.Fatalf("replacement conversation did not survive outage: %v", unavailable)
				}
				core.reconnect <- struct{}{}
				if ready := p.read("status"); ready["operation_id"] != op || ready["core"] != "ready" {
					t.Fatalf("replacement operation did not recover Core: %v", ready)
				}
				current := dcsTestTurn(f, p, op, 12, 3, nil)
				finishDCSNoTool(f, p, op, current, "new-operation")
				return
			}
			if mediaLost {
				free()
				p.read("output_audio")
				p.reply(22)
				p.status(op, false, false)
				if unavailable := p.read("status"); unavailable["operation_id"] != op || unavailable["core"] != "unavailable" {
					t.Fatalf("conversation did not survive outage: %v", unavailable)
				}
				core.reconnect <- struct{}{}
				if ready := p.read("status"); ready["operation_id"] != op || ready["core"] != "ready" {
					t.Fatalf("Core did not recover: %v", ready)
				}
				p.send(object{"type": "media_ready", "request_id": 23, "ready": true})
				p.reply(23)
				p.status(op, false, false)
				assertCancelledItemsBeforeCommit(f, p, op, "pilot-2", "assistant-"+response)
				return
			}
			waitSignal(t, f.ctx, retired)
			if saturated {
				free()
				awaitTestValue(t, f.ctx, detached)
				p = f.replacementPeer()
				readyPeer(p, op)
				assertCancelledItemsBeforeCommit(f, p, op, "pilot-2", "assistant-"+response)
				return
			}
			if changed := p.read("status"); changed["operation_id"] != op || changed["reason"] != "context_changed" {
				t.Fatalf("replacement operation ended at seat change: %v", changed)
			}
			core.reconnect <- struct{}{}
			if ready := p.read("status"); ready["operation_id"] != op || ready["core"] != "ready" {
				t.Fatalf("replacement operation did not recover Core: %v", ready)
			}
			current := dcsTestTurn(f, p, op, 12, 3, nil)
			finishDCSNoTool(f, p, op, current, "new-operation")
		})
	}
}

func TestDCSOwnedDetachRetainsConfirmedOutcome(t *testing.T) {
	var writes atomic.Int32
	core := newLifecycleFixture(t, &writes)
	retired := make(chan struct{}, 1)
	f, p, op := lifecycleVoice(t, core.route, func(c *serviceConfig) {
		c.writerSettled = func(net.Conn) { retired <- struct{}{} }
	})
	create := dcsTestTurn(f, p, op, 4, 1, nil)
	proposeDCSTool(f, create["metadata"].(object)["turn"].(string), "owned-detach", "execute_comm",
		`{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}`)
	confirmed := p.read("outcome")["record"].(object)
	if err := p.c.Close(); err != nil {
		t.Fatal(err)
	}
	waitSignal(t, f.ctx, retired)
	replacement := f.replacementPeer()
	replacement.read("status")
	replacement.send(object{"type": "outcomes", "request_id": 10, "operation_id": op})
	snapshot := replacement.read("outcomes_snapshot")
	records := snapshot["records"].([]any)
	if len(records) != 1 || confirmed["trace_id"] == "" || records[0].(object)["trace_id"] != confirmed["trace_id"] ||
		records[0].(object)["result"] != "executed" || writes.Load() != 1 {
		t.Fatalf("lost or reissued confirmed Core action: %v, writes=%d", snapshot, writes.Load())
	}
}

func TestDCSManualWriterExitPreservesHeardReadResult(t *testing.T) {
	for _, writeFailure := range []bool{false, true} {
		name := "reader_detach"
		if writeFailure {
			name = "writer_failure"
		}
		t.Run(name, func(t *testing.T) {
			var toolRequests atomic.Int32
			core := newLifecycleFixture(t, &toolRequests)
			entered, release := make(chan struct{}), make(chan struct{})
			free := sync.OnceFunc(func() { close(release) })
			retired, played, terminalHandled := make(chan struct{}, 1), make(chan struct{}, 1), make(chan struct{}, 1)
			f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
				return &firstWriteListener{Listener: ln, entered: entered, release: release, afterWrite: !writeFailure,
					failure: io.ErrClosedPipe,
					match: func(b []byte) bool {
						return isOutputFrame(b, 0, -1) && (!writeFailure || isOutputFrame(b, 0, 48))
					}}
			}, nil, func(c *serviceConfig) {
				c.mode, c.dcs = "dcs", core.route

				c.afterVoiceCommand = func(cmd command) {
					if cmd.kind == "playback" && cmd.data["state"] == "playing" {
						played <- struct{}{}
					}
				}
				c.writerSettled = func(net.Conn) { retired <- struct{}{} }
				c.afterProviderFact = func(fact providerFact) {
					if fact.kind == factTerminal && fact.response == "result-at-writer-exit" {
						terminalHandled <- struct{}{}
					}
				}
			})
			t.Cleanup(free)
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			first := dcsTestTurn(f, p, op, 4, 1, nil)
			finishDCSNoTool(f, p, op, first, "completed-discussion")
			create := dcsTestTurn(f, p, op, 6, 2, nil)
			proposeDCSTool(f, create["metadata"].(object)["turn"].(string), "writer-exit", "query_flight_state", "{}")
			readItem := f.wsCommand("conversation.item.create")["item"].(object)["id"].(string)
			followup := f.wsCommand("response.create")["response"].(object)
			const response = "result-at-writer-exit"
			f.provider(object{"type": "response.created", "response": object{"id": response, "metadata": followup["metadata"]}})
			f.provider(responsePCM(response, testPCM(48, 3)))
			p.status(op, false, true)
			output := p.read("output_audio")
			if writeFailure {
				f.provider(responsePCM(response, testPCM(48, 7)))
			}
			waitSignal(t, f.ctx, entered)
			p.send(object{"type": "playback", "operation_id": op, "output_id": output["output_id"],
				"state": "playing", "played_samples": 48})
			waitSignal(t, f.ctx, played)
			if writeFailure {
				free()
			} else if err := p.c.(*socketPeer).Conn.(*net.TCPConn).CloseWrite(); err != nil {
				t.Fatal(err)
			}
			if stop := f.wsCommand("response.cancel"); stop["response_id"] != response {
				t.Fatalf("unexpected cancellation on writer exit: %v", stop)
			}
			f.provider(object{"type": "response.done", "response": object{"id": response, "status": "cancelled", "output": []object{{
				"id": "assistant-" + response, "type": "message", "role": "assistant", "status": "incomplete",
				"content": []object{{"type": "output_audio", "transcript": "Preserve just the heard result"}},
			}}}})
			waitSignal(t, f.ctx, terminalHandled)
			free()
			waitSignal(t, f.ctx, retired)
			replacement := f.replacementPeer()
			readyPeer(replacement, op)
			assertDCSHistoryBeforeCommit(f, replacement, op, historyEdit{kind: providerTruncate,
				part: assistantPart{item: "assistant-" + response}, endMS: 2}, historyEdit{kind: providerDelete, part: assistantPart{item: "call-item-writer-exit"}}, historyEdit{kind: providerDelete, part: assistantPart{item: readItem}})
			replacement.send(object{"type": "outcomes", "request_id": 10, "operation_id": op})
			snapshot := replacement.read("outcomes_snapshot")
			records := snapshot["records"].([]any)
			if toolRequests.Load() != 1 || len(records) != 0 {
				t.Fatalf("manual voice should deliver the read once without action outcomes: %v, requests=%d", snapshot, toolRequests.Load())
			}
		})
	}
}

func TestDCSAcknowledgedInputAbandonedWhenReplyQueueIsFull(t *testing.T) {
	core := newLifecycleFixture(t)
	entered, release := make(chan struct{}), make(chan struct{})
	free := sync.OnceFunc(func() { close(release) })
	heartbeats := make(chan struct{}, deliveryQueueSize+1)
	ackHandled, detached := make(chan struct{}, 1), make(chan struct{}, 1)
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &firstWriteListener{Listener: ln, entered: entered, release: release,
			match: func(b []byte) bool { return bytes.Contains(b, []byte(`"type":"heartbeat"`)) }}
	}, nil, func(c *serviceConfig) {
		c.mode, c.dcs = "dcs", core.route

		c.afterVoiceCommand = func(cmd command) {
			if cmd.kind == "heartbeat" {
				heartbeats <- struct{}{}
			}
		}
		c.afterProviderFact = func(fact providerFact) {
			if fact.kind == factCommitted && fact.item == "pilot-2" {
				ackHandled <- struct{}{}
			}
		}
		c.writerSettled = func(net.Conn) { detached <- struct{}{} }
	})
	t.Cleanup(free)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	first := dcsTestTurn(f, p, op, 4, 1, nil)
	finishDCSNoTool(f, p, op, first, "completed-discussion")
	pcm := testPCM(8, 13)
	requestTurn(p, op, 6, 2, false)
	sendInputFrame(p, op, 2, 0, pcm)
	endInput(p, op, 7, 2, len(pcm)/2)
	dcsCommit(f, pcm)
	p.send(object{"type": "heartbeat"})
	waitSignal(t, f.ctx, entered)
	waitSignal(t, f.ctx, heartbeats)
	for i := 0; i < deliveryQueueSize; i++ {
		p.send(object{"type": "heartbeat"})
		waitSignal(t, f.ctx, heartbeats)
	}
	f.provider(f.committed("pilot-2"))
	waitSignal(t, f.ctx, ackHandled)
	free()
	waitSignal(t, f.ctx, detached)
	replacement := f.replacementPeer()
	readyPeer(replacement, op)
	assertDCSHistoryBeforeCommit(f, replacement, op, historyEdit{kind: providerDelete, part: assistantPart{item: "pilot-2"}})
}

func TestDCSEndReleasesAttachmentDeliveryReference(t *testing.T) {
	p := &voiceAttachment{}
	op := &voiceOperation{cancel: func() {}}
	p.delivery = &deliveryState{dcsHistory: &dcsOutputHistory{owner: dcsOutputOwner{operation: op, peer: p}}}
	service := &voiceService{current: p, operation: op}
	service.end()
	if p.delivery != nil {
		t.Fatal("attachment still retains ended DCS delivery and operation")
	}
}

func TestDCSRejectedUnsentToolHistorySurvivesSeatChange(t *testing.T) {
	for _, published := range []bool{false, true} {
		name := "abandoned_followup"
		if published {
			name = "published_followup"
		}
		t.Run(name, func(t *testing.T) {
			var toolRequests atomic.Int32
			core := newLifecycleFixture(t, &toolRequests)
			terminalHandled := make(chan struct{}, 1)
			f, p, op := lifecycleVoice(t, core.route, func(c *serviceConfig) {

				c.afterProviderFact = func(fact providerFact) {
					if fact.kind == factTerminal && fact.response == "unsent-followup" {
						terminalHandled <- struct{}{}
					}
				}
			})
			first := dcsTestTurn(f, p, op, 4, 1, nil)
			finishDCSNoTool(f, p, op, first, "prior-discussion")
			next := dcsTestTurn(f, p, op, 6, 2, nil)
			const call = "unsent"
			proposeDCSTool(f, next["metadata"].(object)["turn"].(string), call, "execute_comm",
				`{"intent":`)
			item := f.wsCommand("conversation.item.create")["item"].(object)
			var result object
			if err := json.Unmarshal([]byte(item["output"].(string)), &result); err != nil ||
				result["reason"] != "invalid_arguments" || result["trace_id"] != nil {
				t.Fatalf("fixture did not reject the action before dispatch: %v (%v)", result, err)
			}
			followup := f.wsCommand("response.create")["response"].(object)
			const response = "unsent-followup"
			f.provider(object{"type": "response.created", "response": object{"id": response, "metadata": followup["metadata"]}})
			if published {
				f.provider(responsePCM(response, testPCM(48, 3)))
				p.status(op, false, true)
				output := p.read("output_audio")
				f.provider(responsePartDone(response))
				f.provider(assistantTerminalText(response, "Request was rejected."))
				p.read("transcript")
				p.read("output_done")
				p.send(object{"type": "playback", "operation_id": op, "output_id": output["output_id"],
					"state": "complete", "played_samples": 48})
				p.status(op, false, false)
			}
			f.wsBarrier()
			select {
			case disconnect := <-core.streams:
				core.seat.Store(true)
				disconnect()
			case <-f.ctx.Done():
				t.Fatal("Core context stream unavailable")
			}
			status := p.read("status")
			if status["operation_id"] != op || status["core"] != "unavailable" {
				t.Fatalf("seat change ended the discussion: %v", status)
			}
			core.reconnect <- struct{}{}
			status = p.read("status")
			if !published {
				f.provider(object{"type": "response.done", "response": object{"id": response, "status": "completed", "output": []object{}}})
				waitSignal(t, f.ctx, terminalHandled)
				p.status(op, false, false)
			}
			if status["operation_id"] != op || status["core"] != "ready" {
				t.Fatalf("seat did not resynchronize: %v", status)
			}
			next = dcsTestTurn(f, p, op, 8, 3, nil)
			finishDCSNoTool(f, p, op, next, "same-discussion")
			if toolRequests.Load() != 0 {
				t.Fatalf("rejected tool unexpectedly dispatched to Core: %d requests", toolRequests.Load())
			}
		})
	}
}

func TestDCSReadObservationWithdrawsBeforeLateAudioClosure(t *testing.T) {
	core := newLifecycleFixture(t)
	terminalHandled := make(chan struct{}, 1)
	f, p, op := lifecycleVoice(t, core.route, func(c *serviceConfig) {
		c.afterProviderFact = func(fact providerFact) {
			if fact.kind == factTerminal && fact.response == "formerly-current" {
				terminalHandled <- struct{}{}
			}
		}
	})
	create := dcsTestTurn(f, p, op, 4, 1, nil)
	proposeDCSTool(f, create["metadata"].(object)["turn"].(string), "radio-at-closure", "query_flight_state", `{}`)
	item := f.wsCommand("conversation.item.create")["item"].(object)
	if !strings.Contains(item["output"].(string), "265") {
		t.Fatalf("native fixture did not supply an initially current observation: %v", item)
	}
	followup := f.wsCommand("response.create")["response"].(object)
	const response = "formerly-current"
	f.provider(object{"type": "response.created", "response": object{"id": response, "metadata": followup["metadata"]}})
	f.provider(responsePCM(response, testPCM(48, 3)))
	p.status(op, false, true)
	output := p.read("output_audio")
	f.provider(assistantTerminalText(response, "The tuned radio is 265 MHz."))
	waitSignal(t, f.ctx, terminalHandled)
	core.radioStale.Store(true)
	f.provider(responsePartDone(response))
	if abort := p.read("output_abort"); abort["operation_id"] != op || abort["output_id"] != output["output_id"] ||
		abort["reason"] != "context_changed" {
		t.Fatalf("stale final observation was not withdrawn: %v", abort)
	}
	if status := p.read("status"); status["operation_id"] != op || status["reason"] != "context_changed" {
		t.Fatalf("the stale reading should retire only its turn: %v", status)
	}
}
func TestDCSResultHistorySurvivesSeatChangeBeforeFollowup(t *testing.T) {
	t.Run("rejected_unsent", func(t *testing.T) { exerciseDCSResultRetirement(t, false) })
	t.Run("sent_action", func(t *testing.T) { exerciseDCSResultRetirement(t, true) })
}

func exerciseDCSResultRetirement(t *testing.T, sent bool) {
	t.Helper()
	var toolRequests atomic.Int32
	core := newLifecycleFixture(t, &toolRequests)
	entered, release := make(chan struct{}), make(chan struct{})
	free := sync.OnceFunc(func() { close(release) })
	t.Cleanup(free)
	f, p, op := lifecycleVoice(t, core.route, func(c *serviceConfig) {
		setup := c.setup
		c.setup = func(ctx context.Context, prompts object) (streamingProvider, error) {
			provider, err := setup(ctx, prompts)
			if err == nil {
				provider.(*realtimeProvider).beforeResultHistory = func() {
					close(entered)
					<-release
				}
			}
			return provider, err
		}
	})
	first := dcsTestTurn(f, p, op, 4, 1, nil)
	finishDCSNoTool(f, p, op, first, "prior-discussion")
	next := dcsTestTurn(f, p, op, 6, 2, nil)
	arguments := `{"intent":`
	if sent {
		arguments = `{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}`
	}
	proposeDCSTool(f, next["metadata"].(object)["turn"].(string), "racing", "execute_comm", arguments)
	if sent {
		outcome := p.read("outcome")["record"].(object)
		if outcome["operation_id"] != op || outcome["trace_id"] == "" || outcome["result"] != "executed" {
			t.Fatalf("native fixture did not confirm the sent action: %v", outcome)
		}
	}
	f.wsCommand("conversation.item.create")
	waitSignal(t, f.ctx, entered)
	select {
	case disconnect := <-core.streams:
		core.seat.Store(true)
		disconnect()
	case <-f.ctx.Done():
		t.Fatal("Core context stream unavailable")
	}
	if status := p.read("status"); status["operation_id"] != op || status["core"] != "unavailable" {
		t.Fatalf("seat outage ended discussion: %v", status)
	}
	core.reconnect <- struct{}{}
	if status := p.read("status"); status["operation_id"] != op || status["core"] != "ready" {
		t.Fatalf("seat did not resynchronize: %v", status)
	}
	free()
	followup := f.wsCommand("response.create")["response"].(object)
	f.provider(object{"type": "response.created", "response": object{"id": "old-command-result", "metadata": followup["metadata"]}})
	f.provider(object{"type": "response.done", "response": object{"id": "old-command-result", "status": "completed", "output": []object{}}})
	p.status(op, false, false)
	replacement := dcsTestTurn(f, p, op, 8, 3, nil)
	finishDCSNoTool(f, p, op, replacement, "new-discussion")
	want := int32(0)
	if sent {
		want = 1
	}
	if toolRequests.Load() != want {
		t.Fatalf("Core requests = %d, want %d", toolRequests.Load(), want)
	}
}

func (f *lifecycleFixture) shiftMissionQuery(response *http.Response) error {
	var wire object
	if err := json.NewDecoder(response.Body).Decode(&wire); err != nil {
		return err
	}
	response.Body.Close()
	proof := wire["observation"].(object)
	binding := proof["binding"].(object)
	query := f.queryCount.Add(1)
	if f.querySeatMode.Load() == 2 && query == 1 {
		result := wire["data"].(object)
		result["status"] = "ok"
		result["data"] = object{"kind": "mission", "mission_id": binding["mission_id"],
			"reference_revision": f.referenceRevision, "summary": "Fixture mission"}
		// The next observation, rather than a second tool query, discovers
		// the replacement player when Rio qualifies the result for delivery.
		f.seat.Store(true)
	} else {
		binding["player_revision"] = binding["player_revision"].(float64) + 1
	}
	raw, err := json.Marshal(wire)
	if err != nil {
		return err
	}
	response.Body = io.NopCloser(bytes.NewReader(raw))
	response.ContentLength = int64(len(raw))
	response.Header.Set("Content-Length", strconv.Itoa(len(raw)))
	return nil
}

func TestDCSMissionResponseNewerSeatRevokesContinuation(t *testing.T) {
	for _, mode := range []struct {
		name  string
		value int32
	}{{"initial_query", 1}, {"writer_snapshot", 2}} {
		t.Run(mode.name, func(t *testing.T) {
			core := newLifecycleFixture(t)
			core.useFixtureStream.Store(true)
			core.querySeatMode.Store(mode.value)
			retired := make(chan struct{}, 1)
			f, p, op := lifecycleVoice(t, core.route, func(c *serviceConfig) {
				c.afterDCSRetirement = func() { retired <- struct{}{} }
			})
			create := dcsTestTurn(f, p, op, 4, 1, nil)
			proposeDCSTool(f, create["metadata"].(object)["turn"].(string), "mission-crossing", "query_mission", `{"section":"summary","cursor":null}`)
			select {
			case write := <-f.commands:
				t.Fatalf("new player revision allowed stale provider continuation: %v", write)
			case <-retired:
			case <-f.ctx.Done():
				t.Fatal("Core mission response did not retire old turn")
			}
			if count := core.queryCount.Load(); count != 1 {
				t.Fatalf("Core query calls = %d, want exactly one", count)
			}
			status := p.read("status")
			if status["operation_id"] == op && status["reason"] == "core_health_changed" && status["core"] == "unavailable" {
				status = p.read("status")
			}
			if status["operation_id"] != op || status["reason"] != "context_changed" {
				t.Fatalf("query reply did not retire only the old turn: %v", status)
			}
			core.seat.Store(true)
			var snapshot object
			if err := core.route.readJSON(f.ctx, "/v1/context/snapshot", nil, maxLine, &snapshot); err != nil {
				t.Fatal(err)
			}
			core.fixtureSnapshots <- snapshot
			if mode.value == 1 {
				if status := p.read("status"); status["operation_id"] != op || status["core"] != "ready" {
					t.Fatalf("confirmed seat did not recover: %v", status)
				}
			}
			// The read call and its obsolete input are deleted before any successor commit.
			p.send(object{"type": "utterance_start", "request_id": 6, "operation_id": op, "utterance_id": 2, "interruption": object{"kind": "none"}})
			p.reply(6)
			p.status(op, true, false)
			pcm := testPCM(8, 13)
			sendInputFrame(p, op, 2, 0, pcm)
			endInput(p, op, 7, 2, len(pcm)/2)
			dcsCommit(f, pcm, "call-item-mission-crossing", "pilot-1")
			f.provider(f.committed("pilot-2"))
			p.reply(7)
			replacement := f.wsCommand("response.create")["response"].(object)
			if !strings.Contains(replacement["instructions"].(string), `"player_revision":2`) {
				t.Fatalf("successor lacks the replacement seat binding: %v", replacement)
			}
			finishDCSNoTool(f, p, op, replacement, "replacement")
		})
	}
}

func TestDCSStaleSnapshotRevokesQueuedNativeFinal(t *testing.T) {
	core := newLifecycleFixture(t)
	core.useFixtureStream.Store(true)
	entered, release := make(chan struct{}), make(chan struct{})
	free := sync.OnceFunc(func() { close(release) })
	t.Cleanup(free)
	staleApplied := make(chan struct{}, 1)
	completions := make(chan *deliveryState, 1)
	f := newRealtimeFixtureWithConfig(t, fixtureOwnedListener(core.route, func(ln net.Listener) net.Listener {
		return &interruptionTCPListener{Listener: ln, entered: entered, release: release}
	}), nil, func(c *serviceConfig) {
		c.mode, c.dcs = "dcs", core.route

		c.observeOutputCompletion = func(state *deliveryState) { completions <- state }
		c.afterDCSContextUpdate = func(snapshot *coreContext) {
			if snapshot != nil && !snapshot.Fresh("vaicom_state") {
				staleApplied <- struct{}{}
			}
		}
	})
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	create := dcsTestTurn(f, p, op, 4, 1, nil)
	proposeDCSTool(f, create["metadata"].(object)["turn"].(string), "queued-reading", "query_flight_state", `{}`)
	item := f.wsCommand("conversation.item.create")["item"].(object)
	if !strings.Contains(item["output"].(string), "265") {
		t.Fatalf("fixture did not provide current reading: %v", item)
	}
	followup := f.wsCommand("response.create")["response"].(object)
	const response = "queued-core-read"
	f.provider(object{"type": "response.created", "response": object{"id": response, "metadata": followup["metadata"]}})
	f.provider(responsePCM(response, testPCM(48, 3)))
	p.status(op, false, true)
	p.read("output_audio")
	f.provider(responsePCM(response, testPCM(48, 7)))
	waitSignal(t, f.ctx, entered)
	f.provider(responsePartDone(response))
	f.provider(assistantTerminalText(response, "The tuned radio is 265 MHz."))
	awaitTestValue(t, f.ctx, completions)
	var snapshot object
	if err := core.route.readJSON(f.ctx, "/v1/context/snapshot", nil, maxLine, &snapshot); err != nil {
		t.Fatal(err)
	}
	for _, entry := range snapshot["sources"].([]any) {
		source := entry.(object)
		if source["source_id"] == "vaicom_state" {
			source["stale"] = true
		}
	}
	validity := snapshot["observation_validity"].(object)
	validity["vaicom_state"] = validity["vaicom_state"].(string) + ":withdrawn"
	core.fixtureSnapshots <- snapshot
	waitSignal(t, f.ctx, staleApplied)
	free()
	p.read("output_audio")
	if abort := p.read("output_abort"); abort["operation_id"] != op || abort["reason"] != "context_changed" {
		t.Fatalf("stale queued reading reached native output: %v", abort)
	}
	p.status(op, false, false)
}

func TestDCSSeatChangeSettlesWaitingInterruptionRequest(t *testing.T) {
	t.Run("hold_history_ack", func(t *testing.T) { exerciseDCSSeatChangeWaitingInterruption(t, false) })
	t.Run("probe_times_out_after_seat_change", func(t *testing.T) { exerciseDCSSeatChangeWaitingInterruption(t, true) })
}

func exerciseDCSSeatChangeWaitingInterruption(t *testing.T, probe bool) {
	t.Helper()
	core := newLifecycleFixture(t)
	entered, release := make(chan struct{}), make(chan struct{})
	free := sync.OnceFunc(func() { close(release) })
	t.Cleanup(free)
	waiting, seatRetired := make(chan struct{}, 1), make(chan struct{}, 1)
	completions := make(chan *deliveryState, 1)
	truncateWritten, probeEntered, probeRelease := make(chan struct{}, 1), make(chan struct{}, 1), make(chan struct{})
	finishProbe := sync.OnceFunc(func() { close(probeRelease) })
	t.Cleanup(finishProbe)
	deadline := make(chan time.Time, 1)
	fixedClock := time.Now()
	var expire, firstProbe, failProbe atomic.Bool
	f := newRealtimeFixtureWithConfig(t, fixtureOwnedListener(core.route, func(ln net.Listener) net.Listener {
		return &interruptionTCPListener{Listener: ln, entered: entered, release: release}
	}), nil, func(c *serviceConfig) {
		c.mode, c.dcs = "dcs", core.route

		c.observeOutputCompletion = func(state *deliveryState) { completions <- state }
		c.afterDCSRetirement = func() { seatRetired <- struct{}{} }
		c.correctionNow = func() time.Time {
			if expire.Load() {
				return fixedClock.Add(2 * correctionTimeout)
			}
			return fixedClock
		}
		c.correctionTimer = func(time.Duration) (<-chan time.Time, func()) { return deadline, func() {} }
		c.afterInterruptionResult = func(result interruptionWriteResult, _ bool) {
			if result.action.kind == providerTruncate {
				truncateWritten <- struct{}{}
			}
		}
		c.beforeInterruptionResult = func(ctx context.Context, result interruptionWriteResult) {
			if probe && result.action.kind == providerProbe && firstProbe.CompareAndSwap(false, true) {
				probeEntered <- struct{}{}
				select {
				case <-probeRelease:
				case <-ctx.Done():
				}
			}
		}
		c.probeNow = func() time.Time {
			if failProbe.CompareAndSwap(true, false) {
				return time.Now().Add(time.Hour)
			}
			return time.Now()
		}
		c.afterVoiceCommand = func(cmd command) {
			if cmd.kind == "utterance_start" && cmd.num("request_id") == 6 {
				waiting <- struct{}{}
			}
		}
	})
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	create := dcsTestTurn(f, p, op, 4, 1, nil)
	create = qualifyingRead(f, create, "seat-audio-read")
	const response = "stopped-before-seat-change"
	f.provider(object{"type": "response.created", "response": object{"id": response, "metadata": create["metadata"]}})
	f.provider(responsePCM(response, testPCM(48, 3)))
	p.status(op, false, true)
	output := p.read("output_audio")["output_id"]
	f.provider(responsePCM(response, testPCM(48, 7)))
	waitSignal(t, f.ctx, entered)
	f.provider(responsePartDone(response))
	f.provider(assistantTerminalText(response, "The first part was heard."))
	awaitTestValue(t, f.ctx, completions)
	stopAndStart(p, op, 6, 2, estimatedStop(output, 24))
	waitSignal(t, f.ctx, waiting)
	seatChange := func() {
		select {
		case disconnect := <-core.streams:
			core.seat.Store(true)
			disconnect()
		case <-f.ctx.Done():
			t.Fatal("Core context stream unavailable")
		}
		waitSignal(t, f.ctx, seatRetired)
	}
	if !probe {
		seatChange()
	}
	free()
	edit := assertEdit(f, "conversation.item.truncate", "assistant-"+response, 1)
	waitSignal(t, f.ctx, truncateWritten)
	if probe {
		failProbe.Store(true)
		expire.Store(true)
		deadline <- fixedClock.Add(correctionTimeout)
		waitSignal(t, f.ctx, probeEntered)
		seatChange()
		finishProbe()
	} else {
		// A wrong receipt and a subsequent heartbeat cannot settle the cut.
		wrongEdit := object{}
		for key, value := range edit {
			wrongEdit[key] = value
		}
		wrongEdit["audio_end_ms"] = 2
		f.provider(editACK(wrongEdit, "wrong-prefix"))
		f.wsBarrier()
		p.send(object{"type": "utterance_start", "request_id": 7, "operation_id": op,
			"utterance_id": 2, "interruption": object{"kind": "none"}})
		p.send(object{"type": "heartbeat"})
		busyReplies := 0
		for {
			raw, err := p.readRaw()
			if err != nil {
				t.Fatal(err)
			}
			var message object
			if err := json.Unmarshal(raw, &message); err != nil {
				t.Fatal(err)
			}
			if message["type"] == "heartbeat" {
				break
			}
			if message["type"] == "reply" {
				if message["request_id"] != float64(7) || message["result"] != "busy" {
					t.Fatalf("correction released before its matching ACK or bound: %v", message)
				}
				busyReplies++
			}
		}
		if busyReplies != 1 {
			t.Fatalf("successor received %d busy replies before the correction settled", busyReplies)
		}
		f.provider(editACK(edit, "keep-heard-prefix"))
	}
	exactReplies := 0
	receivedHeartbeat := false
	for !receivedHeartbeat {
		raw, err := p.readRaw()
		if err != nil {
			t.Fatalf("waiting interruption request had %d correlated replies: %v", exactReplies, err)
		}
		var message object
		if err := json.Unmarshal(raw, &message); err != nil {
			t.Fatal(err)
		}
		switch message["type"] {
		case "status":
			if message["operation_id"] != op {
				t.Fatalf("seat update ended the operation: %v", message)
			}
		case "reply":
			if message["request_id"] != float64(6) || message["operation_id"] != op ||
				message["result"] != "not_ready" || message["reason"] != "context_changed" {
				t.Fatalf("unexpected interruption reply: %v", message)
			}
			exactReplies++
			p.send(object{"type": "heartbeat"})
		case "heartbeat":
			receivedHeartbeat = true
		}
	}
	if exactReplies != 1 {
		t.Fatalf("waiting interruption was settled %d times, want one", exactReplies)
	}
	next := dcsTestTurn(f, p, op, 8, 2, nil, "call-item-seat-audio-read", "rio_dcs_1")
	finishDCSNoTool(f, p, op, next, "same-discussion-after-interruption")
}

func TestDCSSeatChangeKeepsStopCorrectionAndDeletesOtherOutput(t *testing.T) {
	t.Run("completed_terminal_before_stop", func(t *testing.T) {
		exerciseDCSStopWithExtraOutput(t, true, false, "terminal")
	})
	t.Run("queued_completion_before_stop", func(t *testing.T) {
		exerciseDCSStopWithExtraOutput(t, true, false, "queued")
	})
	t.Run("published_completion_before_stop", func(t *testing.T) {
		exerciseDCSStopWithExtraOutput(t, true, false, "published")
	})
	for _, ordering := range []struct {
		name      string
		seatFirst bool
	}{{"seat_before_terminal", true}, {"terminal_before_seat", false}} {
		t.Run(ordering.name+"/unfinished_text", func(t *testing.T) {
			exerciseDCSStopWithExtraOutput(t, ordering.seatFirst, false, "")
		})
		t.Run(ordering.name+"/incomplete_function", func(t *testing.T) {
			exerciseDCSStopWithExtraOutput(t, ordering.seatFirst, true, "")
		})
	}
}

func exerciseDCSStopWithExtraOutput(t *testing.T, seatFirst, function bool, completion string) {
	t.Helper()
	var toolRequests atomic.Int32
	core := newLifecycleFixture(t, &toolRequests)
	entered, release := make(chan struct{}), make(chan struct{})
	free := sync.OnceFunc(func() { close(release) })
	t.Cleanup(free)
	completions := make(chan *deliveryState, 1)
	waiting, seatRetired, terminalHandled := make(chan struct{}, 1), make(chan struct{}, 1), make(chan struct{}, 1)
	const response = "still-open-at-stop"
	f := newRealtimeFixtureWithConfig(t, fixtureOwnedListener(core.route, func(ln net.Listener) net.Listener {
		return &interruptionTCPListener{Listener: ln, entered: entered, release: release}
	}), nil, func(c *serviceConfig) {
		c.mode, c.dcs = "dcs", core.route

		c.afterDCSRetirement = func() { seatRetired <- struct{}{} }
		c.observeOutputCompletion = func(state *deliveryState) { completions <- state }
		c.afterProviderFact = func(fact providerFact) {
			if fact.response == response && (fact.kind == factTerminal || fact.kind == factInvalid) {
				terminalHandled <- struct{}{}
			}
		}
		c.afterVoiceCommand = func(cmd command) {
			if cmd.kind == "utterance_start" && cmd.num("request_id") == 6 {
				waiting <- struct{}{}
			}
		}
	})
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	create := dcsTestTurn(f, p, op, 4, 1, nil)
	create = qualifyingRead(f, create, "seat-audio-read")
	assistant := "assistant-" + response
	f.provider(object{"type": "response.created", "response": object{"id": response, "metadata": create["metadata"]}})
	f.provider(object{"type": "response.output_item.done", "response_id": response,
		"item": object{"id": assistant, "type": "message", "role": "assistant"}})
	f.provider(responsePCM(response, testPCM(48, 3)))
	p.status(op, false, true)
	output := p.read("output_audio")["output_id"]
	f.provider(responsePCM(response, testPCM(48, 7)))
	waitSignal(t, f.ctx, entered)
	const unheard = "extra-unheard"
	item := object{"id": unheard, "type": "message", "role": "assistant", "status": "incomplete",
		"content": []object{{"type": "output_text", "text": "Retired old-seat content"}}}
	if function {
		item = object{"id": unheard, "type": "function_call", "status": "incomplete",
			"call_id": "discard-mixed", "name": "execute_comm", "arguments": "{"}
	}
	items := []object{
		{"id": assistant, "type": "message", "role": "assistant", "status": "incomplete",
			"content": []object{{"type": "output_audio", "transcript": "Preserve only the heard prefix"}}},
		item,
	}
	if completion != "" {
		items[0]["status"], items[1]["status"] = "completed", "completed"
		f.provider(object{"type": "response.done", "response": object{"id": response, "status": "completed", "output": items}})
		waitSignal(t, f.ctx, terminalHandled)
		if completion == "queued" || completion == "published" {
			f.provider(responsePartDone(response))
			awaitTestValue(t, f.ctx, completions)
		}
		if completion == "published" {
			free()
			p.read("output_audio")
			p.read("transcript")
			p.read("output_done")
		}
	}
	stopAndStart(p, op, 6, 2, estimatedStop(output, 24))
	waitSignal(t, f.ctx, waiting)
	changeSeat := func() {
		select {
		case disconnect := <-core.streams:
			core.seat.Store(true)
			disconnect()
		case <-f.ctx.Done():
			t.Fatal("Core context stream unavailable")
		}
		waitSignal(t, f.ctx, seatRetired)
	}
	if seatFirst {
		changeSeat()
	}
	free()
	if completion == "" {
		if cancel := f.wsCommand("response.cancel"); cancel["response_id"] != response {
			t.Fatalf("unexpected old response cancellation: %v", cancel)
		}
		f.provider(object{"type": "response.done", "response": object{"id": "wrong-response", "status": "cancelled", "output": items}})
		f.provider(object{"type": "response.done", "response": object{"id": response, "status": "cancelled", "output": items}})
		waitSignal(t, f.ctx, terminalHandled)
	}
	edit := assertEdit(f, "conversation.item.truncate", assistant, 1)
	if !seatFirst {
		changeSeat()
	}
	f.provider(editACK(edit, "keep-heard-prefix"))
	for {
		raw, err := p.readRaw()
		if err != nil {
			t.Fatal(err)
		}
		var message object
		if err := json.Unmarshal(raw, &message); err != nil {
			t.Fatal(err)
		}
		if message["type"] == "reply" {
			if message["request_id"] != float64(6) || message["operation_id"] != op ||
				message["result"] != "not_ready" || message["reason"] != "context_changed" {
				t.Fatalf("unexpected interruption disposition: %v", message)
			}
			break
		}
	}
	if completion == "published" {
		assertDCSHistoryBeforeCommit(f, p, op)
	} else {
		assertDCSHistoryBeforeCommit(f, p, op, historyEdit{kind: providerDelete,
			part: assistantPart{item: unheard}})
	}
	if toolRequests.Load() != 1 {
		t.Fatalf("cancelled terminal dispatched %d Core requests, want only the qualifying read", toolRequests.Load())
	}
}

func TestDCSExplicitStopPreservesHeardPrefixAfterReaderDetach(t *testing.T) {
	for _, name := range []string{"terminal_pending", "final_queued", "already_claimed_edit", "published_before_stop",
		"published_zero_estimate", "published_position_unavailable", "published_unsupported_index"} {
		t.Run(name, func(t *testing.T) {
			complete := name != "terminal_pending"
			claimed := name == "already_claimed_edit"
			unsupported := name == "published_unsupported_index"
			zero := name == "published_zero_estimate"
			positionUnavailable := name == "published_position_unavailable"
			published := name == "published_before_stop" || unsupported || zero || positionUnavailable
			core := newLifecycleFixture(t)
			entered, release := make(chan struct{}), make(chan struct{})
			free := sync.OnceFunc(func() { close(release) })
			t.Cleanup(free)
			waiting, seatRetired, writerSettled := make(chan struct{}, 1), make(chan struct{}, 1), make(chan struct{}, 1)
			completions := make(chan *deliveryState, 1)
			f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
				if published {
					return &firstWriteListener{Listener: ln, entered: entered, release: release,
						match: func(b []byte) bool { return bytes.Contains(b, []byte(`"type":"heartbeat"`)) }}
				}
				return &interruptionTCPListener{Listener: ln, entered: entered, release: release}
			}, nil, func(c *serviceConfig) {
				c.mode, c.dcs = "dcs", core.route

				c.afterDCSRetirement = func() { seatRetired <- struct{}{} }
				c.writerSettled = func(net.Conn) { writerSettled <- struct{}{} }
				c.observeOutputCompletion = func(state *deliveryState) { completions <- state }
				c.afterVoiceCommand = func(cmd command) {
					if cmd.kind == "utterance_start" && cmd.num("request_id") == 6 {
						waiting <- struct{}{}
					}
				}
			})
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			create := dcsTestTurn(f, p, op, 4, 1, nil)
			create = qualifyingRead(f, create, "seat-audio-read")
			const response = "stop-before-reader-detach"
			assistant := "assistant-" + response
			f.provider(object{"type": "response.created", "response": object{"id": response, "metadata": create["metadata"]}})
			f.provider(object{"type": "response.output_item.done", "response_id": response,
				"item": object{"id": assistant, "type": "message", "role": "assistant"}})
			firstAudio := responsePCM(response, testPCM(48, 3))
			if unsupported {
				firstAudio["content_index"] = 1
			}
			f.provider(firstAudio)
			p.status(op, false, true)
			output := p.read("output_audio")["output_id"]
			secondAudio := responsePCM(response, testPCM(48, 7))
			if unsupported {
				secondAudio["content_index"] = 1
			}
			f.provider(secondAudio)
			if !published {
				waitSignal(t, f.ctx, entered)
			}
			const extra = "extra-after-stop"
			items := []object{
				{"id": assistant, "type": "message", "role": "assistant", "status": "incomplete",
					"content": []object{{"type": "output_audio", "transcript": "Preserve the first 24 samples"}}},
				{"id": extra, "type": "message", "role": "assistant", "status": "incomplete",
					"content": []object{{"type": "output_text", "text": "Unheard stale text"}}},
			}
			if complete {
				items[0]["status"], items[1]["status"] = "completed", "completed"
				partDone := responsePartDone(response)
				if unsupported {
					partDone["content_index"] = 1
					items[0]["content"] = []object{{"type": "output_text", "text": "Lead in"}, {"type": "output_audio", "transcript": "Existing read"}}
				}
				f.provider(partDone)
				f.provider(object{"type": "response.done", "response": object{"id": response, "status": "completed", "output": items}})
				awaitTestValue(t, f.ctx, completions)
				if published {
					p.read("output_audio")
					p.read("transcript")
					p.read("output_done")
					p.send(object{"type": "heartbeat"})
					waitSignal(t, f.ctx, entered)
				}
			}
			played := 24
			if zero {
				played = 0
			}
			report := estimatedStop(output, played)
			if positionUnavailable {
				report = object{"kind": "position_unavailable", "output_id": output}
			}
			stopAndStart(p, op, 6, 2, report)
			waitSignal(t, f.ctx, waiting)
			select {
			case disconnect := <-core.streams:
				core.seat.Store(true)
				disconnect()
			case <-f.ctx.Done():
				t.Fatal("Core context stream unavailable")
			}
			waitSignal(t, f.ctx, seatRetired)
			var originalEdit object
			if claimed {
				free()
				originalEdit = assertEdit(f, "conversation.item.truncate", assistant, 1)
			}
			if err := p.c.(*socketPeer).Conn.(*net.TCPConn).CloseWrite(); err != nil {
				t.Fatal(err)
			}
			replacement := f.replacementPeer()
			if !complete {
				if cancel := f.wsCommand("response.cancel"); cancel["response_id"] != response {
					t.Fatalf("unexpected cancellation after read detach: %v", cancel)
				}
				f.provider(object{"type": "response.done", "response": object{"id": response, "status": "cancelled", "output": items}})
			}
			free()
			waitSignal(t, f.ctx, writerSettled)
			readyPeer(replacement, op)
			if claimed {
				f.provider(editACK(originalEdit, "original-edit-only"))
				assertDCSHistoryBeforeCommit(f, replacement, op, historyEdit{kind: providerDelete, part: assistantPart{item: extra}})
				return
			}
			if unsupported {
				assertDCSHistoryBeforeCommit(f, replacement, op)
				return
			}
			if positionUnavailable {
				assertDCSHistoryBeforeCommit(f, replacement, op,
					historyEdit{kind: providerDelete, part: assistantPart{item: assistant}})
				return
			}
			if published {
				assertDCSHistoryBeforeCommit(f, replacement, op,
					historyEdit{kind: providerTruncate, part: assistantPart{item: assistant}, endMS: played / 24})
				return
			}
			assertDCSHistoryBeforeCommit(f, replacement, op,
				historyEdit{kind: providerTruncate, part: assistantPart{item: assistant}, endMS: 1},
				historyEdit{kind: providerDelete, part: assistantPart{item: extra}})
		})
	}
}
