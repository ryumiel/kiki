package voice

import (
	"encoding/json"
	"testing"
)

func endConversationResponse(id string) object {
	return object{"type": "response.done", "response": object{
		"id": id, "status": "completed", "output": []object{{
			"id": "end-item-" + id, "type": "function_call", "status": "completed",
			"call_id": "end-call-" + id, "name": "end_conversation", "arguments": "{}",
		}},
	}}
}

func TestEndConversationCallRequiresCompletedToolOnlyResponse(t *testing.T) {
	for _, tc := range []struct {
		name, field string
		value       any
		valid       bool
	}{
		{name: "empty object", field: "arguments", value: "{ \n }", valid: true},
		{name: "extra arguments", field: "arguments", value: `{"operation_id":"other"}`},
		{name: "missing arguments", field: "arguments", value: nil},
		{name: "ambiguous null arguments", field: "arguments", value: "null"},
		{name: "wrong tool", field: "name", value: "some_other_tool"},
		{name: "missing call ID", field: "call_id", value: ""},
		{name: "missing item ID", field: "id", value: ""},
		{name: "incomplete item", field: "status", value: "in_progress"},
		{name: "cancelled response"},
		{name: "mixed output"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			message := endConversationResponse("reply")
			response := message["response"].(object)
			switch tc.name {
			case "cancelled response":
				response["status"] = "cancelled"
			case "mixed output":
				response["output"] = append(response["output"].([]object), object{"type": "message"})
			default:
				response["output"].([]object)[0][tc.field] = tc.value
			}
			raw, err := json.Marshal(message)
			if err != nil {
				t.Fatal(err)
			}
			var fact providerFact
			decodeEndConversationTerminal(raw, &fact)
			if got := fact.kind == factEndConversation; got != tc.valid {
				t.Fatalf("valid end tool = %t, want %t", got, tc.valid)
			}
			if tc.name == "cancelled response" && (fact.kind != factTerminal || !fact.cancelled) {
				t.Fatal("cancelled call did not settle as a cancelled response")
			}
		})
	}
}

func TestPersonalSetupVoiceEndRetiresOnlyCurrentConversation(t *testing.T) {
	f := newSetupFixture(t, setupFixtureOptions{})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	start := func(request int) any {
		p.send(object{"type": "start", "request_id": request})
		f.watch(f.peers)
		f.expectEffectiveUpdate(nil)
		f.confirm(nil)
		op := p.reply(request)["operation_id"]
		if op == nil {
			t.Fatal("missing operation")
		}
		p.status(op, false, false)
		return op
	}
	sendTX4 := func(op any, request int) string {
		p.send(object{"type": "utterance_start", "request_id": request, "operation_id": op,
			"utterance_id": 1, "interruption": object{"kind": "none"}, "context": turnPTTContext("TX4", "SystemAgent")})
		p.reply(request)
		p.status(op, true, false)
		pcm := testPCM(12, 9)
		sendInputFrame(p, op, 1, 0, pcm)
		endInput(p, op, request+1, 1, len(pcm)/2)
		f.commit(pcm)
		f.provider(f.committed("pilot-tx4"))
		response := f.wsCommand("response.create")["response"].(object)
		tools, ok := response["tools"].([]any)
		if !ok || len(tools) != 1 || tools[0].(object)["name"] != "end_conversation" || response["tool_choice"] != "auto" {
			t.Fatalf("missing tool registration: %v", response)
		}
		return response["metadata"].(object)["turn"].(string)
	}

	first := start(3)
	oldToken := sendTX4(first, 4)
	f.provider(responseCreated("first", oldToken))
	p.reply(5)
	heartbeat(p)
	end := endConversationResponse("first")
	f.provider(end)
	idle := p.read("status")
	if idle["operation_id"] != nil || idle["input_active"] != false || idle["output_active"] != false ||
		idle["reason"] != "operation_ended" {
		t.Fatalf("expected an idle conversation after the tool call: %v", idle)
	}
	f.expectClosed()
	heartbeat(p)
	f.expectCounts(1, 1, 1)

	f.commands = make(chan object, cap(f.commands))
	second := start(6)
	if second == first {
		t.Fatal("second conversation reused the ended operation")
	}
	token := sendTX4(second, 7)
	f.provider(responseCreated("first", oldToken))
	f.provider(end)
	f.provider(responseCreated("second", token))
	p.reply(8)
	f.provider(end)
	f.provider(object{"type": "response.done", "response": object{"id": "second", "status": "completed", "output": []object{}}})
	p.status(second, false, false)

	pcm := testPCM(12, 17)
	sendTurn(p, second, 9, 2, pcm)
	f.provider(responseCreated("detached", f.create(pcm)))
	p.reply(10)
	p.c.Close()
	if cancel := f.wsCommand("response.cancel"); cancel["response_id"] != "detached" {
		t.Fatalf("unexpected cancellation: %v", cancel)
	}
	p = replacementPeer(t, f.ln, f.ctx)
	readyPeer(p, second)
	f.provider(endConversationResponse("detached"))
	f.wsBarrier()
	heartbeat(p)
	p.send(object{"type": "end", "request_id": 3, "operation_id": second})
	p.reply(3)
	p.status(nil, false, false)
	f.expectClosed()
	heartbeat(p)
	f.expectCounts(2, 2, 2)
}
