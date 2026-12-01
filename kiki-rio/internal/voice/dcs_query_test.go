package voice

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestOwnedDCSQueriesKeepExistingCoreShapes(t *testing.T) {
	var snapshot coreContext
	if err := json.Unmarshal([]byte(`{"observation_id":"sample","binding":{"core_instance_id":"fixture","mission_id":"fixture-mission","generation":3,"player_revision":2},"lifecycle":{"status":"active"},"reference_revision":9,"aircraft":{"id":"fixture-aircraft","profile_revision":"revision-1"},"sources":[{"source_id":"vaicom_state","connected":true,"stale":false},{"source_id":"dcs_bios","connected":true,"stale":false}]}`), &snapshot); err != nil {
		t.Fatal(err)
	}
	requests := make(chan object, 4)
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/v1/context/query" || r.Header.Get("Authorization") != "Bearer "+fixtureToken {
			http.NotFound(w, r)
			return
		}
		var request object
		if json.NewDecoder(r.Body).Decode(&request) != nil {
			http.Error(w, "invalid fixture request", http.StatusBadRequest)
			return
		}
		requests <- request
		query := request["query"].(map[string]any)
		_ = json.NewEncoder(w).Encode(object{"version": 1, "call_id": request["call_id"], "binding": snapshot.Binding,
			"observation_id": "sample", "status": "partial", "data": object{"kind": query["kind"], "mission_id": "fixture-mission", "reference_revision": 9}, "next_cursor": "fixture-next"})
	}))
	defer core.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	ctx, stop := context.WithCancel(context.Background())
	defer stop()
	turn := &dcsTurn{route: route, ctx: ctx, attachment: &integrationDCSConn{}}
	turn.baseline.Store(&snapshot)
	for _, tt := range []struct{ name, args, kind string }{
		{"query_cockpit", `{"select":{"systems":["fixture"]}}`, "cockpit"},
		{"query_navigation", `{"select":"references","reference_ids":[]}`, "navigation"},
		{"query_radio_history", `{"cursor":"fixture-cursor"}`, "radio"},
		{"query_mission", `{"section":"briefing","cursor":"fixture-cursor"}`, "mission"},
	} {
		result := turn.handle(ctx, dcsToolCall{Name: tt.name, Arguments: tt.args, CallID: tt.kind})
		cursor, _ := result["next_cursor"].(*string)
		if result["outcome"] != "observed" || cursor == nil || *cursor != "fixture-next" {
			t.Fatalf("query %s lost result or cursor: %v", tt.name, result)
		}
		request := <-requests
		query := request["query"].(map[string]any)
		if query["kind"] != tt.kind || request["binding"].(map[string]any)["core_instance_id"] != "fixture" {
			t.Fatalf("query %s lost captured binding: %v", tt.name, request)
		}
		if tt.kind == "cockpit" && (query["aircraft_id"] != "fixture-aircraft" || query["profile_revision"] != "revision-1") {
			t.Fatalf("cockpit query lost captured profile: %v", query)
		}
	}
	rejected := turn.handle(ctx, dcsToolCall{Name: "query_radio_history", Arguments: `{"binding":{"core_instance_id":"model-supplied"}}`, CallID: "invalid"})
	if rejected["reason"] != "invalid_arguments" || len(requests) != 0 {
		t.Fatalf("model-supplied binding was forwarded: %v", rejected)
	}
}
