package voice

import (
	"encoding/json"
	"net"
	"reflect"
	"testing"
)

func TestSpatialCaptureOwner(t *testing.T) {
	origin := new(voiceAttachment)
	g := &generation{origin: origin, spatialOperation: "op", spatialUtterance: 1}
	if g.spatialArgs(new(voiceAttachment), "op") != nil || g.spatialArgs(origin, "old") != nil {
		t.Fatal("accepted another device or operation")
	}
	g.spatialUtterance = 0
	if g.spatialArgs(origin, "op") != nil {
		t.Fatal("accepted nonvoice generation")
	}
}

// The voice provider and microphone are fixtures, the Rio attachment is real.
func TestSpatialObservationRoundTrip(t *testing.T) {
	for _, native := range []bool{true, false} {
		route := "compatibility"
		if native {
			route = "general"
		}
		t.Run(route, func(t *testing.T) { testSpatialRoute(t, native) })
	}
}

func testSpatialRoute(t *testing.T, native bool) {
	for _, state := range []string{"current", "last_seen", "unavailable"} {
		t.Run(state, func(t *testing.T) {
			answer := object{"state": state}
			if state != "unavailable" {
				answer["object_id"] = float64(2)
				answer["coco_index"] = float64(41)
				answer["position_m"] = []any{0., 0., -1.}
				answer["age_ms"] = float64(120)
			}
			f := newRealtimeFixture(t, func(l net.Listener) net.Listener { return &capabilityFixtureListener{Listener: l} })
			p, initial := capabilityPeer(t, f.ln)
			expectSharedFrame(p, "conversation_ready", initial, "0")
			p.read("capability_availability")
			def := object{"id": "spatial-observation", "readOnly": true, "tool": dcsTool("read_selected_object", "Read the selected object's current or last observed location.", object{})}
			p.send(object{"type": capabilityPublish, "request_id": 2, "context": object{"device": "Lab"}, "capabilities": []object{def}})
			pub := p.read("capability_publish_reply")
			if pub["result"] != "ok" {
				t.Fatal(pub)
			}
			p.read("capability_availability")
			p.send(object{"type": "media_ready", "request_id": 4, "ready": true})
			p.reply(4)
			p.status(nil, false, false)
			p.send(object{"type": "start", "request_id": 5})
			op := p.reply(5)["operation_id"]
			p.status(op, false, false)
			expectSharedEvent(p, "conversation_event", initial, "1", "state")
			f.watch(f.peers)
			var author peer
			if native {
				var conversation any
				author, conversation = basePeer(t, f.ln, baseGeneralFeature)
				baseRequest(author, conversation, 2, "register", "ok", object{"definition": baseDefinitionFixture("", "")})
			}
			pcm := testPCM(12, 9)
			sendTurn(p, op, 6, 1, pcm)
			if native {
				readBaseFixture(author, "base_definition_admission")
				f.wsCommand("input_audio_buffer.append")
				f.wsCommand("session.update")
				f.wsCommand("input_audio_buffer.commit")
			} else {
				f.commit(pcm)
			}
			f.provider(f.committed("spatial-input"))
			offered := f.wsCommand("response.create")["response"].(object)
			list := withoutRealTimerTools(offered["tools"].([]any))
			if len(list) != 1 || list[0].(object)["name"] != "read_selected_object" {
				t.Fatal(list)
			}
			f.provider(responseCreated("spatial-response", offered["metadata"].(object)["turn"].(string)))
			p.reply(7)
			f.provider(object{"type": "response.done", "response": object{"id": "spatial-response", "status": "completed", "output": []object{{"id": "selection", "type": "function_call", "status": "completed", "call_id": "spatial-call", "name": "read_selected_object", "arguments": "{}"}}}})
			f.provider(savedProgramFinal("spatial-input", "Where is my laptop?", -.1))
			call := fixtureReadUntil(p, "capability_invoke", nil)
			if !reflect.DeepEqual(call["arguments"], object{"operation_id": op, "utterance_id": float64(1)}) {
				t.Fatal(call)
			}
			if call["conversation_id"] != initial["conversation_id"] || call["provider_id"] != pub["provider_id"] || call["publication_id"] != pub["publication_id"] || call["capability_id"] != "spatial-observation" || call["read_only"] != true {
				t.Fatal(call)
			}
			p.send(object{"type": capabilityResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"], "conversation_id": call["conversation_id"], "call_id": call["call_id"], "result": "executed", "output": answer})
			item := f.wsCommand("conversation.item.create")["item"].(object)
			var result object
			if json.Unmarshal([]byte(item["output"].(string)), &result) != nil || item["call_id"] != "spatial-call" || !reflect.DeepEqual(result["data"], answer) {
				t.Fatal(item)
			}
			t.Logf("Rio forwarded %s", item["output"])
			next := f.wsCommand("response.create")["response"].(object)
			if native {
				for _, tool := range next["tools"].([]any) {
					if tool.(object)["name"] == "read_selected_object" {
						t.Fatal("reoffered spatial read on follow-up")
					}
				}
			}
			meta := next["metadata"].(object)
			f.provider(object{"type": "response.created", "response": object{"id": "spoken", "metadata": meta}})
			f.provider(responsePCM("spoken", pcm))
			audio := fixtureReadUntil(p, "output_audio", nil)
			end := responseTerminal("spoken")
			line := "The object is no longer in view."
			if state == "current" {
				line = "The cup is visible."
			}
			if state == "unavailable" {
				line = "No reliable selection."
			}
			end["response"].(object)["output"].([]object)[0]["content"].([]object)[0]["transcript"] = line
			f.provider(responsePartDone("spoken"))
			f.provider(end)
			done := fixtureReadUntil(p, "output_done", nil)
			if done["output_id"] != audio["output_id"] || done["final_samples"] != float64(len(pcm)/2) {
				t.Fatal(done)
			}
			fixtureReadUntil(p, "conversation_event", func(e object) bool {
				ev, _ := e["event"].(object)
				return ev["text"] == line
			})
			p.send(object{"type": "playback", "operation_id": op, "output_id": audio["output_id"], "played_samples": len(pcm) / 2, "state": "complete"})
			p.status(op, false, false)
			t.Logf("Simulated voice received transcript: %s", line)
		})
	}
}
