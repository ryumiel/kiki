package voice

import (
	"bufio"
	"context"
	"encoding/json"
	"net"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
)

func TestClientActivityRealtimeAdapters(t *testing.T) {
	for _, grok := range []bool{false, true} {
		provider := "OpenAI"
		if grok {
			provider = "Grok"
		}
		for _, name := range []string{"workspace_status", "unoffered_tool"} {
			t.Run(provider+"/"+name, func(t *testing.T) {
				testClientActivityAdapter(t, grok, name)
			})
		}
	}
}

func testClientActivityAdapter(t *testing.T, grok bool, proposal string) {
	wrap := func(ln net.Listener) net.Listener { return &capabilityFixtureListener{Listener: ln} }
	var f *realtimeFixture
	if grok {
		f = newGrokFixtureWithListener(t, kikiapp.GeneralInstructions, nil, nil, wrap, nil)
	} else {
		f = newRealtimeFixture(t, wrap)
	}
	conn, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if err := conn.SetDeadline(time.Now().Add(4 * time.Second)); err != nil {
		t.Fatal(err)
	}
	p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	read := func(kind string, request int) object {
		t.Helper()
		for {
			b, err := readLine(p.r)
			if err != nil {
				t.Fatalf("waiting for %s: %v", kind, err)
			}
			var m object
			if err := json.Unmarshal(b, &m); err != nil {
				t.Fatal(err)
			}
			if m["type"] == kind && (request == 0 || m["request_id"] == float64(request)) {
				return m
			}
			if m["type"] == "capability_invoke" || m["type"] == "output_audio" {
				t.Fatalf("unexpected frame while waiting for %s: %v", kind, m)
			}
		}
	}
	p.send(object{"type": "hello", "request_id": 1, "version": 3,
		"optional_features": []string{capabilityFeature, clientActivityFeature}})
	hello := p.read("hello_reply")
	features, _ := hello["optional_features"].([]any)
	if len(features) != 2 {
		t.Fatalf("activity negotiation failed: %v", hello)
	}
	conversation := read("conversation_ready", 0)["conversation_id"]
	tool := dcsTool("workspace_status", "Read the workspace status.", object{})
	p.send(object{"type": capabilityPublish, "context": object{}, "request_id": 2,
		"capabilities": []object{{"id": "workspace-status", "readOnly": true, "activity_scoped": true, "tool": tool}}})
	publication := read("capability_publish_reply", 2)
	request := func(id int, op string, extra object) object {
		t.Helper()
		m := object{"type": clientActivityRequest, "request_id": id, "op": op,
			"conversation_id": conversation, "activity_id": "workspace-external",
			"definition_revision": "1234567890abcdef1234567890abcdef"}
		for k, v := range extra {
			m[k] = v
		}
		p.send(m)
		reply := read("client_activity_reply", id)
		if reply["result"] != "ok" {
			t.Fatal(reply)
		}
		return reply
	}
	register := request(3, "register", object{"publication_id": publication["publication_id"],
		"instructions": "Use the published workspace status.", "capability_ids": []string{"workspace-status"}})
	selected := request(4, "select", object{"activity_revision": register["activity_revision"]})
	started := request(5, "start", object{"activity_revision": selected["activity_revision"]})
	p.send(object{"type": "media_ready", "request_id": 6, "ready": true})
	read("reply", 6)
	p.send(object{"type": "start", "request_id": 7})
	operation := read("reply", 7)["operation_id"]
	if operation == nil {
		t.Fatal("no voice operation")
	}
	f.watch(f.peers)
	request(8, "context", object{"incarnation": started["incarnation"], "scope_revision": "1", "detail": "clean fixture"})
	select {
	case m := <-f.commands:
		t.Fatalf("context update generated a provider request: %v", m)
	default:
	}
	p.send(object{"type": "utterance_start", "request_id": 9, "operation_id": operation, "utterance_id": 1,
		"interruption": object{"kind": "none"}})
	read("reply", 9)
	pcm := testPCM(12, 9)
	sendInputFrame(p, operation, 1, 0, pcm)
	endInput(p, operation, 10, 1, len(pcm)/2)
	var definition object
	if grok {
		f.wsCommand("input_audio_buffer.append")
		definition = f.wsCommand("session.update")["session"].(object)
		f.wsCommand("input_audio_buffer.commit")
		f.provider(object{"type": "input_audio_buffer.committed", "item_id": "workspace-pilot"})
		f.provider(object{"type": "response.created", "response": object{"id": "workspace-reply"}})
	} else {
		f.commit(pcm)
		f.provider(f.committed("workspace-pilot"))
		definition = f.wsCommand("response.create")["response"].(object)
		f.provider(responseCreated("workspace-reply", definition["metadata"].(object)["turn"].(string)))
	}
	tools := definition["tools"].([]any)
	if len(tools) != 1 || tools[0].(object)["name"] != "workspace_status" ||
		!strings.Contains(definition["instructions"].(string), "clean fixture") {
		t.Fatal(definition)
	}
	if grok {
		f.provider(object{"type": "response.function_call_arguments.done", "response_id": "workspace-reply",
			"item_id": "workspace-item", "call_id": "workspace-call", "name": proposal, "arguments": "{}"})
	}
	f.provider(object{"type": "response.done", "response_id": "workspace-reply", "response": object{
		"id": "workspace-reply", "status": "completed", "output": []object{{"type": "function_call",
			"id": "workspace-item", "call_id": "workspace-call", "name": proposal, "arguments": "{}", "status": "completed"}},
	}})
	if proposal != "workspace_status" {
		for {
			status := read("status", 0)
			if status["reason"] == "provider_lost" {
				return
			}
		}
	}
	call := read("capability_invoke", 0)
	if call["publication_id"] != publication["publication_id"] || call["capability_id"] != "workspace-status" {
		t.Fatal(call)
	}
	p.send(object{"type": capabilityResult, "conversation_id": conversation, "provider_id": call["provider_id"],
		"publication_id": call["publication_id"], "call_id": call["call_id"], "result": "executed", "output": object{"clean": true}})
	if grok {
		update := f.wsCommand("session.update")["session"].(object)
		if len(update["tools"].([]any)) != 0 {
			t.Fatal("continuation granted another tool call", update)
		}
	}
	item := f.wsCommand("conversation.item.create")["item"].(object)
	var result object
	if item["call_id"] != "workspace-call" || json.Unmarshal([]byte(item["output"].(string)), &result) != nil ||
		result["result"] != "executed" || result["data"].(object)["clean"] != true {
		t.Fatal(item)
	}
	f.wsCommand("response.create")
}

