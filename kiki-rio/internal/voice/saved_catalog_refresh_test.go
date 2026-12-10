package voice

import (
	"encoding/json"
	"net"
	"os"
	"strings"
	"testing"
)

// The executor's ordered stream proves the number of refreshes and invokes.
// Heartbeat is a barrier after the voice owner has settled the request.
func TestSavedRefreshUsesOneExplicitRequest(t *testing.T) {
	trials := []string{"ordinary", "miss", "repeated_miss", "stale", "unknown"}
	binary := os.Getenv("KIKI_TEST_DESKTOP_REPLAY_BINARY")
	if binary != "" {
		trials = append(trials, "desktop_local", "desktop_remote")
	}
	for _, trial := range trials {
		t.Run(trial, func(t *testing.T) {
			f := newRealtimeFixture(t, func(ln net.Listener) net.Listener {
				return savedProgramSettingsListener{&capabilityFixtureListener{Listener: ln}, false}
			})
			var originFeatures []string
			if trial == "desktop_local" {
				originFeatures = []string{savedCatalogRefreshFeature}
			}
			origin, initial := savedProgramPeer(t, f.ln, true, originFeatures...)
			executor := origin
			if trial != "desktop_local" {
				executor, _ = savedProgramPeer(t, f.ln, true, savedCatalogRefreshFeature)
			}
			joined := strings.HasPrefix(trial, "desktop_")
			var desktop peer
			def := object{"id": "flight_log", "readOnly": false, "tool": dcsTool("flight_log", "Log a fixture.", object{}), "saved_program": object{"device": "Desk", "confirmation": "never", "success": "completed", "feedback": "quiet"}}
			publish := func(items []object) object {
				executor.send(object{"type": capabilityPublish, "context": object{"device": "Desk"}, "request_id": 2, "capabilities": items})
				ack := expectSavedProgramFrame(t, executor, "capability_publish_reply", "")
				if ack["result"] != "ok" {
					t.Fatal(ack)
				}
				expectSavedProgramFrame(t, origin, "capability_availability", "")
				expectSavedProgramFrame(t, executor, "capability_availability", "")
				return ack
			}
			items := []object{def}
			if trial == "miss" || trial == "repeated_miss" {
				items = []object{}
			}
			var pub object
			if joined {
				desktop = openRustReplay(t, binary, "client_transport::managed_windows_tests::replay_saved_file_on_live_rio")
				desktop.send(initial)
				for i := 0; i < 2; i++ {
					packet := desktop.read(capabilityPublish)
					executor.send(packet)
					pub = executor.read("capability_publish_reply")
					if pub["result"] != "ok" {
						t.Fatal(pub)
					}
					desktop.send(pub)
					desktop.send(executor.read("capability_availability"))
					if trial != "desktop_local" {
						origin.read("capability_availability")
					}
				}
			} else {
				pub = publish(items)
			}
			origin.send(object{"type": "media_ready", "request_id": 2, "ready": true})
			origin.reply(2)
			origin.status(nil, false, false)
			origin.send(object{"type": "start", "request_id": 3})
			op := origin.reply(3)["operation_id"]
			origin.status(op, false, false)
			expectSharedEvent(origin, "conversation_event", initial, "1", "state")
			f.watch(f.peers)
			pcm := testPCM(12, 9)
			sendTurn(origin, op, 4, 1, pcm)
			f.commit(pcm)
			f.provider(f.committed("pilot"))
			offered := f.wsCommand("response.create")["response"].(object)
			origin.reply(5)
			phrase := "Run flight log."
			args, _ := json.Marshal(object{"command": "flight_log", "inputs": object{}, "request": phrase})
			f.provider(responseCreated("primary", offered["metadata"].(object)["turn"].(string)))
			f.provider(object{"type": "response.done", "response": object{"id": "primary", "status": "completed", "output": []object{{"type": "function_call", "status": "completed", "id": "tool", "call_id": "call", "name": savedProgramToolName, "arguments": string(args)}}}})
			f.provider(savedProgramFinal("pilot", phrase, -0.1))
			f.wsCommand("conversation.item.create")
			next := func() object {
				t.Helper()
				for {
					line, err := readLine(executor.r)
					if err != nil {
						t.Fatal(err)
					}
					var m object
					if json.Unmarshal(line, &m) != nil {
						t.Fatal(string(line))
					}
					switch m["type"] {
					case "capability_invoke", "saved_catalog_refresh", "heartbeat":
						return m
					}
				}
			}
			var invoked object
			if joined || trial == "ordinary" || trial == "stale" || trial == "unknown" {
				invoked = next()
				if invoked["type"] != "capability_invoke" {
					t.Fatal(invoked)
				}
				reason := "definition_changed_before_execution"
				result := "rejected"
				if trial == "unknown" {
					reason = "completion_unconfirmed"
					result = "unknown"
				}
				settlement := object{"type": capabilityResult, "call_id": invoked["call_id"], "publication_id": invoked["publication_id"], "provider_id": invoked["provider_id"], "conversation_id": invoked["conversation_id"], "result": result, "reason": reason}
				if trial == "ordinary" {
					delete(settlement, "reason")
					settlement["result"] = "executed"
					settlement["output"] = object{"status": "completed"}
				}
				if joined {
					if invoked["publication_id"] != pub["publication_id"] {
						t.Fatal(invoked)
					}
					desktop.send(invoked)
					settlement = desktop.read(capabilityResult)
					if settlement["result"] != "executed" || settlement["call_id"] != invoked["call_id"] {
						t.Fatal(settlement)
					}
				}
				executor.send(settlement)
			}
			if trial == "stale" || trial == "miss" || trial == "repeated_miss" {
				refresh := next()
				if refresh["type"] != "saved_catalog_refresh" || refresh["conversation_id"] != initial["conversation_id"] {
					t.Fatal(refresh)
				}
				if trial != "repeated_miss" {
					pub = publish([]object{def})
				}
				reply := object{"type": "saved_catalog_refresh_reply", "request_id": refresh["request_id"], "result": "current", "publication_id": pub["publication_id"]}
				origin.send(reply)
				executor.send(reply)
				executor.send(reply)
				if trial == "miss" {
					m := next()
					if m["type"] != "capability_invoke" || m["publication_id"] != pub["publication_id"] {
						t.Fatal(m)
					}
				}
				if trial == "stale" {
					r := f.wsCommand("response.create")["response"].(object)
					phrase := "Command: flight log. Device: Desk. No inputs. Should I run it? Say confirm command or cancel command."
					if r["tool_choice"] != "none" || !strings.Contains(r["instructions"].(string), phrase) {
						t.Fatal(r)
					}
					executor.send(object{"type": "heartbeat"})
					if next()["type"] != "heartbeat" {
						t.Fatal("executed before approval")
					}
					f.provider(responseCreated("fresh-readback", r["metadata"].(object)["turn"].(string)))
					f.provider(responsePCM("fresh-readback", pcm))
					audio := fixtureReadUntil(origin, "output_audio", nil)
					f.provider(responsePartDone("fresh-readback"))
					f.provider(assistantTerminalText("fresh-readback", phrase))
					fixtureReadUntil(origin, "output_done", nil)
					origin.send(object{"type": "playback", "operation_id": op, "output_id": audio["output_id"], "played_samples": len(pcm) / 2, "state": "complete"})
					fixtureReadUntil(origin, "status", func(m object) bool { return m["output_active"] == false })
					sendTurn(origin, op, 20, 2, pcm)
					f.commit(pcm)
					f.provider(f.committed("approval"))
					origin.reply(21)
					f.provider(savedProgramFinal("approval", "Confirm command.", -0.1))
					retry := next()
					if retry["type"] != "capability_invoke" || retry["publication_id"] != pub["publication_id"] || retry["call_id"] == invoked["call_id"] {
						t.Fatal(retry)
					}
					executor.send(object{"type": capabilityResult, "provider_id": retry["provider_id"], "publication_id": retry["publication_id"], "conversation_id": retry["conversation_id"], "call_id": retry["call_id"], "result": "rejected", "reason": "definition_changed_before_execution"})

				}
			}
			executor.send(object{"type": "heartbeat"})
			if got := next(); got["type"] != "heartbeat" {
				t.Fatalf("unexpected additional refresh or execution: %v", got)
			}
		})
	}
}
