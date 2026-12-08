package voice

import (
	"context"
	"encoding/json"
	"net"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
)

func TestDCSGrokToolContinuation(t *testing.T) {
	var requests atomic.Int32
	core := newLifecycleFixture(t, &requests)
	instructions := generalInstructions + "\n\nUser profile:\nSynthetic cockpit profile" +
		"\n\nAI persona:\nSynthetic cockpit persona"
	var wantTools, wantReads []string
	var catalog ownedCoreCatalog
	if err := core.route.readJSON(context.Background(), "/v1/tools", nil, 128<<10, &catalog); err != nil {
		t.Fatal(err)
	}
	for _, entry := range catalog.Tools {
		name := entry["id"].(string)
		wantTools = append(wantTools, name)
		if entry["readOnly"] == true {
			wantReads = append(wantReads, name)
		}
	}
	for _, tool := range slices.Concat(realTimerTools, conditionalAlertTools, flightNoteTools, deferredSettingTools, checklistNarrationTools) {
		wantTools = append(wantTools, tool["name"].(string))
	}
	core.route.supervised = true
	f := newGrokFixtureWithListener(t, instructions, func(cfg *serviceConfig) {
		cfg.mode, cfg.dcs = "dcs", core.route
	}, nil, func(ln net.Listener) net.Listener {
		return pilotOwnedListener{Listener: ln, ctx: t.Context(), client: core.route.client}
	}, nil)
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3, "prompts": object{
		"user_profile": "Synthetic cockpit profile", "ai_persona": "Synthetic cockpit persona",
	}})
	op := p.reply(3)["operation_id"]
	p.read("status")
	f.watch(f.peers)

	input := testPCM(8, 13)
	var previousArguments object
	for index, turn := range []string{"first", "second"} {
		request := 4 + 2*index
		sendTurn(p, op, request, index+1, input)
		f.wsCommand("input_audio_buffer.append")
		update := f.wsCommand("session.update")["session"].(object)
		instructions, _ := update["instructions"].(string)
		if !strings.Contains(instructions, "Synthetic cockpit profile") ||
			!strings.Contains(instructions, "Synthetic cockpit persona") {
			t.Fatal("cockpit preferences missing from Grok instructions")
		}
		var names []string
		for _, tool := range update["tools"].([]any) {
			names = append(names, tool.(object)["name"].(string))
		}
		if !slices.Equal(names, wantTools) {
			t.Fatalf("Grok advertised %v, want shared DCS tools %v", names, wantTools)
		}
		f.wsCommand("input_audio_buffer.commit")
		f.provider(f.committed("grok-pilot-" + turn))
		p.reply(request + 1)

		primary, callID := "grok-primary-"+turn, "grok-call-"+turn
		f.provider(object{"type": "response.created", "response": object{"id": primary}})
		if previousArguments != nil {
			// The new response is open when the old unscoped packet arrives.
			f.provider(previousArguments)
		}
		arguments := object{"type": "response.function_call_arguments.done", "call_id": callID, "name": "execute_comm",
			"arguments": `{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}`}
		terminal := object{"type": "response.done", "response_id": primary, "response": object{
			"status": "completed", "output": []object{{"type": "function_call", "id": "grok-tool-" + turn, "call_id": callID}},
		}}
		f.provider(arguments)
		f.provider(terminal)
		if previousArguments == nil {
			f.provider(arguments)
			f.provider(terminal)
		}
		f.provider(pilotFinal("grok-pilot-"+turn, "Request fuel from Texaco."))
		p.read("transcript")
		previousArguments = arguments

		assertGrokDCSContinuation(f, p, op, callID, "grok-continuation-"+turn, wantReads)
		if count := requests.Load(); count != int32(index+1) {
			t.Fatalf("Core received %d action requests after the %s turn, want %d", count, turn, index+1)
		}
	}
}

func assertGrokDCSContinuation(f *realtimeFixture, p peer, op any, callID, response string, wantReads []string) {
	f.t.Helper()
	outcome := p.read("outcome")["record"].(object)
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
		result["outcome"] != "executed" || result["trace_id"] != outcome["trace_id"] || outcome["operation_id"] != op {
		f.t.Fatalf("Grok result did not match the Core outcome: %v / %v", item, outcome)
	}
	f.wsCommand("response.create")
	f.provider(object{"type": "response.created", "response": object{"id": response}})
	pcm := grokAudio(f, response, 0)
	output := grokPlayback(p, op, pcm)
	f.provider(object{"type": "response.audio.done", "response_id": response})
	grokTerminal(f, response, "completed")
	if finished := p.read("output_done"); finished["output_id"] != output {
		f.t.Fatalf("Grok continuation completed a different output: %v", finished)
	}
	p.send(object{"type": "playback", "state": "complete", "operation_id": op, "output_id": output, "played_samples": len(pcm) / 2})
	p.status(op, false, false)
}
