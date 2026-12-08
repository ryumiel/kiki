package voice

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func TestDeferredSettingSpokenNowDispatchesOriginalOnce(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	var posts atomic.Int32
	var dropReply atomic.Bool
	var received object
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/v1/tools/call" {
			http.NotFound(w, r)
			return
		}
		posts.Add(1)
		var request object
		_ = json.NewDecoder(r.Body).Decode(&request)
		received = request["arguments"].(map[string]any)
		if dropReply.Load() {
			conn, _, err := w.(http.Hijacker).Hijack()
			if err == nil {
				_ = conn.Close()
			}
			return
		}
		_ = json.NewEncoder(w).Encode(object{"outcome": "queued", "executed": true, "trace_id": request["trace_id"]})
	}))
	defer core.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	mission := "mission"
	baseline := coreContext{Binding: coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}}
	baseline.Lifecycle.Status = "active"
	turn := &dcsTurn{ctx: ctx, route: route, actions: true, manualAuthority: ctx}
	turn.baseline.Store(&baseline)
	turn.coreTools.Store(&ownedCoreCatalog{Tools: []object{{"id": "execute_jester", "readOnly": false, "tool": map[string]any{"name": "execute_jester"}}}, Binding: object{"instance": "core", "mission": object{"mission": mission, "generation": 1, "player_revision": 1}}})
	epoch := &deliveryEpoch{}
	p := &voiceAttachment{epoch: epoch}
	op := &voiceOperation{ctx: ctx, writes: make(chan providerAction, 4)}
	s := &voiceService{ctx: ctx, operation: op, current: p, events: make(chan any, 4)}
	first := &generation{origin: p, epoch: epoch, dcs: turn, token: 1, dcsInputItem: "first"}
	s.generation = first
	s.pilot = &pilotTurn{origin: p, epoch: epoch, published: true, item: "first", text: "Do not tune the radio"}
	if got, sent := s.handleDeferredSetting(first, &dcsToolCall{Name: "defer_pilot_setting"}, object{"intent": "JESTER.TUNE_ARC182_PRESET", "channel": 5.0}); sent || got["result"] != "awaiting_explicit_wait" {
		t.Fatalf("negative-only instruction armed an action: %v", got)
	}
	s.pilot = &pilotTurn{origin: p, epoch: epoch, published: true, item: "old", text: "Wait until I say now"}
	if got, sent := s.handleDeferredSetting(first, &dcsToolCall{Name: "defer_pilot_setting"}, object{"intent": "JESTER.TUNE_ARC182_PRESET", "channel": 5.0}); sent || got["result"] != "awaiting_explicit_wait" {
		t.Fatalf("old input armed an action: %v", got)
	}
	s.pilot = &pilotTurn{origin: p, epoch: epoch, published: true, item: "first", text: "Wait until I say now"}
	original := object{"intent": "JESTER.TUNE_ARC182_PRESET", "channel": 5.0}
	result, dispatched := s.handleDeferredSetting(first, &dcsToolCall{Name: "defer_pilot_setting"}, original)
	if result["result"] != "pending" || dispatched || posts.Load() != 0 {
		t.Fatalf("defer: %v %v", result, dispatched)
	}
	original["channel"] = 17.0
	second := &generation{origin: p, epoch: epoch, dcs: turn, token: 2, dcsInputItem: "second"}
	s.generation = second
	call := &dcsToolCall{Name: "resolve_deferred_setting", CallID: "call", ItemID: "item"}
	for _, speech := range []string{"not now", "when I say now", "아직 지금 하지 마", "I said now earlier", "now?"} {
		s.pilot = &pilotTurn{origin: p, epoch: epoch, published: true, item: "second", text: speech}
		got, sent := s.handleDeferredSetting(second, call, object{"decision": "now"})
		if sent || got["result"] != "awaiting_explicit_now" || posts.Load() != 0 {
			t.Fatalf("early trigger %q: %v", speech, got)
		}
	}
	s.pilot = &pilotTurn{origin: p, epoch: epoch, published: true, item: "second", text: "now"}
	got, sent := s.handleDeferredSetting(second, call, object{"decision": "now"})
	if !sent || got != nil {
		t.Fatalf("now: %v %v", got, sent)
	}
	select {
	case raw := <-s.events:
		event := raw.(dcsToolResult)
		if event.result["outcome"] != "queued" {
			t.Fatal(event.result)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("missing Core completion")
	}
	if posts.Load() != 1 || received["channel"] != float64(5) {
		t.Fatalf("mutable or repeated action: %v, %d", received, posts.Load())
	}
	got, sent = s.handleDeferredSetting(second, call, object{"decision": "now"})
	if sent || got["result"] != "not_found" || posts.Load() != 1 {
		t.Fatalf("replayed now: %v %v", got, sent)
	}
	third := &generation{origin: p, epoch: epoch, dcs: turn, token: 3, dcsInputItem: "third"}
	s.generation = third
	s.pilot = &pilotTurn{origin: p, epoch: epoch, published: true, item: "third", text: "Wait until I say now"}
	got, sent = s.handleDeferredSetting(third, &dcsToolCall{Name: "defer_pilot_setting"}, object{"intent": "JESTER.TUNE_TACAN", "channel": 33.0, "band": "X", "mode": "TR"})
	if sent || got["result"] != "pending" {
		t.Fatal(got)
	}
	// A new turn has its own dispatch gate.
	nextTurn := &dcsTurn{ctx: ctx, route: route, actions: true, manualAuthority: ctx}
	nextTurn.baseline.Store(&baseline)
	nextTurn.coreTools.Store(turn.coreTools.Load())
	fourth := &generation{origin: p, epoch: epoch, dcs: nextTurn, token: 4, dcsInputItem: "fourth"}
	s.generation = fourth
	s.pilot = &pilotTurn{origin: p, epoch: epoch, published: true, item: "fourth", text: "now"}
	dropReply.Store(true)
	got, sent = s.handleDeferredSetting(fourth, call, object{"decision": "now"})
	if !sent || got != nil {
		t.Fatalf("drop dispatch: %v", got)
	}
	select {
	case raw := <-s.events:
		event := raw.(dcsToolResult)
		if event.result["outcome"] != "unknown" {
			t.Fatal(event.result)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("missing unknown result")
	}
	got, sent = s.handleDeferredSetting(fourth, call, object{"decision": "now"})
	if sent || got["result"] != "not_found" || posts.Load() != 2 {
		t.Fatalf("unknown resent: %v %v %d", got, sent, posts.Load())
	}
}

func TestDeferredSettingCancelAndBindingChange(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	mission := "mission"
	baseline := coreContext{Binding: coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}}
	baseline.Lifecycle.Status = "active"
	turn := &dcsTurn{ctx: ctx, actions: true, manualAuthority: ctx}
	turn.baseline.Store(&baseline)
	epoch := &deliveryEpoch{}
	p := &voiceAttachment{epoch: epoch}
	op := &voiceOperation{ctx: ctx}
	g := &generation{origin: p, epoch: epoch, dcs: turn, token: 1, dcsInputItem: "first"}
	s := &voiceService{ctx: ctx, current: p, operation: op, generation: g}
	s.pilot = &pilotTurn{origin: p, epoch: epoch, published: true, item: "first", text: "wait until I say now"}
	args := object{"intent": "JESTER.TUNE_TACAN", "channel": 33.0, "band": "X", "mode": "TR"}
	if got, _ := s.handleDeferredSetting(g, &dcsToolCall{Name: "defer_pilot_setting"}, args); got["result"] != "pending" {
		t.Fatal(got)
	}
	s.pilot.text = "cancel"
	if got, _ := s.handleDeferredSetting(g, &dcsToolCall{Name: "resolve_deferred_setting"}, object{"decision": "cancel"}); got["result"] != "cancelled" {
		t.Fatal(got)
	}
	s.pilot.text = "wait until I say now"
	if got, _ := s.handleDeferredSetting(g, &dcsToolCall{Name: "defer_pilot_setting"}, args); got["result"] != "pending" {
		t.Fatal(got)
	}
	changed := baseline
	changed.Binding.Revision++
	turn.baseline.Store(&changed)
	g.token = 2
	g.dcsInputItem = "second"
	s.pilot = &pilotTurn{origin: p, epoch: epoch, published: true, item: "second", text: "지금"}
	got, sent := s.handleDeferredSetting(g, &dcsToolCall{Name: "resolve_deferred_setting"}, object{"decision": "now"})
	if sent || got["result"] != "context_changed" || op.pendingSetting != nil {
		t.Fatalf("stale setting: %v", got)
	}
}
func TestDeferredSettingProviderReadback(t *testing.T) {
	var writes atomic.Int32
	snapshot := object{"observation_id": "obs", "binding": object{"core_instance_id": "core", "mission_id": "mission", "generation": 1, "player_revision": 1},
		"lifecycle": object{"status": "active"}, "sources": []object{{"source_id": "dcs_lua", "connected": true, "stale": false}, {"source_id": "vaicom_state", "connected": true, "stale": false}}}
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/v1/context/snapshot":
			_ = json.NewEncoder(w).Encode(snapshot)
		case "/v1/tools":
			_ = json.NewEncoder(w).Encode(object{"binding": object{"instance": "core", "mission": object{"mission": "mission", "generation": 1, "player_revision": 1}}, "tools": []object{
				{"id": "execute_jester", "readOnly": false, "tool": dcsTool("execute_jester", "Jester", object{"intent": object{"type": "string"}}, "intent")},
				{"id": "query_flight_state", "readOnly": true, "tool": dcsTool("query_flight_state", "Flight", object{})}}})
		case "/v1/stream":
			w.Header().Set("Content-Type", "text/event-stream")
			writeTestContextEvent(w, snapshot, 1)
			<-r.Context().Done()
		case "/v1/tools/call":
			var request object
			_ = json.NewDecoder(r.Body).Decode(&request)
			if request["name"] == "execute_jester" {
				writes.Add(1)
				_ = json.NewEncoder(w).Encode(object{"outcome": "queued", "executed": true, "trace_id": request["trace_id"]})
			} else {
				_ = json.NewEncoder(w).Encode(object{"status": "current", "readings": object{"radios": []object{{"name": "ARC-182", "frequency_mhz": 251.0}}}})
			}
		default:
			http.NotFound(w, r)
		}
	}))
	defer core.Close()
	defer core.CloseClientConnections()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) { c.mode = "dcs"; c.dcs = route })
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	authenticateManualCore(t, p, fixtureToken)
	p.send(object{"type": "start", "request_id": 3})
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	f.watch(f.peers)
	first := dcsTestTurn(f, p, op, 4, 1, nil)
	proposeDCSTool(f, first["metadata"].(object)["turn"].(string), "hold", "defer_pilot_setting", `{"intent":"JESTER.TUNE_ARC182_PRESET","channel":5}`)
	f.wsBarrier()
	f.noCreate()
	f.provider(pilotFinal("pilot-1", "Hold the radio preset until I say now"))
	p.read("transcript")
	item := f.wsCommand("conversation.item.create")["item"].(object)
	var result object
	_ = json.Unmarshal([]byte(item["output"].(string)), &result)
	if result["result"] != "pending" || writes.Load() != 0 {
		t.Fatalf("hold: %v", result)
	}
	ack := f.wsCommand("response.create")["response"].(object)
	f.provider(object{"type": "response.created", "response": object{"id": "hold-ack", "metadata": ack["metadata"]}})
	f.provider(object{"type": "response.done", "response": object{"id": "hold-ack", "status": "completed", "output": []object{}}})
	p.status(op, false, false)
	second := dcsTestTurn(f, p, op, 6, 2, nil, "call-item-hold")
	proposeDCSTool(f, second["metadata"].(object)["turn"].(string), "now", "resolve_deferred_setting", `{"decision":"now"}`)
	f.wsBarrier()
	f.noCreate()
	if writes.Load() != 0 {
		t.Fatal("action executed before explicit pilot transcript")
	}
	f.provider(pilotFinal("pilot-2", "now"))
	p.read("transcript")
	item = f.wsCommand("conversation.item.create")["item"].(object)
	result = object{}
	_ = json.Unmarshal([]byte(item["output"].(string)), &result)
	if result["outcome"] != "queued" || writes.Load() != 1 {
		t.Fatalf("queued action: %v", result)
	}
	next := f.wsCommand("response.create")["response"].(object)
	if !strings.Contains(next["instructions"].(string), "read the relevant cockpit setting") {
		t.Fatalf("missing readback instruction: %v", next)
	}
	for _, entry := range next["tools"].([]any) {
		if entry.(object)["name"] == "execute_jester" {
			t.Fatal("continuation reoffered action")
		}
	}
	f.provider(object{"type": "response.created", "response": object{"id": "first-read", "metadata": next["metadata"]}})
	f.provider(dcsToolTerminal("read", "query_flight_state", `{}`))
	read := f.wsCommand("conversation.item.create")["item"].(object)
	var observed object
	_ = json.Unmarshal([]byte(read["output"].(string)), &observed)
	if observed["status"] != "current" {
		t.Fatalf("readback unavailable: %v", observed)
	}
	readings := observed["readings"].(map[string]any)
	radios := readings["radios"].([]any)
	if radios[0].(map[string]any)["frequency_mhz"] != 251.0 {
		t.Fatalf("radio frequency missing from readback: %v", observed)
	}
	if writes.Load() != 1 {
		t.Fatalf("repeated action: %d", writes.Load())
	}
}

func TestDeferredPilotUtteranceGrounding(t *testing.T) {
	epoch := &deliveryEpoch{}
	p := &voiceAttachment{epoch: epoch}
	g := &generation{origin: p, epoch: epoch, dcsInputItem: "item"}
	pilot := &pilotTurn{origin: p, epoch: epoch, item: "item", published: true}
	for _, text := range []string{"아직 주파수 바꾸지 마. 내가 지금이라고 하면 바꿔.", "Hold until I say now"} {
		pilot.text = text
		if !deferredWaitSpoken(pilot, g) {
			t.Fatalf("valid hold missed %q", text)
		}
	}
	for _, text := range []string{"하지 마", "Do not tune this radio", "Should I wait?"} {
		pilot.text = text
		if deferredWaitSpoken(pilot, g) {
			t.Fatalf("negative/question armed %q", text)
		}
	}
	for _, text := range []string{"now?", "not now", "I said now earlier", "지금이라고 하면 바꿔"} {
		pilot.text = text
		if deferredNowSpoken(pilot, g) {
			t.Fatalf("non-release accepted %q", text)
		}
	}
	pilot.text = "now"
	pilot.item = "old"
	if deferredNowSpoken(pilot, g) {
		t.Fatal("stale transcript accepted")
	}
}
