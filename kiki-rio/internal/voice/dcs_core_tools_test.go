package voice

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"sync/atomic"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
)

func TestOwnedDCSUsesCoreCatalogAndCallsOnce(t *testing.T) {
	mission := "mission-1"
	baseline := coreContext{
		Binding: coreBinding{Instance: "core-1", Mission: &mission, Sequence: 7, Revision: 3},
	}
	baseline.Lifecycle.Status = "active"
	baseline.ObservationValidity = map[string]string{"flight": "1"}
	_ = json.Unmarshal([]byte(`[{"source_id":"dcs_lua","connected":true,"stale":false}]`), &baseline.Sources)
	var posts atomic.Int32
	var withdrawLua atomic.Bool
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer "+fixtureToken {
			http.Error(w, "unauthorized", http.StatusUnauthorized)
			return
		}
		switch r.URL.Path {
		case "/v1/context/snapshot":
			snapshot := baseline
			if withdrawLua.Load() {
				snapshot.ObservationValidity = map[string]string{"flight": "2"}
			}
			_ = json.NewEncoder(w).Encode(snapshot)
		case "/v1/tools":
			_ = json.NewEncoder(w).Encode(object{
				"binding": object{"instance": "core-1", "mission": object{"mission": mission, "generation": 7, "player_revision": 3}},
				"tools": []object{
					{"id": "query_flight_state", "readOnly": true, "tool": dcsTool("query_flight_state", "Core flight", object{})},
					{"id": "execute_jester", "readOnly": false, "tool": dcsTool("execute_jester", "Core Jester", object{"intent": object{"type": "string"}}, "intent")},
				},
			})
		case "/v1/tools/call":
			posts.Add(1)
			var request struct {
				Name               string `json:"name"`
				Arguments          object `json:"arguments"`
				Binding            object `json:"binding"`
				TraceID            string `json:"trace_id"`
				IncludeObservation bool   `json:"include_observation"`
			}
			if json.NewDecoder(r.Body).Decode(&request) != nil || request.Binding["instance"] != "core-1" {
				t.Error("Core catalog binding not forwarded")
				http.Error(w, "bad request", http.StatusBadRequest)
				return
			}
			if request.Name == "query_flight_state" {
				if !request.IncludeObservation {
					t.Error("read omitted the Core observation request")
				}
				_ = json.NewEncoder(w).Encode(object{"data": object{"status": "partial", "data": object{"readings": object{"altitude_ft": 0}}}, "observation": object{"binding": baseline.Binding, "scopes": map[string]string{"flight": "1"}}})
				return
			}
			_ = json.NewEncoder(w).Encode(object{"outcome": "executed", "executed": true, "trace_id": request.TraceID})
		default:
			http.NotFound(w, r)
		}
	}))
	defer core.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	turn := &dcsTurn{core: &fixtureDirectTurn{}, ctx: ctx, route: route, attachment: &integrationDCSConn{ctx: ctx}, actions: true}
	fixtureCoreTurn(turn).Baseline.Store(&baseline)
	if err := turn.loadCoreCatalog(ctx, baseline); err != nil {
		t.Fatal(err)
	}
	if tools := turn.availableTools(false, false); len(tools) != 2 || tools[0]["description"] != "Core flight" {
		t.Fatalf("Core definitions not offered: %v", tools)
	}
	if tools := turn.availableTools(true, true); len(tools) != 1 || tools[0]["name"] != "query_flight_state" {
		t.Fatalf("follow-up did not restrict Core catalog to reads: %v", tools)
	}
	read := calls.Call{Name: "query_flight_state", Arguments: "{}", CallID: "read-1"}
	result := turn.currentResult(read, turn.handle(ctx, read))
	if result["status"] != "partial" || result["data"].(object)["readings"].(map[string]any)["altitude_ft"] != float64(0) {
		t.Fatalf("Core result was reshaped: %v", result)
	}
	if cached := turn.handle(ctx, read); cached["status"] != "partial" || posts.Load() != 1 {
		t.Fatalf("cached read was resent: %v", cached)
	}
	action := calls.Call{Name: "execute_jester", Arguments: `{"intent":"JESTER.NAV_WPT_NEXT"}`, CallID: "action-1"}
	if got := turn.handle(ctx, action); got["outcome"] != "executed" || posts.Load() != 2 {
		t.Fatalf("action result differs from Core: %v", got)
	}
	withdrawLua.Store(true)
	if turn.observationCurrent() {
		t.Fatal("retained flight reading after its source was withdrawn")
	}
}

