package voice

import (
	"bufio"
	"encoding/json"
	"io"
	"net"
	"testing"
	"time"
)

type capabilityFixtureListener struct {
	net.Listener
	next       byte
	enrollment *capabilityEnrollment
}

type capabilityFixtureConn struct {
	sharedFixtureConn
	device  [16]byte
	revoked <-chan struct{}
}

func (p capabilityFixtureConn) PairingCapabilityEnrollment() ([16]byte, <-chan struct{}) {
	return p.device, p.revoked
}

func (l *capabilityFixtureListener) Accept() (net.Conn, error) {
	conn, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	if l.enrollment != nil {
		return capabilityFixtureConn{sharedFixtureConn{Conn: conn}, l.enrollment.device, l.enrollment.revoked}, nil
	}
	l.next++
	return capabilityFixtureConn{sharedFixtureConn{Conn: conn}, [16]byte{l.next}, make(chan struct{})}, nil
}

func capabilityPeer(t *testing.T, ln net.Listener) (peer, object) {
	t.Helper()
	conn, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	if err := conn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	p.send(object{"type": "hello", "request_id": 1, "version": 3, "optional_features": []string{capabilityFeature}})
	if features, ok := p.read("hello_reply")["optional_features"].([]any); !ok || len(features) != 1 || features[0] != capabilityFeature {
		t.Fatalf("missing device capability negotiation: %v", features)
	}
	p.read("status")
	snapshot := p.read("conversation_snapshot")
	return p, snapshot
}

func clockTerminal(responseID string) object {
	return object{"type": "response.done", "response": object{
		"id": responseID, "status": "completed", "output": []object{
			{"type": "function_call", "status": "completed", "id": "clock-item", "call_id": "clock-call",
				"name": deviceClockCapability, "arguments": "{}"},
		},
	}}
}

func TestDeviceClockCancelledTerminalDoesNotYieldInvocation(t *testing.T) {
	terminal := clockTerminal("cancelled")
	response := terminal["response"].(object)
	response["status"] = "cancelled"
	call := response["output"].([]object)[0]
	call["status"] = "in_progress"
	call["arguments"] = "{"
	raw, err := json.Marshal(terminal)
	if err != nil {
		t.Fatal(err)
	}
	fact := providerFact{response: "cancelled"}
	if !decodeDeviceClockTerminal(raw, &fact) || fact.kind != factTerminal || !fact.cancelled || fact.tool != nil {
		t.Fatalf("cancelled clock call must not execute: %+v", fact)
	}
}

func publishClock(p peer, request int, readOnly any) object {
	p.send(object{"type": capabilityPublish, "context": map[string]any{}, "request_id": request, "capabilities": []object{
		{"id": deviceClockCapability, "readOnly": readOnly, "tool": deviceClockTool},
	}})
	return p.read("capability_publish_reply")
}

func TestCapabilityPublicationCorrelatesOnlyExactRequestIDs(t *testing.T) {
	test := func(id, body string, want uint64) {
		t.Helper()
		line := []byte(`{"type":"capability_publish_v2","context":{},"request_id":` + id + `,"capabilities":` + body + `}`)
		command, err := decodeShared(line, true)
		if want == 0 {
			if err == nil {
				t.Fatalf("accepted ambiguous request ID %s", id)
			}
			return
		}
		if err != nil || command.data["request_id"] != want || command.invalidCapabilityBody != (body != "[]") {
			t.Fatalf("decode %s with body %s: %#v (%v)", id, body, command, err)
		}
	}
	for _, body := range []string{"[]", "[1e999]"} {
		test("22", body, 22)
		test("0.22e2", body, 22)
		test("2200e-2", body, 22)
		test("2147483647.000000e0", body, maxID)
		test("22.0000000000000001", body, 0)
		test("2147483647.0000000000000001", body, 0)
		test("2147483648", body, 0)
		test("0", body, 0)
	}
}

