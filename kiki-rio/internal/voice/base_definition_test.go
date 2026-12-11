package voice

import (
	"bufio"
	"context"
	"encoding/json"
	"io"
	"maps"
	"net"
	"slices"
	"testing"
	"time"
)

func TestBaseDefinitionRejectsUnenrolledVoiceOwner(t *testing.T) {
	for _, name := range []string{"loopback", "shared_without_enrollment"} {
		t.Run(name, func(t *testing.T) {
			var wrap func(net.Listener) net.Listener
			if name == "shared_without_enrollment" {
				wrap = func(ln net.Listener) net.Listener { return &sharedFixtureListener{Listener: ln} }
			}
			f := newRealtimeFixture(t, wrap)
			p := realPeer(t, f.ln)
			p.send(object{"type": baseDefinitionRequest, "request_id": 2, "conversation_id": newConversationID(), "op": "register", "definition": baseDefinitionFixture("", "")})
			for {
				line, err := readLine(p.r)
				if err == io.EOF {
					return
				}
				if err != nil {
					t.Fatal(err)
				}
				var frame object
				if json.Unmarshal(line, &frame) != nil || frame["type"] == "base_definition_reply" {
					t.Fatalf("unenrolled attachment reached authoring: %s", line)
				}
			}
		})
	}
}

func TestBaseDefinitionRevocationFencesUnsentCreate(t *testing.T) {
	revoked, queued, release := make(chan struct{}), make(chan struct{}), make(chan struct{})
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln, enrollment: &capabilityEnrollment{device: [16]byte{1}, revoked: revoked}}
	}, nil, func(cfg *serviceConfig) {
		cfg.beforeProviderWrite = func(ctx context.Context, id providerActionID) bool {
			if id.kind != providerCreate {
				return true
			}
			close(queued)
			select {
			case <-release:
				return true
			case <-ctx.Done():
				return false
			}
		}
	})
	p, conversation := basePeer(t, f.ln)
	baseRequest(p, conversation, 2, "register", "ok", object{"definition": baseDefinitionFixture("", "")})
	p.send(object{"type": "media_ready", "request_id": 3, "ready": true})
	readBaseFixture(p, "reply")
	p.send(object{"type": "start", "request_id": 4})
	op := readBaseFixture(p, "reply")["operation_id"]
	f.watch(f.peers)
	p.send(object{"type": "utterance_start", "request_id": 5, "operation_id": op, "utterance_id": 1, "interruption": object{"kind": "none"}})
	readBaseFixture(p, "reply")
	sendInputFrame(p, op, 1, 0, testPCM(4, 1))
	endInput(p, op, 6, 1, 4)
	if fact := readBaseFixture(p, "base_definition_admission"); fact["source_token"] != nil {
		t.Fatal("the neutral definition acquired an unsolicited source token")
	}
	f.wsCommand("input_audio_buffer.append")
	session := f.wsCommand("session.update")["session"].(object)
	if session["instructions"] != "" {
		t.Fatalf("the neutral definition inherited instructions: %v", session)
	}
	f.wsCommand("input_audio_buffer.commit")
	f.provider(f.committed("neutral-input"))
	select {
	case <-queued:
	case <-f.ctx.Done():
		t.Fatal("response creation was never prepared")
	}
	close(revoked)
	close(release)
	select {
	case frame, ok := <-f.commands:
		if ok {
			t.Fatalf("revoked author reached provider after the claim fence: %v", frame)
		}
	case <-time.After(80 * time.Millisecond):
	}
}

