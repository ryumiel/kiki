package voice

import (
	"bytes"
	"encoding/json"
	"fmt"
	"sync/atomic"
	"testing"

	"github.com/coder/websocket"
)

func endConversationResponse(id string) object {
	return object{"type": "response.done", "response": object{
		"id": id, "status": "completed", "output": []object{{
			"id": "end-item-" + id, "type": "function_call", "status": "completed",
			"call_id": "end-call-" + id, "name": "end_conversation", "arguments": "{}",
		}},
	}}
}

func endConversationWithAudio(id string) object {
	message := endConversationResponse(id)
	response := message["response"].(object)
	audio := responseTerminal(id)["response"].(object)["output"].([]object)
	response["output"] = append(audio, response["output"].([]object)...)
	return message
}

func TestEndConversationCallRequiresOneCompletedEndCall(t *testing.T) {
	for _, tc := range []struct {
		name, field string
		value       any
		valid       bool
	}{
		{name: "empty object", field: "arguments", value: "{ \n }", valid: true},
		{name: "extra arguments", field: "arguments", value: `{"operation_id":"other"}`},
		{name: "missing arguments", field: "arguments", value: nil},
		{name: "ambiguous null arguments", field: "arguments", value: "null"},
		{name: "array arguments", field: "arguments", value: "[]"},
		{name: "malformed arguments", field: "arguments", value: "{"},
		{name: "wrong tool", field: "name", value: "some_other_tool"},
		{name: "missing call ID", field: "call_id", value: ""},
		{name: "missing item ID", field: "id", value: ""},
		{name: "incomplete item", field: "status", value: "in_progress"},
		{name: "cancelled response"},
		{name: "assistant audio and End", valid: true},
		{name: "unknown mixed output"},
		{name: "two calls"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			message := endConversationResponse("reply")
			response := message["response"].(object)
			switch tc.name {
			case "cancelled response":
				response["status"] = "cancelled"
				response["output"].([]object)[0]["arguments"] = "{"
			case "assistant audio and End":
				message = endConversationWithAudio("reply")
			case "unknown mixed output":
				response["output"] = append(response["output"].([]object), object{"type": "message"})
			case "two calls":
				output := response["output"].([]object)
				response["output"] = append(output, output[0])
			default:
				response["output"].([]object)[0][tc.field] = tc.value
			}
			raw, err := json.Marshal(message)
			if err != nil {
				t.Fatal(err)
			}
			fact := providerFact{response: "reply"}
			decodeEndConversationTerminal(raw, &fact)
			if got := fact.kind == factEndConversation; got != tc.valid {
				t.Fatalf("valid end tool = %t, want %t", got, tc.valid)
			}
			if tc.name == "cancelled response" && (fact.kind != factTerminal || !fact.cancelled) {
				t.Fatal("cancelled call did not settle as a cancelled response")
			}
			if tc.name == "assistant audio and End" && fact.part != (assistantPart{"assistant-reply", 0}) {
				t.Fatalf("mixed terminal lost its audio part: %v", fact.part)
			}
		})
	}
}

type ambiguousEndTerminal struct {
	name string
	raw  []byte
}

func ambiguousEndTerminals(t *testing.T, responseID string) []ambiguousEndTerminal {
	t.Helper()
	end := endConversationResponse(responseID)["response"].(object)
	response, err := json.Marshal(end)
	if err != nil {
		t.Fatal(err)
	}
	sharedItem := endConversationWithAudio(responseID)
	items := sharedItem["response"].(object)["output"].([]object)
	items[1]["id"] = items[0]["id"]
	collision, err := json.Marshal(sharedItem)
	if err != nil {
		t.Fatal(err)
	}
	audio := responseTerminal(responseID)["response"].(object)["output"]
	ordinaryOutput, err := json.Marshal(audio)
	if err != nil {
		t.Fatal(err)
	}
	return []ambiguousEndTerminal{
		{"repeated response member", []byte(fmt.Sprintf(`{"type":"response.done","response":%s,"response":%s}`, response, response))},
		{"repeated response identifier", []byte(fmt.Sprintf(`{"type":"response.done","response":{"ID":%q,%s}`, responseID, response[1:]))},
		{"shared call and audio item identifier", collision},
		{"repeated output before media fallback", []byte(fmt.Sprintf(`{"type":"response.done","response":{"id":%q,"status":"completed","output":%s,"output":%s}}`, responseID, ordinaryOutput, ordinaryOutput))},
	}
}

func TestVoiceEndIgnoresAmbiguousTerminalIdentity(t *testing.T) {
	for _, tc := range ambiguousEndTerminals(t, "reply") {
		t.Run(tc.name, func(t *testing.T) {
			fact := providerFact{response: "reply"}
			if !decodeEndConversationTerminal(tc.raw, &fact) || fact.kind != 0 || fact.part.item != "" {
				t.Fatalf("ambiguous terminal produced an End or history fact: %+v", fact)
			}
		})
	}
}

func TestPersonalSetupVoiceEndRetiresOnlyCurrentConversation(t *testing.T) {
	t.Run("tool only", func(t *testing.T) {
		testPersonalSetupVoiceEnd(t, false, endConversationResponse)
	})
	t.Run("assistant audio and tool", func(t *testing.T) {
		testPersonalSetupVoiceEnd(t, true, endConversationWithAudio)
	})
	t.Run("tool after streamed audio", func(t *testing.T) {
		testPersonalSetupVoiceEnd(t, true, endConversationResponse)
	})
}

