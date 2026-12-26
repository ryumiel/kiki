package voice

import (
	"encoding/json"
	"slices"
	"testing"
)

func TestDCSGrokToolContinuation(t *testing.T) {
	binding := fixtureProjectionBinding()
	capabilities := []object{
		{"id": "execute_comm", "readOnly": false, "tool": dcsTool("execute_comm", "Call tanker", object{"intent": object{"type": "string"}, "recipient": object{"type": "string"}}, "intent", "recipient")},
		{"id": "query_flight_state", "readOnly": true, "tool": dcsTool("query_flight_state", "Read flight state", object{})},
	}
	f, p, _, _, session, _ := startRelayTurn(t, object{"type": coreRelayPublish, "request_id": 2, "context": object{}, "core_instance_id": binding["core_instance_id"], "capabilities": capabilities, "mission_state": object{"status": "current", "binding": binding}}, true)
	var names []string
	for _, tool := range session["tools"].([]any) {
		names = append(names, tool.(object)["name"].(string))
	}
	if !slices.Contains(names, "execute_comm") || !slices.Contains(names, "query_flight_state") {
		t.Fatal(names)
	}
	primary, callID := "grok-primary", "grok-call"
	f.provider(object{"type": "response.created", "response": object{"id": primary}})
	arguments := object{"type": "response.function_call_arguments.done", "call_id": callID, "name": "execute_comm",
		"arguments": `{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}`}
	terminal := object{"type": "response.done", "response_id": primary, "response": object{
		"status": "completed", "output": []object{{"type": "function_call", "id": "grok-tool", "call_id": callID}},
	}}
	f.provider(arguments)
	f.provider(terminal)

	f.provider(arguments)
	f.provider(terminal)
	call := p.read("core_relay_invoke")
	if call["capability_id"] != "execute_comm" || call["read_only"] != false {
		t.Fatal(call)
	}
	p.send(object{"type": coreRelayResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"], "conversation_id": call["conversation_id"], "call_id": call["call_id"], "result": "executed", "output": object{"outcome": "executed", "trace_id": "grok-trace"}})
	wantReads := []string{"query_flight_state"}
	var got []string
	for _, tool := range f.wsCommand("session.update")["session"].(object)["tools"].([]any) {
		got = append(got, tool.(object)["name"].(string))
	}
	if !slices.Equal(got, wantReads) {
		f.t.Fatalf("Grok continuation tools = %v, want Core reads %v", got, wantReads)
	}
	item := f.wsCommand("conversation.item.create")["item"].(object)
	var result object
	if err := json.Unmarshal([]byte(item["output"].(string)), &result); err != nil {
		f.t.Fatal(err)
	}
	if item["type"] != "function_call_output" || item["call_id"] != callID ||
		result["outcome"] != "executed" || result["trace_id"] != "grok-trace" {
		f.t.Fatalf("Grok result did not match the Core outcome: %v", item)
	}
	f.wsCommand("response.create")
}
