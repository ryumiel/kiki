package voice

import (
	"bufio"
	"context"
	"encoding/json"
	"net"
	"strings"
	"testing"
	"time"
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

func TestClientActivityPrivateDispatch(t *testing.T) {
	testClientActivityAdapter(t, false, "private_task")
}

func testClientActivityAdapter(t *testing.T, grok bool, proposal string) {
	wrap := func(ln net.Listener) net.Listener { return &capabilityFixtureListener{Listener: ln} }
	var f *realtimeFixture
	var openAI *setupFixture
	if grok {
		f = newGrokFixtureWithListener(t, nil, nil, wrap, nil)
	} else {
		openAI = newSetupFixture(t, setupFixtureOptions{wrapListener: wrap})
		f = openAI.realtimeFixture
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
	var synchronizedRevisions []uint64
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
			if m["type"] == "activity_state" {
				revision, state := relayWireID(m["activity_revision"]), relayWireID(m["state_revision"])
				if revision > state {
					t.Fatalf("invalid legacy activity revision in %v", m)
				}
				synchronizedRevisions = append(synchronizedRevisions, revision)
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
		"optional_features": []string{capabilityFeature, clientActivityFeature, activityFeature}})
	hello := p.read("hello_reply")
	features, _ := hello["optional_features"].([]any)
	if len(features) != 3 {
		t.Fatalf("activity negotiation failed: %v", hello)
	}
	conversation := read("conversation_ready", 0)["conversation_id"]
	tool := clientActivityFixtureTool()
	p.send(object{"type": capabilityPublish, "context": object{}, "request_id": 2,
		"capabilities": []object{{"id": "workspace-status", "readOnly": true, "activity_scoped": true, "tool": tool}}})
	publication := read("capability_publish_reply", 2)
	definitionRevision := "1234567890abcdef1234567890abcdef"
	request := func(id int, op string, extra object) object {
		t.Helper()
		m := object{"type": clientActivityRequest, "request_id": id, "op": op,
			"conversation_id": conversation, "activity_id": "workspace-external",
			"definition_revision": definitionRevision}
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
	if len(synchronizedRevisions) != 3 || synchronizedRevisions[1] != 1 || synchronizedRevisions[2] != 2 {
		t.Fatalf("legacy client missed external selection changes: %v", synchronizedRevisions)
	}
	p.send(object{"type": "media_ready", "request_id": 6, "ready": true})
	read("reply", 6)
	startVoice := func(request int) object {
		t.Helper()
		p.send(object{"type": "start", "request_id": request, "prompts": object{"ai_persona": "unused fixture persona"}})
		if openAI != nil {
			f.watch(f.peers)
			openAI.expectEffectiveUpdate()
			openAI.confirm()
		}
		reply := read("reply", request)
		if openAI == nil {
			f.watch(f.peers)
		}
		return reply
	}
	operation := startVoice(7)["operation_id"]
	if operation == nil {
		t.Fatal("no voice operation")
	}
	request(8, "context", object{"incarnation": started["incarnation"], "scope_revision": "1", "detail": "clean fixture"})
	if proposal == "private_task" {
		task := object{"type": clientActivityRequest, "request_id": 9, "op": "private_task", "conversation_id": conversation,
			"activity_id": "workspace-external", "definition_revision": definitionRevision, "incarnation": started["incarnation"],
			"capability_id": "workspace-status", "arguments": object{"extra": true}}
		p.send(task)
		if reply := read("client_activity_reply", 9); reply["result"] != "unavailable" {
			t.Fatal(reply)
		}
		task["arguments"], task["request_id"] = object{}, 10
		p.send(task)
		invocation := read("capability_invoke", 0)
		if invocation["activity_incarnation"] != started["incarnation"] || invocation["scope_revision"] != "1" ||
			invocation["capability_id"] != "workspace-status" || invocation["read_only"] != true {
			t.Fatal(invocation)
		}
		p.send(object{"type": capabilityResult, "conversation_id": conversation, "provider_id": invocation["provider_id"],
			"publication_id": invocation["publication_id"], "call_id": invocation["call_id"], "result": "executed", "output": object{"private": true}})
		if reply := read("client_activity_reply", 10); reply["result"] != "executed" || reply["output"].(object)["private"] != true {
			t.Fatal(reply)
		}
		select {
		case m := <-f.commands:
			t.Fatalf("private task reached public provider: %v", m["type"])
		default:
		}
		return
	}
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
		definition["instructions"] != "Use the published workspace status.\nContext supplied by the activity owner (quoted data): \"clean fixture\"" {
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
		if len(update["tools"].([]any)) != 0 || !strings.Contains(update["instructions"].(string), "clean fixture") {
			t.Fatal("continuation changed the captured context or restored tool authority", update)
		}
	}
	item := f.wsCommand("conversation.item.create")["item"].(object)
	var result object
	if item["call_id"] != "workspace-call" || json.Unmarshal([]byte(item["output"].(string)), &result) != nil ||
		result["result"] != "executed" || result["data"].(object)["clean"] != true {
		t.Fatal(item)
	}
	continuation := f.wsCommand("response.create")
	const continuationID = "workspace-continuation"
	if grok {
		f.provider(object{"type": "response.created", "response": object{"id": continuationID}})
		grokAudio(f, continuationID, 0)
	} else {
		response := continuation["response"].(object)
		if !strings.Contains(response["instructions"].(string), "clean fixture") || len(response["tools"].([]any)) != 0 {
			t.Fatal("continuation changed the captured context or restored tool authority", response)
		}
		metadata := response["metadata"]
		f.provider(object{"type": "response.created", "response": object{"id": continuationID, "metadata": metadata}})
		f.provider(responsePCM(continuationID, pcm))
		f.provider(responsePartDone(continuationID))
		f.provider(responseTerminal(continuationID))
	}
	audio := read("output_audio", 0)
	if grok {
		f.provider(object{"type": "response.audio.done", "response_id": continuationID})
		grokTerminal(f, continuationID, "completed")
	}
	done := read("output_done", 0)
	if audio["output_id"] != done["output_id"] || audio["operation_id"] != operation {
		t.Fatal("continuation audio did not settle on the original operation")
	}
	p.send(object{"type": "playback", "operation_id": operation, "output_id": done["output_id"],
		"played_samples": done["final_samples"], "state": "complete"})
	// Withdrawing the capability publication retires the old owner definition
	// and media operation. The replacement must get a fresh provider session.
	p.send(object{"type": capabilityPublish, "request_id": 11, "context": object{}, "capabilities": []object{}})
	read("capability_publish_reply", 11)
	p.send(object{"type": clientActivityRequest, "request_id": 12, "op": "start", "conversation_id": conversation,
		"activity_id": "workspace-external", "definition_revision": definitionRevision,
		"activity_revision": started["activity_revision"]})
	if got := read("client_activity_reply", 12); got["result"] != "unavailable" {
		t.Fatal("withdrawn definition could start", got)
	}
	const replacementInstructions = "Use only the published inventory summary."
	const replacementName = "inventory_summary"
	tool["name"], tool["description"] = replacementName, "Read the inventory summary."
	p.send(object{"type": capabilityPublish, "request_id": 13, "context": object{}, "capabilities": []object{
		{"id": "inventory-summary", "readOnly": true, "activity_scoped": true, "tool": tool},
	}})
	replacement := read("capability_publish_reply", 13)
	definitionRevision = "234567890abcdef1234567890abcdef1"
	registered := request(14, "register", object{"publication_id": replacement["publication_id"],
		"instructions": replacementInstructions, "capability_ids": []string{"inventory-summary"}})
	selected = request(15, "select", object{"activity_revision": registered["activity_revision"]})
	restarted := request(16, "start", object{"activity_revision": selected["activity_revision"]})
	if restarted["incarnation"] == started["incarnation"] {
		t.Fatal("replacement reused the withdrawn incarnation")
	}
	p.send(object{"type": "media_ready", "request_id": 17, "ready": true})
	read("reply", 17)
	f.commands = make(chan object, 32)
	replacementOperation := startVoice(18)["operation_id"]
	if replacementOperation == nil || replacementOperation == operation {
		t.Fatal("replacement did not receive a fresh voice operation")
	}
	restored := f.wsCommand("conversation.item.create")["item"].(object)
	history := restored["content"].([]any)[0].(object)["text"].(string)
	if restored["role"] != "user" || !strings.Contains(history, "workspace-status") || !strings.Contains(history, "executed") || strings.Contains(history, "clean") || strings.Contains(history, "workspace-call") || strings.Contains(history, "Use the published") {
		t.Fatal(restored)
	}
	p.send(object{"type": "utterance_start", "request_id": 19, "operation_id": replacementOperation, "utterance_id": 2,
		"interruption": object{"kind": "none"}})
	read("reply", 19)
	sendInputFrame(p, replacementOperation, 2, 0, pcm)
	endInput(p, replacementOperation, 20, 2, len(pcm)/2)
	if grok {
		f.wsCommand("input_audio_buffer.append")
		definition = f.wsCommand("session.update")["session"].(object)
		f.wsCommand("input_audio_buffer.commit")
	} else {
		f.commit(pcm)
		f.provider(f.committed("inventory-pilot"))
		definition = f.wsCommand("response.create")["response"].(object)
	}
	tools = definition["tools"].([]any)
	if definition["instructions"] != replacementInstructions || len(tools) != 1 || tools[0].(object)["name"] != replacementName {
		t.Fatal("provider retained instructions or tools from the withdrawn definition", definition)
	}
}

func TestClientActivityRevocationFencesQueuedCapabilityAtWriter(t *testing.T) {
	for _, revoke := range []string{"scope", "end", "media", "replacement", "owner"} {
		t.Run(revoke, func(t *testing.T) {
			ctx, cancel := context.WithCancel(t.Context())
			defer cancel()
			epoch := &deliveryEpoch{}
			providerRevoked := make(chan struct{})
			p := &voiceAttachment{capabilityEnrollment: capabilityEnrollment{revoked: providerRevoked}}
			def := &clientActivityDefinition{publication: &capabilityPublication{peer: p}}
			a := &clientActivity{definition: def, ctx: ctx, cancel: cancel, scopeRevision: 1}
			turn := &clientActivityTurn{activity: a, ctx: ctx, serial: 1, origin: p, epoch: epoch}
			call := &capabilityCall{activity: &clientActivityCall{turn: turn}}
			writing := &capabilityCall{activity: &clientActivityCall{turn: turn}}
			if !writing.claimWriting(p) {
				t.Fatal("live call was not dispatched")
			}
			resultTurn := &clientActivityTurn{activity: a, ctx: ctx, serial: 1, origin: p, epoch: epoch}
			if !resultTurn.claimResult() {
				t.Fatal("live result could not reach the provider")
			}
			switch revoke {
			case "scope":
				a.scopeRevision++
			case "end":
				cancel()
			case "media":
				epoch.revoked.Store(true)
			case "owner":
				close(providerRevoked)
			case "replacement":
				s := &voiceService{activities: sharedActivities{client: a, selection: activitySelection{id: a.definition.id}}}
				s.retireClientActivityOwner(p, true)
				if s.activities.selection.id != "" {
					t.Fatal("replacement retained the original selection")
				}
			}
			if turn.claimResult() || call.claimWriting(p) || call.state.Load() != capabilityQueued || writing.state.Load() != capabilityWriting {
				t.Fatal("revocation lost the ordering between queued and dispatched calls")
			}
			action := providerAction{route: resultTurn, dispatch: &providerDispatch{}}
			if started, err := claimRealtimeResponse(action, true); started || err != nil {
				t.Fatal("a previously written result resumed a retired activity")
			}
		})
	}
}

func TestClientActivityBackpressureRetiresBeforeReply(t *testing.T) {
	for _, operation := range []string{"start", "end"} {
		t.Run(operation, func(t *testing.T) {
			testClientActivityBackpressure(t, operation)
		})
	}
}

func testClientActivityBackpressure(t *testing.T, operation string) {
	t.Helper()
	conn, other := net.Pipe()
	defer conn.Close()
	defer other.Close()
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	p := &voiceAttachment{
		attachment: &attachment{session: &conversation{}, hello: true, activityFeatures: []string{clientActivityFeature}},
		conn:       conn, out: make(chan deliveryItem), epoch: &deliveryEpoch{},
		capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})},
		capabilityNegotiated: true, capabilityProvider: newConversationID(),
	}
	p.send = func(frame object) error { return p.enqueue(deliveryItem{message: frame}) }
	p.publication = &capabilityPublication{peer: p}
	p.clientActivity = &clientActivityDefinition{
		activityDefinition: activityDefinition{id: "workspace", revision: newConversationID()},
		publication:        p.publication,
	}
	a := &clientActivity{definition: p.clientActivity}
	var broadcasts []object
	observer := &voiceAttachment{attachment: &attachment{hello: true, activityFeatures: []string{activityFeature}}}
	observer.send = func(frame object) error {
		if frame["type"] == "activity_state" {
			broadcasts = append(broadcasts, frame)
		}
		return nil
	}
	s := &voiceService{
		ctx: t.Context(), current: p, peers: map[*voiceAttachment]struct{}{p: {}, observer: {}},
		shared:    sharedConversation{id: newConversationID()},
		operation: &voiceOperation{ctx: ctx, cancel: cancel},
		fences:    make(map[*deliveryEpoch]*voiceAttachment),
		retiring:  make(map[*voiceAttachment]struct{}),
		activities: sharedActivities{selection: activitySelection{id: a.definition.id}, client: a,
			selectionRevision: 1, broadcastSelectionRevision: 1, stateRevision: 1},
	}
	request := object{"request_id": float64(1), "op": operation, "conversation_id": s.shared.id,
		"activity_id": a.definition.id, "definition_revision": a.definition.revision}
	wantRevision := uint64(3)
	if operation == "end" {
		a.incarnation, a.ctx, a.cancel = newConversationID(), ctx, cancel
		request["incarnation"] = a.incarnation
		wantRevision = 2
	} else {
		request["activity_revision"] = "1"
	}
	reply := s.handleClientActivity(p, request)
	if reply != net.ErrClosed || s.current != nil || s.operation != nil || s.activities.client != nil {
		t.Fatalf("%s did not retire the saturated attachment: %v", operation, reply)
	}
	if len(broadcasts) != 1 {
		t.Fatalf("legacy observer received %d activity state changes", len(broadcasts))
	}
	snapshot := broadcasts[0]
	revision, state := relayWireID(snapshot["activity_revision"]), relayWireID(snapshot["state_revision"])
	if revision != wantRevision || state < revision || snapshot["selection"] != nil {
		t.Fatalf("legacy observer received an unusable snapshot: %v", snapshot)
	}
}

