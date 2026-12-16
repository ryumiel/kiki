package voice

import (
	"encoding/json"
	"reflect"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
)

func TestRealtimeDefinitionMessages(t *testing.T) {
	turn := &dcsTurn{guidance: &instructionSet{text: map[string]string{"assistant": "\nshared", "evaluator": "\nprivate"}},
		catalog: &publicationTurn{registered: true, definitionRevision: "v1", instructions: "base", tools: []object{{"name": "status"}}}}
	turn.relayTools = turn.catalog.tools
	for _, follow := range []bool{false, true} {
		create := realtimeCreate{route: turn, dcsFirst: !follow, followup: follow}
		d := create.definition(providerAction{route: turn})
		open := (openAIRequest{eventID: "create", registeredRoute: true, definition: d, toolResult: follow}).message()
		grok := grokConfiguration("setup", d)
		for _, body := range []object{open["response"].(object), grok["session"].(object)} {
			if body["instructions"] != "base\nshared" || !reflect.DeepEqual(body["tools"], d.Tools) {
				t.Fatalf("followup=%v: %v", follow, body)
			}
		}
		if _, repeat := grokCreate("continue", false, d.Instructions)["response"]; repeat {
			t.Fatal("repeated Grok configuration")
		}
	}
}

func TestRealtimeNativeCalls(t *testing.T) {
	for _, model := range []string{"openai", "grok"} {
		t.Run(model, func(t *testing.T) {
			native := calls.Native{Response: model + "-response", Item: model + "-item", Call: model + "-call"}
			registry := calls.NewRegistry("original", 4)
			decode := func(args any) (providerFact, error) {
				item := object{"type": "function_call", "id": native.Item, "call_id": native.Call, "status": "completed"}
				var reply grokResponse
				if model == "grok" {
					packet, _ := json.Marshal(object{"item_id": native.Item, "call_id": native.Call, "name": "status", "arguments": args})
					if err := reply.tools.observeArguments(packet, true, registry, nil, native.Response); err != nil {
						return providerFact{}, err
					}
				} else {
					item["name"] = "status"
					item["arguments"] = args
				}
				raw, _ := json.Marshal(object{"type": "response.done", "response": object{"id": native.Response, "status": "completed", "output": []object{item}}})
				h, _, err := decodeRealtimeHeader(raw, model == "grok", native.Response)
				if err != nil {
					return providerFact{}, err
				}
				f := providerFact{token: 1, response: h.Response.ID}
				if model == "grok" {
					err = reply.finishDCS(raw, nil, nil, &f)
				} else {
					f.tool, err = decodeRealtimeCall(raw, &f)
				}
				return f, err
			}
			for _, bad := range []any{object{"invalid": "wire type"}, strings.Repeat("x", 2049)} {
				if _, err := decode(bad); err == nil {
					t.Fatal("accepted invalid arguments")
				}
			}
			create := realtimeCreate{}
			first, err := decode("{}")
			if err != nil || first.tool == nil || !create.registerCall(registry, &first) || first.tool.Native() != native || first.tool.Arguments != "{}" {
				t.Fatalf("original call: %+v %v", first, err)
			}
			// A late completion must retain its original token even after a new request.
			for _, generation := range []uint64{1, 2} {
				replay, err := decode("{}")
				if err != nil || replay.tool == nil || create.registerCall(registry, &replay) {
					t.Fatalf("replayed call at %d: %v", generation, err)
				}
				if generation == 1 && !registry.Register(2, "next", &calls.Call{CallID: "other"}, false) {
					t.Fatal("next generation")
				}
			}
			if id, ok := registry.Lookup(1, native); !ok || id != first.tool.ID() || id.Operation != "original" {
				t.Fatal("lost original request")
			}
			output := realtimeToolOutput("result", first.tool.Native().Call, "{}")["item"].(object)
			if output["call_id"] != native.Call || output["id"] != "result" {
				t.Fatal(output)
			}
			cancelled := []byte(`{"type":"response.done","response":{"status":"cancelled","output":[]}}`)
			var f providerFact
			if model == "grok" {
				err = (&grokResponse{}).finishDCS(cancelled, nil, nil, &f)
			} else {
				err = decodeRealtimeMedia(cancelled, &f)
			}
			if err != nil || !f.cancelled || f.tool != nil || f.kind != factTerminal {
				t.Fatalf("cancel: %+v %v", f, err)
			}
		})
	}
}