func TestDeviceCapabilityRoutingUsesPairedDevicesAndReadOnlyDefinitions(t *testing.T) {
	state := voiceService{peers: make(map[*voiceAttachment]struct{})}
	provider := func(device byte, readOnly bool) (*voiceAttachment, chan struct{}) {
		ended := make(chan struct{})
		p := &voiceAttachment{
			attachment: &attachment{hello: true}, capabilityNegotiated: true,
			capabilityEnrollment: capabilityEnrollment{[16]byte{device}, ended},
		}
		p.publication = &capabilityPublication{peer: p, descriptors: []object{
			{"id": "device_command", "readOnly": readOnly},
		}}
		state.peers[p] = struct{}{}
		return p, ended
	}
	local, localRevoked := provider(1, true)
	remote, _ := provider(2, true)
	provider(1, false)
	device := [16]byte{1}
	unavailable := [16]byte{3}
	check := func(target *[16]byte, localOnly bool, want *voiceAttachment, reason string) {
		t.Helper()
		got, why := state.selectCapability("device_command", &device, target, localOnly)
		if why != reason || (got.publication != nil) != (want != nil) || want != nil && got.publication.peer != want {
			t.Fatalf("selection %v, %q; want peer %p, %q", got, why, want, reason)
		}
	}
	check(nil, false, local, "")
	check(&remote.capabilityEnrollment.device, false, remote, "")
	check(&unavailable, false, nil, "capability_unavailable")
	close(localRevoked)
	check(nil, true, nil, "capability_unavailable")
	check(nil, false, remote, "")
	provider(4, true)
	check(nil, false, nil, "capability_ambiguous")
}