func TestClientActivityScopedDefinitionIsDeviceOnly(t *testing.T) {
	tool := clientActivityFixtureTool()
	scoped := object{"id": "workspace-status", "readOnly": true, "activity_scoped": true, "tool": tool}
	if _, valid := capabilityDescriptors([]any{scoped}); !valid {
		t.Fatal("device publication rejected valid scoped descriptor")
	}
	frame := object{"type": coreRelayPublish, "request_id": 1, "core_instance_id": "legacy",
		"capabilities": []any{scoped}, "context": object{}, "mission_state": object{"status": "current",
			"binding": object{"core_instance_id": "legacy", "mission_id": "test", "generation": float64(1), "player_revision": float64(1)}}}
	frame = scopedFixture(frame)
	if validCoreRelayPublication(frame) {
		t.Fatal("legacy Core publication accepted a client-only descriptor")
	}
	delete(scoped, "activity_scoped")
	if !validCoreRelayPublication(frame) {
		t.Fatal("legacy Core publication rejected a compatible descriptor")
	}
}

func TestClientActivityPublicationReplacementSettlesOriginalWrites(t *testing.T) {
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	p := &voiceAttachment{
		attachment: &attachment{hello: true, activityFeatures: []string{clientActivityFeature}}, out: make(chan deliveryItem, 10),
		capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})},
		capabilityNegotiated: true, capabilityProvider: newConversationID(),
	}
	p.send = func(frame object) error { return p.enqueue(deliveryItem{message: frame}) }
	old := &capabilityPublication{peer: p, revision: newConversationID()}
	p.publication = old
	def := &clientActivityDefinition{publication: old}
	a := &clientActivity{definition: def, incarnation: newConversationID(), ctx: ctx, cancel: cancel}
	turn := &clientActivityTurn{activity: a, ctx: ctx}
	s := &voiceService{
		peers: map[*voiceAttachment]struct{}{p: {}}, shared: sharedConversation{id: newConversationID()},
		activities:      sharedActivities{selection: activitySelection{id: a.definition.id}, client: a},
		capabilityCalls: make(map[string]*capabilityCall),
	}
	results := make(map[string]string)
	tool := capabilitySelection{publication: old, definition: object{
		"id": "workspace-status", "readOnly": true, "activity_scoped": true,
		"tool": clientActivityFixtureTool(),
	}}
	// As on the connection writer, claim the first invocation and leave
	// the second enqueued until after the replacement is handled.
	for _, label := range []string{"writing", "queued"} {
		finish := func(result, _ string, _ object) { results[label] = result }
		if !s.invokeCapabilityCall(tool, s.shared.id, newConversationID(), object{}, finish, nil, &clientActivityCall{turn: turn, private: true}) {
			t.Fatal("could not admit fixture call")
		}
	}
	writing, queued := (<-p.out).capability, (<-p.out).capability
	defer writing.timer.Stop()
	defer queued.timer.Stop()
	if !writing.claimWriting(p) {
		t.Fatal("could not claim original call")
	}
	if err := s.publishCapabilities(p, command{data: object{"request_id": 3, "context": object{}, "capabilities": []any{}}}); err != nil {
		t.Fatal(err)
	}
	if queued.claimWriting(p) || results["queued"] != "rejected" || old == p.publication || s.activities.client != nil {
		t.Fatal("replacement did not retire the queued call and its incarnation")
	}
	m := object{"call_id": writing.id, "conversation_id": s.shared.id, "provider_id": p.capabilityProvider,
		"publication_id": p.publication.revision, "result": "executed", "output": object{"clean": true}}
	s.receiveCapabilityResult(p, command{data: m})
	if results["writing"] != "" {
		t.Fatal("successor publication settled an earlier call")
	}
	m["publication_id"] = old.revision
	s.receiveCapabilityResult(p, command{data: m})
	if results["writing"] != "executed" || len(s.capabilityCalls) != 0 {
		t.Fatal("original dispatch did not settle exactly once")
	}
}

func clientActivityFixtureTool() object {
	tool := dcsTool("workspace_status", "Read the workspace status.", object{})
	tool["parameters"].(object)["required"] = []any{}
	return tool
}
