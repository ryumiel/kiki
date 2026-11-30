package voice

import (
	"encoding/json"
	"slices"
	"sync/atomic"
	"testing"
)

func TestDCSGrokToolContinuation(t *testing.T) {
	var requests atomic.Int32
	core := newLifecycleFixture(t, &requests)
	f := newGrokFixture(t, func(cfg *serviceConfig) {
		cfg.mode, cfg.dcs = "dcs", core.route
		permitFixtureDCSActions(cfg)
	}, nil)
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	op := p.reply(3)["operation_id"]
	p.read("status")
	f.watch(f.peers)

	input := testPCM(8, 13)
	sendTurn(p, op, 4, 1, input)
	f.wsCommand("input_audio_buffer.append")
	update := f.wsCommand("session.update")["session"].(object)
	var names []string
	for _, tool := range update["tools"].([]any) {
		names = append(names, tool.(object)["name"].(string))
	}
	var want []string
	for _, tool := range slices.Concat(dcsReadTools, dcsActions) {
		want = append(want, tool["name"].(string))
	}
	if !slices.Equal(names, want) {
		t.Fatalf("Grok advertised %v, want shared DCS tools %v", names, want)
	}
	f.wsCommand("input_audio_buffer.commit")
	f.provider(f.committed("grok-pilot"))
	p.reply(5)

	f.provider(object{"type": "response.created", "response": object{"id": "grok-primary"}})
	arguments := object{"type": "response.function_call_arguments.done", "call_id": "grok-call", "name": "execute_comm",
		"arguments": `{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}`}
	terminal := object{"type": "response.done", "response_id": "grok-primary", "response": object{
		"status": "completed", "output": []object{{"type": "function_call", "id": "grok-tool", "call_id": "grok-call"}},
	}}
	f.provider(arguments)
	f.provider(terminal)
	f.provider(arguments)
	f.provider(terminal)

	outcome := p.read("outcome")["record"].(object)
	if tools := f.wsCommand("session.update")["session"].(object)["tools"].([]any); len(tools) != 0 {
		t.Fatalf("Grok continuation advertised tools: %v", tools)
	}
	item := f.wsCommand("conversation.item.create")["item"].(object)
	var result object
	if err := json.Unmarshal([]byte(item["output"].(string)), &result); err != nil {
		t.Fatal(err)
	}
	if item["type"] != "function_call_output" || item["call_id"] != "grok-call" ||
		result["outcome"] != "executed" || result["trace_id"] != outcome["trace_id"] || outcome["operation_id"] != op {
		t.Fatalf("Grok result did not match the Core outcome: %v / %v", item, outcome)
	}
	f.wsCommand("response.create")
	f.provider(object{"type": "response.created", "response": object{"id": "grok-continuation"}})
	pcm := grokAudio(f, "grok-continuation", 0)
	output := grokPlayback(p, op, pcm)
	f.provider(object{"type": "response.audio.done", "response_id": "grok-continuation"})
	grokTerminal(f, "grok-continuation", "completed")
	if finished := p.read("output_done"); finished["output_id"] != output {
		t.Fatalf("Grok continuation completed a different output: %v", finished)
	}
	p.send(object{"type": "playback", "state": "complete", "operation_id": op, "output_id": output, "played_samples": len(pcm) / 2})
	p.status(op, false, false)
	if count := requests.Load(); count != 1 {
		t.Fatalf("Core received %d action requests, want 1", count)
	}
}