func TestDeviceClockUsesOnlyOriginalAttachmentAndRetainsOneOutcome(t *testing.T) {
	for _, trial := range []struct {
		name          string
		lost          bool
		preamble      bool
		terminalFirst bool
	}{
		{name: "confirmed"},
		{name: "lost_after_write", lost: true},
		{name: "confirmed_after_audio_preamble", preamble: true},
		{name: "confirmed_after_audio_preamble_terminal_first", preamble: true, terminalFirst: true},
	} {
		t.Run(trial.name, func(t *testing.T) {
			f := newRealtimeFixture(t, func(ln net.Listener) net.Listener {
				return &capabilityFixtureListener{Listener: ln}
			})
			capture, initial := capabilityPeer(t, f.ln)
			expectSharedFrame(capture, "conversation_ready", initial, "0")
			capture.read("capability_availability")
			registration := publishClock(capture, 2, true)
			if registration["result"] != "ok" {
				t.Fatal(registration)
			}
			capture.read("capability_availability")
			if got := publishClock(capture, 3, "true"); got["result"] != "invalid" {
				t.Fatal(got)
			}
			capture.send(object{"type": capabilityPublish, "context": map[string]any{}, "request_id": 20, "capabilities": object{}})
			if got := capture.read("capability_publish_reply"); got["result"] != "invalid" || got["request_id"] != float64(20) {
				t.Fatal(got)
			}
			if _, err := io.WriteString(capture.c, "{\"type\":\"capability_publish_v2\",\"request_id\":21,\"capabilities\":[],\"capabilities\":[]}\n"); err != nil {
				t.Fatal(err)
			}
			if got := capture.read("capability_publish_reply"); got["result"] != "invalid" || got["request_id"] != float64(21) {
				t.Fatal(got)
			}
			if _, err := io.WriteString(capture.c, "{\"type\":\"capability_publish_v2\",\"request_id\":22,\"capabilities\":[1e999]}\n"); err != nil {
				t.Fatal(err)
			}
			if got := capture.read("capability_publish_reply"); got["result"] != "invalid" || got["request_id"] != float64(22) {
				t.Fatal(got)
			}

			observer, view := joinShared(t, f.ln, object{"type": "hello", "request_id": 1, "version": 3})
			expectSharedFrame(observer, "conversation_ready", view, "0")
			other, otherView := capabilityPeer(t, f.ln)
			expectSharedFrame(other, "conversation_ready", otherView, "0")
			other.read("capability_availability")
			capture.send(object{"type": "media_ready", "request_id": 4, "ready": true})
			capture.reply(4)
			capture.status(nil, false, false)
			capture.send(object{"type": "start", "request_id": 5})
			op := capture.reply(5)["operation_id"]
			capture.status(op, false, false)
			expectSharedEvent(capture, "conversation_event", initial, "1", "state")
			expectSharedEvent(observer, "conversation_event", initial, "1", "state")
			expectSharedEvent(other, "conversation_event", initial, "1", "state")
			f.watch(f.peers)

			pcm := testPCM(12, 9)
			sendTurn(capture, op, 6, 1, pcm)
			f.commit(pcm)
			f.provider(f.committed("clock-pilot"))
			response := f.wsCommand("response.create")["response"].(object)
			tools, ok := response["tools"].([]any)
			tools = withoutRealTimerTools(tools)
			if !ok || len(tools) != 1 || tools[0].(object)["name"] != deviceClockCapability {
				t.Fatalf("missing capture clock function: %v", response)
			}
			f.provider(responseCreated("clock-first", response["metadata"].(object)["turn"].(string)))
			capture.reply(7)
			terminal := clockTerminal("clock-first")
			outcomeSeq := "2"
			if trial.preamble {
				f.provider(responsePCM("clock-first", pcm))
				capture.status(op, false, true)
				audio := capture.read("output_audio")
				parts := terminal["response"].(object)
				preamble := responseTerminal("clock-first")["response"].(object)["output"].([]object)
				preamble[0]["content"].([]object)[0]["transcript"] = "Checking the local time."
				parts["output"] = append(preamble, parts["output"].([]object)...)
				if !trial.terminalFirst {
					f.provider(responsePartDone("clock-first"))
				}
				f.provider(terminal)
				if trial.terminalFirst {
					f.provider(responsePartDone("clock-first"))
				}
				capture.read("output_done")
				for _, p := range []peer{capture, observer, other} {
					if event := expectSharedEvent(p, "conversation_event", initial, "2", "transcript"); event["text"] != "Checking the local time." {
						t.Fatal(event)
					}
				}
				outcomeSeq = "3"
				f.provider(responsePartDone("clock-first"))
				duplicate := clockTerminal("clock-first")
				duplicateResponse := duplicate["response"].(object)
				duplicateCall := duplicateResponse["output"].([]object)[0]
				duplicateCall["id"], duplicateCall["call_id"] = "replacement-item", "replacement-call"
				duplicateResponse["output"] = append(preamble, duplicateCall)
				f.provider(duplicate)
				f.provider(object{"type": "response.done", "response": object{
					"id": "clock-first", "status": "completed", "output": "malformed duplicate",
				}})
				f.wsBarrier()
				capture.send(object{"type": "playback", "operation_id": op, "output_id": audio["output_id"],
					"played_samples": len(pcm) / 2, "state": "complete"})
			} else {
				f.provider(terminal)
			}
			invoke := capture.read("capability_invoke")
			if trial.preamble {
				capture.status(op, false, false)
			}
			if invoke["provider_id"] != registration["provider_id"] || invoke["publication_id"] != registration["publication_id"] ||
				invoke["conversation_id"] != initial["conversation_id"] || invoke["capability_id"] != deviceClockCapability ||
				invoke["read_only"] != true {
				t.Fatal(invoke)
			}
			if trial.lost {
				if err := capture.c.Close(); err != nil {
					t.Fatal(err)
				}
				record := expectSharedEvent(observer, "conversation_event", initial, "2", "outcome")["record"].(object)
				if record["result"] != "unknown" {
					t.Fatal(record)
				}
				rejoined, snapshot := capabilityPeer(t, f.ln)
				expectSharedEvent(rejoined, "conversation_history", snapshot, "1", "state")
				expectSharedEvent(rejoined, "conversation_history", snapshot, "2", "outcome")
				expectSharedFrame(rejoined, "conversation_ready", snapshot, "2")
				if providers := rejoined.read("capability_availability")["providers"].([]any); len(providers) != 0 {
					t.Fatal(providers)
				}
				rejoined.send(object{"type": "media_ready", "request_id": 2, "ready": true})
				rejoined.reply(2)
				rejoined.status(op, false, false)
				sendTurn(rejoined, op, 3, 2, pcm)
				f.commit(pcm)
				f.provider(f.committed("new-pilot"))
				response := f.wsCommand("response.create")["response"].(object)
				tools, _ := response["tools"].([]any)
				if len(withoutRealTimerTools(tools)) != 0 || response["instructions"] != memoryUnavailable {
					t.Fatalf("unpublished clock changed tools or session instructions: %v", response)
				}
				token := response["metadata"].(object)["turn"].(string)
				rejoined.reply(4)
				finishEmptyResponse(f, rejoined, op, "new-response", token)
				return
			}

			localTime := time.Now().In(time.FixedZone("capture", 9*60*60)).Format(time.RFC3339)
			result := object{
				"type": capabilityResult, "conversation_id": invoke["conversation_id"], "call_id": invoke["call_id"],
				"provider_id": invoke["provider_id"], "publication_id": invoke["publication_id"],
				"result": "executed", "output": object{"local_time": localTime},
			}
			other.send(result)
			heartbeat(other)
			capture.send(result)
			capture.send(result)
			outcome := expectSharedEvent(observer, "conversation_event", initial, outcomeSeq, "outcome")["record"].(object)
			if outcome["result"] != "executed" {
				t.Fatal(outcome)
			}
			expectSharedEvent(capture, "conversation_event", initial, outcomeSeq, "outcome")
			item := f.wsCommand("conversation.item.create")["item"].(object)
			var value object
			if err := json.Unmarshal([]byte(item["output"].(string)), &value); err != nil ||
				item["call_id"] != "clock-call" || value["local_time"] != localTime {
				t.Fatal(item)
			}
			followup := f.wsCommand("response.create")["response"].(object)
			meta := followup["metadata"].(object)
			if followup["tool_choice"] != "none" || meta["device_clock_result"] != "true" || followup["instructions"] != nil {
				t.Fatal(followup)
			}
			f.provider(object{"type": "response.created", "response": object{"id": "clock-second", "metadata": meta}})
			if trial.preamble {
				f.provider(responsePCM("clock-second", pcm))
				capture.status(op, false, true)
				audio := capture.read("output_audio")
				final := responseTerminal("clock-second")
				content := final["response"].(object)["output"].([]object)[0]["content"].([]object)
				content[0]["transcript"] = "The local time is " + localTime + "."
				f.provider(responsePartDone("clock-second"))
				f.provider(final)
				completion := capture.read("output_done")
				if completion["output_id"] != audio["output_id"] || completion["final_samples"] != float64(len(pcm)/2) {
					t.Fatal(completion)
				}
				for _, p := range []peer{capture, observer} {
					if event := expectSharedEvent(p, "conversation_event", initial, "4", "transcript"); event["text"] != content[0]["transcript"] {
						t.Fatal(event)
					}
				}
				capture.send(object{"type": "playback", "operation_id": op, "output_id": audio["output_id"],
					"played_samples": len(pcm) / 2, "state": "complete"})
				capture.status(op, false, false)
				heartbeat(observer)
				return
			}
			f.provider(object{"type": "response.done", "response": object{
				"id": "clock-second", "status": "completed", "output": []object{},
			}})
			capture.status(op, false, false)
			heartbeat(observer)
		})
	}
}