func TestCoreObservationProofControlsReadDelivery(t *testing.T) {
	mission := "mission"
	binding := coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}
	proof := observationProof{Binding: binding, Scopes: map[string]string{"radio": "a"}}
	for _, tc := range []struct {
		name     string
		validity map[string]string
		want     bool
	}{
		{"same scope", map[string]string{"radio": "a", "unrelated": "changed"}, true},
		{"withdrawn", map[string]string{"radio": "b"}, false},
		{"missing scope", map[string]string{"other": "a"}, false},
		{"missing snapshot", nil, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if got := proof.Matches(binding, tc.validity); got != tc.want {
				t.Fatalf("matches = %t, want %t", got, tc.want)
			}
		})
	}
}

func TestCoreReadRequiresValidObservationAndKeepsUnavailableData(t *testing.T) {
	mission := "mission"
	baseline := coreContext{Binding: coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1},
		ObservationValidity: map[string]string{"source": "v1"}}
	baseline.Lifecycle.Status = "active"
	for _, tc := range []struct {
		name  string
		reply object
		want  string
	}{
		{"unavailable", object{"data": object{"status": "unavailable", "data": object{}}, "observation": object{"binding": baseline.Binding, "scopes": object{"source": "v1"}}}, "unavailable"},
		{"empty_value", object{"data": object{"status": "empty"}, "observation": object{"binding": baseline.Binding, "scopes": object{"source": "v1"}}}, ""},
		{"missing_proof", object{"data": object{"status": "current"}}, ""},
		{"wrong_binding", object{"data": object{"status": "current"}, "observation": object{"binding": coreBinding{Instance: "different", Mission: &mission}, "scopes": object{"source": "v1"}}}, ""},
		{"empty_scopes", object{"data": object{"status": "current"}, "observation": object{"binding": baseline.Binding, "scopes": object{}}}, ""},
		{"missing_revision", object{"data": object{"status": "current"}, "observation": object{"binding": object{"core_instance_id": "core", "mission_id": "mission", "generation": 1}, "scopes": object{"source": "v1"}}}, ""},
		{"missing_scopes", object{"data": object{"status": "current"}, "observation": object{"binding": baseline.Binding}}, ""},
	} {
		t.Run(tc.name, func(t *testing.T) {
			core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.URL.Path == "/v1/context/snapshot" {
					_ = json.NewEncoder(w).Encode(baseline)
					return
				}
				_ = json.NewEncoder(w).Encode(tc.reply)
			}))
			defer core.Close()
			route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
			if err != nil {
				t.Fatal(err)
			}
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			turn := &dcsTurn{core: &fixtureDirectTurn{}, route: route, ctx: ctx}
			fixtureCoreTurn(turn).Baseline.Store(&baseline)
			fixtureCoreTurn(turn).Catalog.Store(&ownedCoreCatalog{Tools: []object{{"id": "query_flight_state", "readOnly": true}}})
			call := calls.Call{Name: "query_flight_state", Arguments: "{}", CallID: "read"}
			result := turn.currentResult(call, turn.handle(ctx, call))
			if tc.want == "" {
				expected := "core_observation_unavailable"
				if tc.name == "wrong_binding" {
					expected = "context_changed"
				}
				if result["reason"] != expected {
					t.Fatalf("unexpected invalid proof outcome: %v", result)
				}
			} else if result["status"] != tc.want {
				t.Fatalf("lost Core result: %v", result)
			}
		})
	}
}

