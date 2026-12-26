package voice

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
)

func TestOwnedDCSContinuationAdmitsReadsOnly(t *testing.T) {
	descriptors := []object{
		{"id": "query_navigation", "readOnly": true, "tool": dcsTool("query_navigation", "Read navigation", object{})},
		{"id": "execute_comm", "readOnly": false, "tool": dcsTool("execute_comm", "Send command", object{})},
	}
	turn := &dcsTurn{catalog: &publicationTurn{byName: make(map[string]*publishedTool)}}
	for _, d := range descriptors {
		turn.catalog.byName[d["id"].(string)] = &publishedTool{descriptor: d}
		turn.relayTools = append(turn.relayTools, d["tool"].(object))
	}
	for _, tool := range turn.availableTools(true, true) {
		name, _ := tool["name"].(string)
		call := calls.Call{Name: name}
		if !turn.bindCall(&call) || !turn.readOnly(call.Name) {
			t.Fatalf("continuation offered action %s", name)
		}
	}
	create := realtimeCreate{route: turn, followup: true, readFollowup: true, sequence: 2}
	provider := &realtimeProvider{}
	seen := calls.NewRegistry("op", maxRealtimeResponses)
	settlement := &realtimeDCSSettlement{}
	if provider.acceptDCSTool(create, settlement, seen, &providerFact{tool: &calls.Call{Name: "execute_comm", CallID: "action"}}) {
		t.Fatal("continuation accepted an action")
	}
	if !provider.acceptDCSTool(create, settlement, seen, &providerFact{tool: &calls.Call{Name: "query_navigation", CallID: "read"}}) {
		t.Fatal("continuation dropped a permitted read")
	}
	if provider.acceptDCSTool(create, &realtimeDCSSettlement{}, seen, &providerFact{response: "later", tool: &calls.Call{Name: "query_navigation", CallID: "read"}}) {
		t.Fatal("continuation reused a spent read call ID")
	}
	if create.matchesReadSequence(map[string]string{"dcs_read_sequence": "1"}) {
		t.Fatal("stale provider response matched the current read round")
	}
}