func testPersonalSetupVoiceEnd(t *testing.T, streamedAudio bool, terminal func(string) object) {
	t.Helper()
	var completions atomic.Int32
	f := newSetupFixture(t, setupFixtureOptions{configure: func(cfg *serviceConfig) {
		cfg.observeOutputCompletion = func(*deliveryState) { completions.Add(1) }
	}})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	start := func(request int) any {
		p.send(object{"type": "start", "request_id": request})
		f.watch(f.peers)
		f.expectEffectiveUpdate()
		f.confirm()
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
		tools = withoutRealTimerTools(tools)
		if !ok || len(tools) != 1 || tools[0].(object)["name"] != "end_conversation" || response["tool_choice"] != "auto" {
			t.Fatalf("missing tool registration: %v", response)
		}
		return response["metadata"].(object)["turn"].(string)
	}

	first := start(3)
	oldToken := sendTX4(first, 4)
	f.provider(responseCreated("first", oldToken))
	p.reply(5)
	rejectConflictingEnd := func(assistantID string) {
		t.Helper()
		end := endConversationResponse("first")
		end["response"].(object)["output"].([]object)[0]["id"] = assistantID
		f.provider(end)
		f.wsBarrier()
		heartbeat(p)
	}
	if streamedAudio {
		for _, ambiguous := range ambiguousEndTerminals(t, "first") {
			if err := f.wire.Write(f.ctx, websocket.MessageText, ambiguous.raw); err != nil {
				t.Fatalf("%s: %v", ambiguous.name, err)
			}
		}
		f.wsBarrier()
		f.provider(assistantItem("first", "announced-assistant"))
		rejectConflictingEnd("announced-assistant")
	}
	heartbeat(p)
	readStreamedAudio := func(op any, response string) any {
		t.Helper()
		pcm := testPCM(10, 14)
		f.provider(responsePCM(response, pcm))
		p.status(op, false, true)
		output := p.read("output_audio")
		if !bytes.Equal(outputBytes(t, output), pcm) {
			t.Fatalf("unexpected streamed audio: %v", output)
		}
		return output["output_id"]
	}
	var firstOutput any
	if streamedAudio {
		firstOutput = readStreamedAudio(first, "first")
		rejectConflictingEnd("assistant-first")
	}
	end := terminal("first")
	f.provider(end)
	idle := p.read("status")
	if idle["operation_id"] != nil || idle["input_active"] != false || idle["output_active"] != false ||
		idle["reason"] != "operation_ended" {
		t.Fatalf("expected an idle conversation after the tool call: %v", idle)
	}
	f.expectClosed()
	if streamedAudio {
		p.send(object{"type": "playback", "operation_id": first, "state": "playing", "output_id": firstOutput, "played_samples": 1})
		stopPlayback(p, first, estimatedStop(firstOutput, 1))
	}
	heartbeat(p)
	if completions.Load() != 0 {
		t.Fatal("voice End queued an output completion for the retired response")
	}
	f.expectCounts(1, 1, 1)

	f.commands = make(chan object, cap(f.commands))
	second := start(6)
	if second == first {
		t.Fatal("second conversation reused the ended operation")
	}
	if streamedAudio {
		p.send(object{"type": "playback", "operation_id": first, "state": "complete", "output_id": firstOutput, "played_samples": 10})
		stopPlayback(p, first, estimatedStop(firstOutput, 10))
		heartbeat(p)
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
	if streamedAudio {
		readStreamedAudio(second, "detached")
	}
	p.c.Close()
	if cancel := f.wsCommand("response.cancel"); cancel["response_id"] != "detached" {
		t.Fatalf("unexpected cancellation: %v", cancel)
	}
	p = f.replacementPeer()
	readyPeer(p, second)
	f.provider(terminal("detached"))
	f.wsBarrier()
	heartbeat(p)
	p.send(object{"type": "end", "request_id": 3, "operation_id": second})
	p.reply(3)
	p.status(nil, false, false)
	f.expectClosed()
	heartbeat(p)
	f.expectCounts(2, 2, 2)
}

func TestVoiceEndRouteKeepsUnambiguousMediaFailure(t *testing.T) {
	f := newSetupFixture(t, setupFixtureOptions{})
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	f.watch(f.peers)
	f.expectEffectiveUpdate()
	f.confirm()
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	pcm := testPCM(12, 7)
	sendTurn(p, op, 4, 1, pcm)
	f.provider(responseCreated("reply", f.create(pcm)))
	p.reply(5)
	f.provider(object{"type": "response.done", "response": object{"id": "reply", "status": "completed"}})
	status := p.read("status")
	if status["operation_id"] != nil || status["reason"] != "provider_lost" {
		t.Fatalf("expected the ordinary media failure transition: %v", status)
	}
	heartbeat(p)
}

func TestRetiredVoiceEndUsesConfirmedHistoryItem(t *testing.T) {
	streamed := assistantPart{"pcm-address", 0}
	for _, tc := range []struct {
		name                     string
		verified, terminal, want assistantPart
	}{
		{name: "no audio item"},
		{name: "different audio item", terminal: assistantPart{"other-item", 0}},
		{name: "exact terminal item", terminal: streamed, want: streamed},
		{name: "previously confirmed item", verified: streamed, want: streamed},
	} {
		t.Run(tc.name, func(t *testing.T) {
			g := &generation{token: 1, response: "reply", progress: responseProgress{part: streamed}, retired: true, stop: func() {}}
			correction := &outputCorrection{
				delivery: &deliveryState{token: g.token, part: streamed},
				part:     tc.verified,
			}
			op := &voiceOperation{}
			op.interrupt.current = correction
			s := voiceService{generation: g, operation: op}
			s.onProvider(providerFact{kind: factEndConversation, token: g.token, response: g.response, part: tc.terminal})
			if s.generation != nil || s.operation != op || correction.part != tc.want {
				t.Fatalf("retired End left generation %p, operation %p, history item %v", s.generation, s.operation, correction.part)
			}
		})
	}
}