func TestFailedProofDoesNotFenceNextTurn(t *testing.T) {
	mission := "mission"
	baseline := coreContext{Binding: coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1},
		ObservationValidity: map[string]string{"source": "v1"}}
	baseline.Lifecycle.Status = "active"
	var requests atomic.Int32
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/v1/context/snapshot" {
			_ = json.NewEncoder(w).Encode(baseline)
			return
		}
		if requests.Add(1) == 1 {
			_ = json.NewEncoder(w).Encode(object{"data": object{"status": "current"}})
			return
		}
		_ = json.NewEncoder(w).Encode(object{"data": object{"status": "current", "data": object{"readings": object{"radios": []any{}}}}, "observation": object{
			"binding": baseline.Binding, "scopes": object{"source": "v1"},
		}})
	}))
	defer core.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	newTurn := func() *dcsTurn {
		turn := &dcsTurn{core: &fixtureDirectTurn{}, route: route, ctx: ctx}
		fixtureCoreTurn(turn).Baseline.Store(&baseline)
		fixtureCoreTurn(turn).Catalog.Store(&ownedCoreCatalog{Tools: []object{{"id": "query_flight_state", "readOnly": true}}})
		return turn
	}
	call := calls.Call{Name: "query_flight_state", Arguments: "{}", CallID: "read"}
	old := newTurn()
	result := old.currentResult(call, old.handle(ctx, call))
	if result["reason"] != "core_observation_unavailable" {
		t.Fatalf("malformed read result: %v", result)
	}
	op := &voiceOperation{dcsCurrent: &baseline, dcsLast: &baseline}
	s := &voiceService{operation: op}
	s.onDCSToolResult(dcsToolResult{operation: op, generation: &generation{dcs: old, retired: true, tools: retiredTools(&call)}, call: &call, result: result})
	if op.dcsFenced != nil || op.dcsCurrent != &baseline {
		t.Fatal("malformed proof fenced the current flight")
	}
	next := newTurn()
	result = next.currentResult(call, next.handle(ctx, call))
	if result["status"] != "current" || requests.Load() != 2 {
		t.Fatalf("subsequent same-flight read failed: %v, calls=%d", result, requests.Load())
	}
}

func TestWithdrawnProofRetiresTurnWithoutFencingFlight(t *testing.T) {
	mission := "mission"
	binding := coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}
	current := &coreContext{Binding: binding, ObservationValidity: map[string]string{"source": "v2"}}
	current.Lifecycle.Status = "active"
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_ = json.NewEncoder(w).Encode(current)
	}))
	defer core.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	turn := &dcsTurn{core: &fixtureDirectTurn{}, route: route, ctx: context.Background()}
	fixtureCoreTurn(turn).Baseline.Store(current)
	fixtureCoreTurn(turn).Catalog.Store(&ownedCoreCatalog{Tools: []object{{"id": "query_flight_state", "readOnly": true}}})
	call := calls.Call{Name: "query_flight_state"}
	pending := &dcsObservation{Proof: observationProof{Binding: binding, Scopes: map[string]string{"source": "v1"}}}
	if result := turn.qualifyResult(context.Background(), call, object{"status": "current"}, pending); result["reason"] != "observation_withdrawn" {
		t.Fatalf("changed token was not withdrawn: %v", result)
	}
	op := &voiceOperation{dcsCurrent: current, dcsLast: current}
	generation := &generation{token: 7, dcs: turn}
	service := &voiceService{operation: op, generation: generation}
	service.retireDCSWriterTurn(dcsWriterWithdrawal{operation: op, turn: 7, rejected: &binding, withdrawn: true})
	if op.dcsCurrent != current || op.dcsFenced != nil {
		t.Fatal("withdrawn observation fenced the current flight")
	}
	// An SSE gap revokes this turn even if a later HTTP snapshot happens
	// to contain the same binding and token.
	fixtureCoreTurn(turn).Baseline.Store(nil)
	pending.Proof.Scopes["source"] = "v2"
	if result := turn.qualifyResult(context.Background(), call, object{"status": "current"}, pending); result["reason"] != "observation_withdrawn" {
		t.Fatalf("pre-gap reading survived reconnection: %v", result)
	}
}

func TestOwnedCoreCatalogRejectsDifferentPlayer(t *testing.T) {
	mission := "mission-1"
	baseline := coreContext{Binding: coreBinding{Instance: "core-1", Mission: &mission, Sequence: 7, Revision: 3}}
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_ = json.NewEncoder(w).Encode(object{"binding": object{"instance": "core-1", "mission": object{"mission": mission, "generation": 7, "player_revision": 4}}, "tools": []object{}})
	}))
	defer core.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	turn := &dcsTurn{core: &fixtureDirectTurn{}, route: route}
	if err := turn.loadCoreCatalog(context.Background(), baseline); err == nil || fixtureCoreTurn(turn).Catalog.Load() != nil {
		t.Fatal("accepted a different player's catalog")
	}
}

