package voice

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"reflect"
	"strings"
	"sync/atomic"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
)

func TestManualCoreCatalogReadsAndWithdrawal(t *testing.T) {
	mission := "mission-1"
	baseline := coreContext{
		Binding:           coreBinding{Instance: "core-1", Mission: &mission, Sequence: 7, Revision: 3},
		ReferenceRevision: 4,
	}
	baseline.Lifecycle.Status = "active"
	baseline.ObservationValidity = map[string]string{"source": "1"}
	if err := json.Unmarshal([]byte(`[{"source_id":"dcs_lua","connected":true,"stale":false},{"source_id":"vaicom_state","connected":true,"stale":false}]`), &baseline.Sources); err != nil {
		t.Fatal(err)
	}
	flight := object{"status": "current", "readings": object{"altitude_ft": 0.0}, "summary": object{"airborne": false, "power_state": nil, "phase": nil, "phase_confidence": nil}}
	missionResult := object{"version": float64(1), "call_id": "fixture-call", "binding": object{"core_instance_id": "core-1", "mission_id": mission, "generation": float64(7), "player_revision": float64(3)}, "observation_id": "observation-1", "status": "ok", "error": nil, "data": object{"kind": "mission", "mission_id": mission, "reference_revision": float64(4), "title": "Fixture mission"}, "limitations": []any{}, "omitted_count": float64(0), "next_cursor": nil}
	catalog := object{"binding": object{"instance": "core-1", "mission": object{"mission": mission, "generation": float64(7), "player_revision": float64(3)}}, "tools": []object{
		{"id": "query_flight_state", "readOnly": true, "tool": dcsTool("query_flight_state", "Core flight", object{})},
		{"id": "query_mission", "readOnly": true, "tool": coremodule.ReadToolDescriptors[len(coremodule.ReadToolDescriptors)-1]},
		{"id": "execute_jester", "readOnly": false, "tool": dcsTool("execute_jester", "Core action", object{"intent": object{"type": "string"}}, "intent")},
	}}
	var posts atomic.Int32
	var sourceLost, bindingChanged atomic.Bool
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer "+fixtureToken {
			t.Error("missing Core credential")
			http.Error(w, "denied", 401)
			return
		}
		switch r.URL.Path {
		case "/v1/context/snapshot", "/v1/state":
			current := baseline
			if sourceLost.Load() {
				current.ObservationValidity = map[string]string{"source": "2"}
			}
			if bindingChanged.Load() {
				current.Binding.Revision++
			}
			if r.URL.Path == "/v1/state" {
				_ = json.NewEncoder(w).Encode(object{"context": current})
				return
			}
			_ = json.NewEncoder(w).Encode(current)
		case "/v1/tools":
			_ = json.NewEncoder(w).Encode(catalog)
		case "/v1/tools/call":
			posts.Add(1)
			var request object
			if err := json.NewDecoder(r.Body).Decode(&request); err != nil {
				t.Error(err)
				return
			}
			if !reflect.DeepEqual(request["binding"], catalog["binding"]) {
				t.Error("Core binding changed in transit")
			}
			switch request["name"] {
			case "query_flight_state":
				_ = json.NewEncoder(w).Encode(object{"data": flight, "observation": object{"binding": baseline.Binding, "scopes": map[string]string{"source": "1"}}})
			case "query_mission":
				if !reflect.DeepEqual(request["arguments"], object{"section": "summary", "cursor": nil}) {
					t.Error("mission selector changed")
				}
				_ = json.NewEncoder(w).Encode(object{"data": missionResult, "observation": object{"binding": baseline.Binding, "scopes": map[string]string{"source": "1"}}})
			default:
				t.Errorf("unexpected Core mutation POST %v", request["name"])
			}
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
	// This deliberately uses the non-supervised route without an attachment.
	turn := &dcsTurn{core: &fixtureDirectTurn{}, ctx: ctx, route: route, actions: false}
	fixtureCoreTurn(turn).Baseline.Store(&baseline)
	if err := turn.loadCoreCatalog(ctx, baseline); err != nil {
		t.Fatal(err)
	}
	tools := turn.availableTools(false, false)
	if len(tools) != 2 || tools[0]["name"] != "query_flight_state" || tools[1]["name"] != "query_mission" {
		t.Fatalf("manual catalog: %v", tools)
	}
	read := calls.Call{Name: "query_flight_state", Arguments: "{}", CallID: "flight"}
	if got := turn.currentResult(read, turn.handle(ctx, read)); !reflect.DeepEqual(got, flight) {
		t.Fatalf("flight result differs from Core: %v", got)
	}
	missionCall := calls.Call{Name: "query_mission", Arguments: `{"section":"summary","cursor":null}`, CallID: "mission"}
	if got := turn.currentResult(missionCall, turn.handle(ctx, missionCall)); !reflect.DeepEqual(got, missionResult) {
		t.Fatalf("mission result differs from Core: %v", got)
	}
	action := calls.Call{Name: "execute_jester", Arguments: `{"intent":"JESTER.NAV_WPT_NEXT"}`, CallID: "mutation"}
	if got := turn.handle(ctx, action); got["outcome"] != "rejected" || posts.Load() != 2 {
		t.Fatalf("unauthorized mutation sent: %v, posts=%d", got, posts.Load())
	}

	pending := turn.handle(ctx, calls.Call{Name: "query_flight_state", Arguments: "{}", CallID: "withdraw-source"})
	sourceLost.Store(true)
	if got := turn.currentResult(calls.Call{Name: "query_flight_state", Arguments: "{}", CallID: "withdraw-source"}, pending); got["status"] == "current" {
		t.Fatalf("stale observation delivered: %v", got)
	}
	sourceLost.Store(false)
	pending = turn.handle(ctx, calls.Call{Name: "query_flight_state", Arguments: "{}", CallID: "withdraw-player"})
	bindingChanged.Store(true)
	if got := turn.currentResult(calls.Call{Name: "query_flight_state", Arguments: "{}", CallID: "withdraw-player"}, pending); got["status"] == "current" {
		t.Fatalf("old player observation delivered: %v", got)
	}
}