func TestClientActivityRevocationFencesQueuedCapabilityAtWriter(t *testing.T) {
	for _, revoke := range []string{"scope", "end", "media", "replacement"} {
		t.Run(revoke, func(t *testing.T) {
			ctx, cancel := context.WithCancel(t.Context())
			defer cancel()
			a := &clientActivity{ctx: ctx, cancel: cancel, scopeRevision: 1}
			turn := &clientActivityTurn{activity: a, ctx: ctx, serial: 1}
			origin := &deliveryEpoch{}
			p := &voiceAttachment{capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})}}
			call := &capabilityCall{activity: &clientActivityCall{turn: turn, origin: p, epoch: origin}}
			writing := &capabilityCall{activity: &clientActivityCall{turn: turn, origin: p, epoch: origin}}
			if !writing.claimWriting(p) {
				t.Fatal("live call was not dispatched")
			}
			switch revoke {
			case "scope":
				a.scopeRevision++
			case "end":
				cancel()
			case "media":
				origin.revoked.Store(true)
			case "replacement":
				a.definition = &clientActivityDefinition{publication: &capabilityPublication{peer: p}}
				s := &voiceService{activities: sharedActivities{client: a, selection: activitySelection{kind: activityClient}}}
				s.retireClientActivityOwner(p)
				if s.activities.selection.kind != activityNone {
					t.Fatal("replacement retained the original selection")
				}
			}
			if call.claimWriting(p) || call.state.Load() != capabilityQueued || writing.state.Load() != capabilityWriting {
				t.Fatal("revocation lost the ordering between queued and dispatched calls")
			}
		})
	}
}