func TestOwnedCoreCatalogRetriesTransientBusyRead(t *testing.T) {
	mission := "mission-1"
	baseline := coreContext{Binding: coreBinding{Instance: "core-1", Mission: &mission, Sequence: 7, Revision: 3}}
	var attempts atomic.Int32
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if attempts.Add(1) == 1 {
			http.Error(w, "busy", http.StatusServiceUnavailable)
			return
		}
		_ = json.NewEncoder(w).Encode(object{"binding": object{"instance": "core-1", "mission": object{"mission": mission, "generation": 7, "player_revision": 3}}, "tools": []object{}})
	}))
	defer core.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	turn := &dcsTurn{core: &fixtureDirectTurn{}, route: route}
	if err := turn.loadCoreCatalog(context.Background(), baseline); err != nil || attempts.Load() != 2 {
		t.Fatalf("catalog unavailable after temporary contention: %v, attempts=%d", err, attempts.Load())
	}
}

func TestOwnedCoreMutationLostReplyIsUnknownAndNotRetried(t *testing.T) {
	mission := "mission-1"
	baseline := coreContext{Binding: coreBinding{Instance: "core-1", Mission: &mission, Sequence: 7, Revision: 3}}
	baseline.Lifecycle.Status = "active"
	var posts atomic.Int32
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/v1/tools" {
			_ = json.NewEncoder(w).Encode(object{
				"binding": object{"instance": "core-1", "mission": object{"mission": mission, "generation": 7, "player_revision": 3}},
				"tools":   []object{{"id": "execute_jester", "readOnly": false, "tool": dcsTool("execute_jester", "Core Jester", object{})}},
			})
			return
		}
		posts.Add(1)
		conn, _, err := w.(http.Hijacker).Hijack()
		if err == nil {
			_ = conn.Close()
		}
	}))
	defer core.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	turn := &dcsTurn{core: &fixtureDirectTurn{}, ctx: ctx, route: route, attachment: &integrationDCSConn{ctx: ctx}, actions: true}
	fixtureCoreTurn(turn).Baseline.Store(&baseline)
	if err := turn.loadCoreCatalog(ctx, baseline); err != nil {
		t.Fatal(err)
	}
	action := calls.Call{Name: "execute_jester", Arguments: `{"intent":"JESTER.NAV_WPT_NEXT"}`, CallID: "action-1"}
	result := turn.handle(ctx, action)
	if result["outcome"] != "unknown" || result["reason"] != "core_response_unconfirmed" || result["trace_id"] == "" || posts.Load() != 1 {
		t.Fatalf("lost reply was not reported as an unknown single dispatch: %v, posts=%d", result, posts.Load())
	}
}

func TestSupervisedMissingCatalogNeverFallsBack(t *testing.T) {
	mission := "mission-1"
	baseline := coreContext{Binding: coreBinding{Instance: "core-1", Mission: &mission, Sequence: 7, Revision: 3}}
	baseline.Lifecycle.Status = "active"
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	turn := &dcsTurn{core: &fixtureDirectTurn{}, ctx: ctx, route: &DCSRoute{supervised: true}, attachment: &integrationDCSConn{ctx: ctx}, actions: true}
	fixtureCoreTurn(turn).Baseline.Store(&baseline)
	call := calls.Call{Name: "execute_jester", Arguments: `{"intent":"JESTER.NAV_WPT_NEXT"}`, CallID: "action"}
	if tools := turn.availableTools(false, false); len(tools) != 0 {
		t.Fatalf("offered legacy tools without a Core catalog: %v", tools)
	}
	if tools := turn.availableTools(true, true); len(tools) != 0 {
		t.Fatalf("offered legacy follow-up tools without a Core catalog: %v", tools)
	}
	if result := turn.handle(ctx, call); result["reason"] != "core_catalog_unavailable" {
		t.Fatalf("missing catalog was not fail-closed: %v", result)
	}
}