func TestManualCoreCatalogMissingFailsClosed(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	mission := "mission"
	baseline := coreContext{Binding: coreBinding{Instance: "core", Mission: &mission, Sequence: 1, Revision: 1}}
	baseline.Lifecycle.Status = "active"
	var posts atomic.Int32
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method == http.MethodPost {
			posts.Add(1)
		}
		http.Error(w, "catalog unavailable", http.StatusServiceUnavailable)
	}))
	defer core.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	turn := &dcsTurn{core: &fixtureDirectTurn{}, ctx: ctx, route: route, actions: false}
	fixtureCoreTurn(turn).Baseline.Store(&baseline)
	if err := turn.loadCoreCatalog(ctx, baseline); err == nil {
		t.Fatal("unavailable catalog accepted")
	}
	if tools := turn.availableTools(false, false); len(tools) != 0 {
		t.Fatalf("legacy tools offered: %v", tools)
	}
	call := calls.Call{Name: "query_flight_state", Arguments: "{}", CallID: "missing"}
	if got := turn.handle(ctx, call); got["reason"] != "core_catalog_unavailable" || posts.Load() != 0 {
		t.Fatalf("missing catalog was not fail-closed: %v", got)
	}
}

func TestManualNativeCoreReadsMatchActualResults(t *testing.T) {
	binary := os.Getenv("KIKI_RIO_TEST_CORE")
	if binary == "" {
		t.Skip("set KIKI_RIO_TEST_CORE to native fixture")
	}
	route := nativeDCSFixture(t, binary, "ready")
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	baseline, err := route.readContext(ctx)
	if err != nil || !baseline.Usable() {
		t.Fatalf("baseline: %v", err)
	}
	turn := &dcsTurn{core: &fixtureDirectTurn{}, ctx: ctx, route: route, actions: false}
	fixtureCoreTurn(turn).Baseline.Store(&baseline)
	if _, err = turn.verifyBinding(); err != nil {
		t.Fatalf("catalog: %v", err)
	}
	if fixtureCoreTurn(turn).Catalog.Load() == nil {
		t.Fatal("manual route did not retain Core catalog")
	}
	for _, c := range []struct {
		name, args string
		arguments  object
	}{
		{"query_flight_state", "{}", object{}},
		{"query_mission", `{"section":"summary","cursor":null}`, object{"section": "summary", "cursor": nil}},
	} {
		t.Run(c.name, func(t *testing.T) {
			call := calls.Call{Name: c.name, Arguments: c.args, CallID: c.name}
			got := turn.currentResult(call, turn.handle(ctx, call))
			var expected object
			err := route.readJSON(ctx, "/v1/tools/call", object{"name": c.name, "arguments": c.arguments, "binding": fixtureCoreTurn(turn).Catalog.Load().Binding}, 128<<10, &expected)
			if err != nil {
				t.Fatal(err)
			}
			// Each structured query has a new request ID.
			delete(got, "call_id")
			delete(expected, "call_id")
			if !reflect.DeepEqual(got, expected) {
				t.Fatalf("manual=%v Core=%v", got, expected)
			}
		})
	}
}