// Retirement is scoped to a protocol family. A well-addressed old frame
// cannot tear down a different family on the same established connection.
func TestRetiredPublicationPreservesLiveDeviceRegistration(t *testing.T) {
	f := newRealtimeFixture(t, func(l net.Listener) net.Listener { return &capabilityFixtureListener{Listener: l} })
	p, initial := capabilityPeer(t, f.ln)
	expectSharedFrame(p, "conversation_ready", initial, "0")
	p.read("capability_availability")
	registered := publishClock(p, 2, true)
	if registered["result"] != "ok" {
		t.Fatal(registered)
	}
	p.read("capability_availability")
	for i, kind := range []string{"capability_publish", "core_relay_publish"} {
		p.send(object{"type": kind, "request_id": 3 + i, "capabilities": []any{}})
		reply := p.read(kind + "_reply")
		if reply["result"] != "invalid" || reply["request_id"] != float64(3+i) {
			t.Fatal(reply)
		}
	}
	p.send(object{"type": "heartbeat"})
	p.read("heartbeat")
}

func TestPublicationFamiliesRequireUniqueNamesAndPurposes(t *testing.T) {
	definition := func(id, name, purpose string) object {
		d := object{"id": id, "readOnly": true, "tool": dcsTool(name, "Fixture query", object{})}
		if purpose != "" {
			d["purpose"] = purpose
		}
		return d
	}
	for _, defs := range [][]any{
		{definition("one", "repeated", ""), definition("two", "repeated", "")},
		{definition("one", "first", "mission_time"), definition("two", "second", "mission_time")},
	} {
		if _, ok := publicationDescriptors(defs, true); ok {
			t.Fatal("accepted ambiguous definitions", defs)
		}
	}
}