func TestOwnedCoreNativeCatalogPublishesMissionTime(t *testing.T) {
	binary := os.Getenv("KIKI_RIO_TEST_CORE")
	if binary == "" {
		t.Skip("set KIKI_RIO_TEST_CORE for native fixture")
	}
	route := nativeDCSFixture(t, binary, "ready")
	// Use the fixture's authorized peer as the supervised connection. The
	// request still traverses the running Core's authenticated HTTP endpoints.
	base, cancel := context.WithCancel(context.Background())
	defer cancel()
	attachment := &integrationDCSConn{ctx: base, token: fixtureToken}
	ctx := context.WithValue(base, coreAttachmentContextKey{}, attachment)
	route.supervised = true
	baseline, err := route.readContext(ctx)
	if err != nil || !baseline.Usable() {
		t.Fatalf("native Core baseline unavailable: %v", err)
	}
	turn := &dcsTurn{core: &fixtureDirectTurn{}, ctx: ctx, route: route, attachment: attachment}
	fixtureCoreTurn(turn).Baseline.Store(&baseline)
	current, err := turn.verifyBinding()
	if err != nil || current == nil {
		t.Fatalf("native catalog admission failed: %v", err)
	}
	found := false
	for _, tool := range turn.availableTools(false, false) {
		found = found || tool["name"] == "query_mission_time"
	}
	if !found {
		t.Fatalf("Core catalog did not publish mission clock: %v", turn.availableTools(false, false))
	}
	call := calls.Call{Name: "query_mission_time", Arguments: "{}", CallID: "clock"}
	result := turn.currentResult(call, turn.handle(ctx, call))
	if result["status"] == nil || result["outcome"] != nil {
		t.Fatalf("native Core clock result not preserved: %v", result)
	}
	call = calls.Call{Name: "query_navigation", Arguments: `{"select":"ownship","reference_ids":[]}`, CallID: "nav"}
	result = turn.currentResult(call, turn.handle(ctx, call))
	if result["status"] != "unavailable" || result["data"] == nil || result["outcome"] != nil {
		t.Fatalf("missing navigation evidence lost its Core result: %v", result)
	}
}

func TestCoreToolOutcomeRetainsIntentAndBlockedReason(t *testing.T) {
	service := &voiceService{}
	operation := &voiceOperation{state: conversation{id: "fixture-operation"}}
	call := &calls.Call{Arguments: `{"intent":"JESTER.NAV_WPT_NEXT"}`}
	service.settleDCSOutcome(dcsToolResult{operation: operation, call: call, result: object{
		"trace_id": "fixture-trace", "outcome": "blocked", "executed": false, "blocked_reason": "CONTEXT_CHANGED",
	}})
	if len(service.outcomes) != 1 {
		t.Fatal("Core result was not retained")
	}
	record := service.outcomes[0].wire
	if record["intent_id"] != "JESTER.NAV_WPT_NEXT" || record["reason"] != "CONTEXT_CHANGED" ||
		record["result"] != "rejected" || record["trace_id"] != "fixture-trace" {
		t.Fatalf("incorrect retained Core result: %v", record)
	}
}

func TestCoreToolConflictPreservesRejectionReason(t *testing.T) {
	for _, scenario := range []struct {
		code string
		want string
	}{
		{"BINDING_CHANGED", "context_changed"},
		{"TOOL_REJECTED", "tool_rejected"},
	} {
		t.Run(scenario.code, func(t *testing.T) {
			mission := "mission-1"
			baseline := coreContext{Binding: coreBinding{Instance: "core-1", Mission: &mission, Sequence: 7, Revision: 3}}
			baseline.Lifecycle.Status = "active"
			core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.URL.Path == "/v1/tools" {
					_ = json.NewEncoder(w).Encode(object{
						"binding": object{"instance": "core-1", "mission": object{"mission": mission, "generation": 7, "player_revision": 3}},
						"tools":   []object{{"id": "execute_jester", "readOnly": false, "tool": dcsTool("execute_jester", "Jester", object{})}},
					})
					return
				}
				w.WriteHeader(http.StatusConflict)
				_ = json.NewEncoder(w).Encode(object{"error": object{"code": scenario.code}})
			}))
			defer core.Close()
			route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
			if err != nil {
				t.Fatal(err)
			}
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			turn := &dcsTurn{core: &fixtureDirectTurn{}, ctx: ctx, route: route, attachment: &integrationDCSConn{ctx: ctx}, actions: true}
			fixtureCoreTurn(turn).Baseline.Store(&baseline)
			if err := turn.loadCoreCatalog(ctx, baseline); err != nil {
				t.Fatal(err)
			}
			call := calls.Call{Name: "execute_jester", Arguments: `{"intent":"JESTER.NAV_WPT_NEXT"}`, CallID: "action"}
			if result := turn.handle(ctx, call); result["reason"] != scenario.want {
				t.Fatalf("lost Core rejection reason: %v", result)
			}
		})
	}
}