func TestOwnedDCSQueriesKeepExistingCoreShapes(t *testing.T) {
	var snapshot coreContext
	if err := json.Unmarshal([]byte(`{"observation_id":"sample","binding":{"core_instance_id":"fixture","mission_id":"fixture-mission","generation":3,"player_revision":2},"lifecycle":{"status":"active"},"reference_revision":9,"aircraft":{"id":"fixture-aircraft","profile_revision":"revision-1"},"sources":[{"source_id":"vaicom_state","connected":true,"stale":false},{"source_id":"dcs_bios","connected":true,"stale":false}]}`), &snapshot); err != nil {
		t.Fatal(err)
	}
	snapshot.ObservationValidity = map[string]string{"cockpit": "1", "navigation": "1", "radio": "1", "mission": "1"}
	requests := make(chan object, 4)
	var biosWithdrawn atomic.Bool
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer "+fixtureToken {
			http.NotFound(w, r)
			return
		}
		switch r.URL.Path {
		case "/v1/context/snapshot":
			current := snapshot
			if biosWithdrawn.Load() {
				current.ObservationValidity = map[string]string{"cockpit": "2", "navigation": "1", "radio": "1", "mission": "1"}
			}
			_ = json.NewEncoder(w).Encode(current)
			return
		case "/v1/tools/call":
		default:
			http.NotFound(w, r)
			return
		}
		var request object
		if json.NewDecoder(r.Body).Decode(&request) != nil {
			http.Error(w, "invalid fixture request", http.StatusBadRequest)
			return
		}
		args, _ := request["arguments"].(map[string]any)
		if _, invalid := args["binding"]; invalid {
			w.WriteHeader(http.StatusConflict)
			_ = json.NewEncoder(w).Encode(object{"error": object{"code": "TOOL_REJECTED"}})
			return
		}
		requests <- request
		kind := map[string]string{"query_cockpit": "cockpit", "query_navigation": "navigation", "query_radio_history": "radio", "query_mission": "mission"}[request["name"].(string)]
		data := object{"kind": kind}
		if kind == "mission" {
			data["mission_id"] = "fixture-mission"
			data["reference_revision"] = 9
		}
		if kind == "cockpit" {
			data["readings"] = []object{{"id": "fixture"}}
		}
		data["next_cursor"] = "fixture-next"
		_ = json.NewEncoder(w).Encode(object{"data": object{"status": "partial", "data": data}, "observation": object{"binding": snapshot.Binding, "scopes": map[string]string{kind: "1"}}})
	}))
	defer core.Close()
	route, err := newModuleHTTP(core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	ctx, stop := context.WithCancel(context.Background())
	defer stop()
	newTurn := func() *moduleFixture {
		turn := &moduleFixture{route: route, ctx: ctx}
		turn.core.Baseline.Store(&snapshot)
		catalog := &ownedCoreCatalog{Binding: object{"instance": "fixture", "mission": object{"mission": "fixture-mission", "generation": float64(3), "player_revision": float64(2)}}}
		for _, name := range []string{"query_cockpit", "query_navigation", "query_radio_history", "query_mission"} {
			catalog.Tools = append(catalog.Tools, object{"id": name, "readOnly": true, "tool": dcsTool(name, "Read Core data", object{})})
		}
		turn.core.Catalog.Store(catalog)
		return turn
	}
	for _, tt := range []struct{ name, args, kind string }{
		{"query_cockpit", `{"select":{"systems":["fixture"]}}`, "cockpit"},
		{"query_navigation", `{"select":"references","reference_ids":[]}`, "navigation"},
		{"query_radio_history", `{"cursor":"fixture-cursor"}`, "radio"},
		{"query_mission", `{"section":"briefing","cursor":"fixture-cursor"}`, "mission"},
	} {
		result := newTurn().handle(ctx, calls.Call{Name: tt.name, Arguments: tt.args, CallID: tt.kind})
		page, _ := result["data"].(object)
		cursor, _ := page["next_cursor"].(string)
		if result["status"] != "partial" || cursor != "fixture-next" {
			t.Fatalf("query %s lost result or cursor: %v", tt.name, result)
		}
		request := <-requests
		binding := request["binding"].(map[string]any)
		if request["name"] != tt.name || binding["instance"] != "fixture" {
			t.Fatalf("query %s lost captured binding: %v", tt.name, request)
		}
	}
	turn := newTurn()
	first := calls.Call{Name: "query_navigation", Arguments: `{"select":"references","reference_ids":[]}`, CallID: "call-1"}
	if result := turn.handle(ctx, first); result["status"] != "partial" {
		t.Fatalf("first read failed: %v", result)
	}
	<-requests
	duplicate := first
	duplicate.Arguments = `{ "reference_ids": [], "select": "references" }`
	if result := turn.handle(ctx, duplicate); result["status"] != "partial" || len(requests) != 0 {
		t.Fatalf("repeated call triggered a new observation: %v", result)
	}
	duplicate.Arguments = `{"select":"ownship","reference_ids":[]}`
	if result := turn.currentResult(duplicate, turn.handle(ctx, duplicate)); result["reason"] != "invalid_arguments" || len(requests) != 0 {
		t.Fatalf("changed arguments reused an observation: %v", result)
	}
	duplicate = first
	duplicate.Name = "query_cockpit"
	if result := turn.currentResult(duplicate, turn.handle(ctx, duplicate)); result["reason"] != "invalid_arguments" || len(requests) != 0 {
		t.Fatalf("changed tool reused an observation: %v", result)
	}
	detail := calls.Call{Name: "query_navigation", Arguments: `{"select":"relative_geometry","reference_ids":["route:fixture"]}`, CallID: "call-2"}
	if result := turn.handle(ctx, detail); result["status"] != "partial" {
		t.Fatalf("second read failed: %v", result)
	}
	if query := (<-requests)["arguments"].(map[string]any); query["select"] != "relative_geometry" {
		t.Fatalf("second read lost selected reference: %v", query)
	}
	rejected := turn.handle(ctx, calls.Call{Name: "query_radio_history", Arguments: `{"binding":{"core_instance_id":"model-supplied"}}`, CallID: "invalid"})
	if rejected["reason"] != "tool_rejected" || len(requests) != 0 {
		t.Fatalf("Core accepted a model-supplied binding: %v", rejected)
	}
	if result := turn.handle(ctx, calls.Call{Name: "query_radio_history", Arguments: `{"cursor":"fixture-cursor"}`, CallID: "call-4"}); result["reason"] != "read_budget_exceeded" || len(requests) != 0 {
		t.Fatalf("fourth read was not fenced: %v", result)
	}
	turn = newTurn()
	cockpit := calls.Call{Name: "query_cockpit", Arguments: `{"select":{"systems":["fixture"]}}`, CallID: "cockpit"}
	mission := calls.Call{Name: "query_mission", Arguments: `{"section":"briefing","cursor":null}`, CallID: "mission"}
	for _, call := range []calls.Call{cockpit, mission} {
		if result := turn.currentResult(call, turn.handle(ctx, call)); result["status"] != "partial" {
			t.Fatalf("could not qualify %s: %v", call.Name, result)
		}
		<-requests
	}
	if !turn.observationCurrent() {
		t.Fatal("current source dependencies rejected")
	}
	biosWithdrawn.Store(true)
	if turn.observationCurrent() {
		t.Fatal("mission query erased the earlier cockpit source dependency")
	}
}