func basePeer(t *testing.T, listener net.Listener) (peer, any) {
	t.Helper()
	conn, err := net.DialTimeout("tcp", listener.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	conn.SetDeadline(time.Now().Add(5 * time.Second))
	p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	p.send(object{"type": "hello", "version": 3, "request_id": 1, "optional_features": []string{baseDefinitionFeature, voiceHandoffFeature}})
	features := p.read("hello_reply")["optional_features"].([]any)
	if !slices.Contains(features, any(baseDefinitionFeature)) {
		t.Fatal("base definition feature unavailable")
	}
	return p, readBaseFixture(p, "conversation_ready")["conversation_id"]
}

func readBaseFixture(p peer, kind string) object {
	p.t.Helper()
	for {
		raw, err := readLine(p.r)
		var frame object
		if err != nil || json.Unmarshal(raw, &frame) != nil {
			p.t.Fatalf("waiting for %s: %v", kind, err)
		}
		if frame["type"] == kind {
			return frame
		}
		if frame["type"] == "base_definition_admission" || frame["type"] == "base_definition_reply" {
			p.t.Fatalf("unexpected private frame while waiting for %s: %v", kind, frame)
		}
	}
}

func baseRequest(p peer, conversation any, id int, op, want string, fields object) object {
	p.t.Helper()
	frame := object{"type": baseDefinitionRequest, "conversation_id": conversation, "request_id": id, "op": op}
	maps.Copy(frame, fields)
	p.send(frame)
	reply := readBaseFixture(p, "base_definition_reply")
	if reply["request_id"] != float64(id) || reply["result"] != want {
		p.t.Fatalf("%s response = %v, want %s", op, reply, want)
	}
	return reply
}

func baseDefinitionFixture(instructions, token string, tools ...object) object {
	if tools == nil {
		tools = []object{}
	}
	definition := object{"instructions": instructions, "tools": tools, "output_profile": "provider_audio"}
	if token != "" {
		definition["source_token"] = token
	}
	return definition
}

func TestBaseDefinitionCapturesRevisionAcrossRealtimeAdapters(t *testing.T) {
	for _, name := range []string{"OpenAI", "Grok"} {
		t.Run(name, func(t *testing.T) {
			grok := name == "Grok"
			wrap := func(ln net.Listener) net.Listener { return &capabilityFixtureListener{Listener: ln} }
			var f *realtimeFixture
			if grok {
				f = newGrokFixtureWithListener(t, nil, nil, wrap, nil)
			} else {
				f = newRealtimeFixture(t, wrap)
			}
			p, conversation := basePeer(t, f.ln)
			observer, observerConversation := basePeer(t, f.ln)
			if observerConversation != conversation {
				t.Fatal("fixture peers do not share a conversation")
			}
			baseRequest(p, conversation, 2, "status", "definition_required", nil)
			p.send(object{"type": "media_ready", "request_id": 3, "ready": true})
			readBaseFixture(p, "reply")
			p.send(object{"type": "start", "request_id": 4})
			if reply := readBaseFixture(p, "reply"); reply["reason"] != "definition_required" {
				t.Fatalf("voice started without a definition: %v", reply)
			}
			definition := baseDefinitionFixture("Read status for the workspace fixture.", "snapshot-A", object{
				"name": "workspace_status", "description": "Read the current conversation status", "primitive": baseStatusPrimitive,
			})
			a := baseRequest(p, conversation, 5, "register", "ok", object{"definition": definition})
			baseRequest(observer, conversation, 2, "register", "conflict", object{"definition": definition})
			p.send(object{"type": "start", "request_id": 6})
			started := readBaseFixture(p, "reply")
			if started["result"] != "ok" {
				t.Fatalf("base definition did not admit Start: %v", started)
			}
			f.watch(f.peers)
			operationID := started["operation_id"]
			p.send(object{"type": "utterance_start", "request_id": 7, "operation_id": operationID, "utterance_id": 1, "interruption": object{"kind": "none"}})
			if reply := readBaseFixture(p, "reply"); reply["result"] != "ok" {
				t.Fatal(reply)
			}
			replace := object{"expected_incarnation": a["incarnation"], "expected_revision": a["revision"], "definition": baseDefinitionFixture("New instructions.", "snapshot-B")}
			baseRequest(observer, conversation, 3, "replace", "conflict", replace)
			b := baseRequest(p, conversation, 8, "replace", "ok", replace)
			if b["incarnation"] != a["incarnation"] || b["revision"] == a["revision"] {
				t.Fatalf("revision replacement changed the wrong identity: %v -> %v", a, b)
			}
			baseRequest(p, conversation, 9, "replace", "conflict", replace)
			sendInputFrame(p, operationID, 1, 0, testPCM(4, 1))
			endInput(p, operationID, 10, 1, 4)
			fact := readBaseFixture(p, "base_definition_admission")
			if fact["source_token"] != "snapshot-A" || fact["revision"] != a["revision"] || fact["incarnation"] != a["incarnation"] || fact["conversation_id"] != conversation || fact["input_id"] != float64(1) {
				t.Fatalf("input used the wrong provenance: %v", fact)
			}
			f.wsCommand("input_audio_buffer.append")
			session := f.wsCommand("session.update")["session"].(object)
			f.wsCommand("input_audio_buffer.commit")
			if !grok {
				f.provider(f.committed("base-pilot"))
				session = f.wsCommand("response.create")["response"].(object)
				f.provider(responseCreated("base-response", fact["turn"].(string)))
			} else {
				f.provider(object{"type": "input_audio_buffer.committed", "item_id": "base-pilot"})
				f.provider(object{"type": "response.created", "response": object{"id": "base-response"}})
				f.provider(object{"type": "response.function_call_arguments.done", "response_id": "base-response", "name": "workspace_status", "call_id": "base-call", "arguments": "{}"})
			}
			tools, _ := session["tools"].([]any)
			if session["instructions"] != definition["instructions"] || len(tools) != 1 || tools[0].(object)["name"] != "workspace_status" {
				t.Fatalf("provider received unexpected definition: %v", session)
			}
			f.provider(object{"type": "response.done", "response_id": "base-response", "response": object{
				"id": "base-response", "status": "completed", "output": []object{{"id": "base-item", "type": "function_call", "status": "completed", "call_id": "base-call", "name": "workspace_status", "arguments": "{}"}},
			}})
			if grok {
				continuation := f.wsCommand("session.update")["session"].(object)
				if continuation["instructions"] != definition["instructions"] || len(continuation["tools"].([]any)) != 0 {
					t.Fatalf("wrong bounded continuation: %v", continuation)
				}
			}
			item := f.wsCommand("conversation.item.create")["item"].(object)
			var result object
			if item["call_id"] != "base-call" || json.Unmarshal([]byte(item["output"].(string)), &result) != nil || result["result"] != "ok" || result["voice_ready"] != true {
				t.Fatalf("registered tool did not settle: %v", item)
			}
			f.wsCommand("response.create")
			p.c.Close()
			for i := 0; i < 20; i++ {
				observer.send(object{"type": baseDefinitionRequest, "conversation_id": conversation, "request_id": 4 + i, "op": "status"})
				if reply := readBaseFixture(observer, "base_definition_reply"); reply["result"] == "definition_required" {
					c := baseRequest(observer, conversation, 30, "register", "ok", object{"definition": baseDefinitionFixture("", "")})
					if c["incarnation"] == a["incarnation"] {
						t.Fatal("new author reused a retired incarnation")
					}
					return
				}
				time.Sleep(10 * time.Millisecond)
			}
			t.Fatal("owner disconnect did not retire the definition")
		})
	}
}
