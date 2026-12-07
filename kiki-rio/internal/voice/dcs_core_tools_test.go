package voice

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
)

func TestOwnedDCSUsesCoreCatalogAndCallsOnce(t *testing.T) {
	mission := "mission-1"
	baseline := coreContext{
		Binding: coreBinding{Instance: "core-1", Mission: &mission, Sequence: 7, Revision: 3},
	}
	baseline.Lifecycle.Status = "active"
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
				snapshot.Sources = nil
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
				Name      string `json:"name"`
				Arguments object `json:"arguments"`
				Binding   object `json:"binding"`
			}
			if json.NewDecoder(r.Body).Decode(&request) != nil || request.Binding["instance"] != "core-1" {
				t.Error("Core catalog binding not forwarded")
				http.Error(w, "bad request", http.StatusBadRequest)
				return
			}
			if request.Name == "query_flight_state" {
				_ = json.NewEncoder(w).Encode(object{"status": "current", "readings": object{"altitude_ft": 0}})
				return
			}
			_ = json.NewEncoder(w).Encode(object{"outcome": "executed", "intent": request.Arguments["intent"]})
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
	turn := &dcsTurn{ctx: ctx, route: route, attachment: &integrationDCSConn{ctx: ctx}, actions: true}
	turn.baseline.Store(&baseline)
	if err := turn.loadCoreCatalog(ctx, baseline); err != nil {
		t.Fatal(err)
	}
	if tools := turn.availableTools(false, false); len(tools) != 2 || tools[0]["description"] != "Core flight" {
		t.Fatalf("Core definitions not offered: %v", tools)
	}
	if tools := turn.availableTools(true, true); len(tools) != 1 || tools[0]["name"] != "query_flight_state" {
		t.Fatalf("follow-up did not restrict Core catalog to reads: %v", tools)
	}
	read := dcsToolCall{Name: "query_flight_state", Arguments: "{}", CallID: "read-1"}
	result := turn.currentResult(read, turn.handle(ctx, read))
	if result["status"] != "current" || result["readings"].(map[string]any)["altitude_ft"] != float64(0) {
		t.Fatalf("Core result was reshaped: %v", result)
	}
	if cached := turn.handle(ctx, read); cached["status"] != "current" || posts.Load() != 1 {
		t.Fatalf("cached read was resent: %v", cached)
	}
	action := dcsToolCall{Name: "execute_jester", Arguments: `{"intent":"JESTER.NAV_WPT_NEXT"}`, CallID: "action-1"}
	if got := turn.handle(ctx, action); got["outcome"] != "executed" || posts.Load() != 2 {
		t.Fatalf("action result differs from Core: %v", got)
	}
	withdrawLua.Store(true)
	if turn.observationCurrent() {
		t.Fatal("retained flight reading after its source was withdrawn")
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
	turn := &dcsTurn{route: route}
	if err := turn.loadCoreCatalog(context.Background(), baseline); err == nil || turn.coreTools.Load() != nil {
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
	turn := &dcsTurn{route: route}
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
	turn := &dcsTurn{ctx: ctx, route: route, attachment: &integrationDCSConn{ctx: ctx}, actions: true}
	turn.baseline.Store(&baseline)
	if err := turn.loadCoreCatalog(ctx, baseline); err != nil {
		t.Fatal(err)
	}
	action := dcsToolCall{Name: "execute_jester", Arguments: `{"intent":"JESTER.NAV_WPT_NEXT"}`, CallID: "action-1"}
	result := turn.handle(ctx, action)
	if result["outcome"] != "unknown" || result["reason"] != "core_response_unconfirmed" || posts.Load() != 1 {
		t.Fatalf("lost reply was not reported as an unknown single dispatch: %v, posts=%d", result, posts.Load())
	}
}
