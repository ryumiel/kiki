package voice

import (
	"bufio"
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"os"
	"slices"
	"strconv"
	"strings"
	"testing"
	"time"
)

func TestIntegrationConditionNoticeNativeReplay(t *testing.T) {
	testIntegrationNoticeNativeReplay(t, "condition")
	t.Run("missing player", func(t *testing.T) { testIntegrationNoticeNativeReplay(t, "missing") })
	t.Run("seat change before audio", func(t *testing.T) { testIntegrationNoticeNativeReplay(t, "seat") })
}

func TestIntegrationTimerNoticeNativeReplay(t *testing.T) {
	testIntegrationNoticeNativeReplay(t, "timer")
}

func TestIntegrationFlightNotePaginationNativeReplay(t *testing.T) {
	testIntegrationNoticeNativeReplay(t, "notes")
}

func testIntegrationNoticeNativeReplay(t *testing.T, kind string) {
	t.Helper()
	seat := kind == "seat"
	missing := kind == "missing"
	condition := kind == "condition" || seat || missing
	terminal := make(chan struct{}, 1)
	created := make(chan struct{}, 1)
	timer, notes := kind == "timer", kind == "notes"
	binary := os.Getenv("KIKI_TEST_CORE_REPLAY_BINARY")
	if binary == "" {
		t.Skip("set KIKI_TEST_CORE_REPLAY_BINARY to the native runtime test binary")
	}
	core := openRustReplay(t, binary, "protected_rio_transport::verified_core_relay::tests::replay_integration_condition_alert")
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(c *serviceConfig) {
		if seat {
			c.afterProviderFact = func(fact providerFact) {
				if fact.response == "condition-notice" {
					switch fact.kind {
					case factCreated:
						created <- struct{}{}
					case factTerminal:
						terminal <- struct{}{}
					}
				}
			}
		}
		c.mode = "general"
		c.clientPolicy = true
		c.coreRelayGrant = func(e capabilityEnrollment) (coreRelayGrant, bool) {
			return coreRelayGrant{coreRef: fixtureCoreRef, name: "Fixture Integration"}, e.device == ([16]byte{1})
		}
	})
	conn, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if err := conn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	var traffic bytes.Buffer
	p := peer{t, conn, bufio.NewReaderSize(io.TeeReader(conn, &traffic), maxLine)}
	if condition {
		defer func() {
			invokes := 0
			scanner := bufio.NewScanner(&traffic)
			scanner.Buffer(nil, maxLine)
			for scanner.Scan() {
				var frame object
				if err := json.Unmarshal(scanner.Bytes(), &frame); err != nil {
					t.Fatal(err)
				}
				if frame["type"] == "core_relay_invoke" {
					invokes++
				}
			}
			if scanner.Err() != nil || invokes != 0 {
				t.Errorf("condition invocations %d, scan %v", invokes, scanner.Err())
			}
		}()
	}
	features := []string{activityFeature, coreRelayFeature, capabilityFeature, voiceHandoffFeature, clientActivityFeature,
		coreActivityFeature, coreRelayNoticeFeature}
	features = append(features, coreRelayRecordsFeature, worldFeature)
	p.send(object{"type": "hello", "request_id": 1, "version": 3, "optional_features": features})
	hello := p.read("hello_reply")
	if features := hello["optional_features"].([]any); !slices.Contains(features, coreRelayNoticeFeature) || !slices.Contains(features, coreRelayRecordsFeature) {
		t.Fatal(hello)
	}
	initial := fixtureReadUntil(p, "conversation_snapshot", nil)
	fixtureReadUntil(p, "conversation_ready", nil)
	core.send(object{"conversation_id": initial["conversation_id"], "timer": timer, "notes": notes, "missing_player": missing})
	publish := core.read(coreRelayPublish)
	p.send(publish)
	publication := fixtureReadUntil(p, "core_relay_publish_reply", nil)
	if publication["result"] != "ok" {
		t.Fatal(publication)
	}
	core.send(publication)
	p.send(object{"type": activityRequest, "request_id": 3, "conversation_id": initial["conversation_id"],
		"activity": "dcs", "op": "start", "activity_revision": "0"})
	revision := fixtureReadUntil(p, "activity_reply", nil)
	if revision["result"] != "ok" {
		t.Fatal(revision)
	}
	p.send(object{"type": "media_ready", "request_id": 4, "ready": true})
	p.reply(4)
	p.status(nil, false, false)
	p.send(object{"type": "start", "request_id": 5, "prompt_sets": object{
		"general": object{"user_profile": "", "ai_persona": "Fixture"},
		"dcs":     object{"user_profile": "", "ai_persona": "Fixture"},
	}})
	var op any
	var scope object
	for op == nil || scope == nil {
		raw, err := readLine(p.r)
		var message object
		if err != nil || json.Unmarshal(raw, &message) != nil {
			t.Fatalf("waiting for start and scope: %v (%s)", err, raw)
		}
		switch message["type"] {
		case "reply":
			if message["request_id"] == float64(5) {
				op = message["operation_id"]
			}
		case "core_relay_notice_scope":
			scope = message
		}
	}
	fixtureReadUntil(p, "status", func(m object) bool { return m["operation_id"] == op })
	if scope["operation_id"] != op || scope["publication_id"] != publication["publication_id"] {
		t.Fatal(scope)
	}
	core.send(scope)
	if condition {
		p.send(core.read(worldSnapshot))
	}

	expectSharedEvent(p, "conversation_event", initial, "1", "state")
	f.watch(f.peers)
	p.send(object{"type": "utterance_start", "request_id": 6, "operation_id": op, "utterance_id": 1,
		"interruption": object{"kind": "none"}})
	p.reply(6)
	p.status(op, true, false)
	pcm := testPCM(8, 13)
	sendInputFrame(p, op, 1, 0, pcm)
	endInput(p, op, 7, 1, len(pcm)/2)
	dcsCommit(f, pcm)
	f.provider(f.committed("fixture-pilot"))
	p.reply(7)
	response := f.wsCommand("response.create")["response"].(object)
	counts := map[string]int{}
	name, noteOffers := "", 0
	for _, raw := range response["tools"].([]any) {
		tool := raw.(object)
		counts[tool["name"].(string)]++
		switch {
		case notes && tool["name"] == "list_flight_notes", timer && tool["name"] == "start_mission_timer":
			name = tool["name"].(string)
		case condition && tool["name"] == "set_condition_alert":
			name = tool["name"].(string)
		case tool["name"] == "save_flight_note":
			noteOffers++
		}
	}
	if condition && (counts["set_condition_alert"] != 1 || counts["cancel_condition_alert"] != 1) {
		t.Fatal(counts)
	}
	if name == "" || noteOffers != 1 {
		t.Fatal("expected one Integration tool of each kind", response)
	}
	arguments := `{"kind":"eta","threshold":300}`
	if notes {
		arguments = `{"sortie":"current"}`
	} else if timer {
		arguments = `{"duration_seconds":1,"reminder":"fixture reminder"}`
	}
	turn := response["metadata"].(object)["turn"].(string)
	f.provider(responseCreated("condition-start", turn))
	f.provider(object{"type": "response.done", "response": object{"id": "condition-start", "status": "completed",
		"output": []object{{"type": "function_call", "id": "tool-item", "call_id": "tool-call", "status": "completed",
			"name": name, "arguments": arguments}}}})
	if !condition {
		call := fixtureReadUntil(p, "core_relay_invoke", nil)
		if call["scope_id"] != scope["scope_id"] {
			t.Fatal(call)
		}
		core.send(call)
		p.send(core.read(coreRelayResult))
	}
	item := f.wsCommand("conversation.item.create")["item"].(object)
	var result object
	if err := json.Unmarshal([]byte(item["output"].(string)), &result); err != nil {
		t.Fatal(err)
	}
	data, _ := result["data"].(object)
	if notes {
		checkNoteContinuation(t, f, p, core, scope, data)
		return
	}
	if missing {
		if result["result"] != "unavailable" || result["alert_id"] != nil {
			t.Fatal("unverified player registered", result)
		}
	} else if timer && data["outcome"] != "executed" || condition && (result["result"] != "ok" || result["alert_id"] == nil) {
		t.Fatal("native tool did not register", result)
	}
	followup := f.wsCommand("response.create")["response"].(object)
	f.provider(object{"type": "response.created", "response": object{"id": "condition-result", "metadata": followup["metadata"]}})
	f.provider(object{"type": "response.done", "response": object{"id": "condition-result", "status": "completed", "output": []object{}}})

	if condition {
		p.status(op, false, false)
		heartbeat(p)
		f.wsBarrier()
		f.noCreate()
		requestTurn(p, op, 8, 2, false)
	}
	core.send(object{"step": "cross_threshold"})
	var delta object
	if condition {
		delta = core.read(worldDelta)
		if drain := core.read("drained"); drain["condition_notices"] != float64(0) {
			t.Fatal(drain)
		}
		p.send(delta)
		heartbeat(p)
		f.wsBarrier()
		f.noCreate()
		abortInput(p, op, 9, 2)
		p.reply(9)
		p.status(op, false, false)
		if missing {
			heartbeat(p)
			f.wsBarrier()
			f.noCreate()
			return
		}
	} else {
		notice := core.read(coreRelayNotice)
		p.send(notice)
		status := fixtureReadUntil(p, "core_relay_notice_status", nil)
		if status["status"] != "selected" || status["scope_id"] != scope["scope_id"] {
			t.Fatal(status)
		}
		core.send(status)
	}
	response = f.wsCommand("response.create")["response"].(object)
	expected := "Estimated time to Checkpoint was 240 seconds."
	if timer {
		expected = "Your mission timer is complete. fixture reminder"
	}
	if !strings.Contains(response["instructions"].(string), expected) {
		t.Fatal(response)
	}
	f.provider(object{"type": "response.created", "response": object{"id": "condition-notice", "metadata": response["metadata"]}})
	if seat {
		select {
		case <-created:
		case <-f.ctx.Done():
			t.Fatal("announcement not admitted")
		}
		publish["request_id"] = 10
		publish["previous_publication_id"] = publication["publication_id"]
		publish["context_scope_id"] = newConversationID()
		publish["transition_revision"] = "2"
		publish["observation_revision"] = "2"
		publish["world_model"].(object)["player"] = "2"
		publish["activity_definition"].(object)["definition_revision"] = newConversationID()
		p.send(publish)
		if reply := fixtureReadUntil(p, "core_relay_publish_reply", nil); reply["result"] != "ok" {
			t.Fatal(reply)
		}
		if cancel := f.wsCommand("response.cancel"); cancel["response_id"] != "condition-notice" {
			t.Fatal(cancel)
		}
		f.provider(responsePCM("condition-notice", testPCM(48, 3)))
		f.provider(assistantTerminalText("condition-notice", "Late speech."))
		select {
		case <-terminal:
		case <-f.ctx.Done():
			t.Fatal("late provider terminal not consumed")
		}
		p.send(object{"type": "heartbeat"})
		for {
			raw, err := readLine(p.r)
			var m object
			if err != nil || json.Unmarshal(raw, &m) != nil {
				t.Fatal(err)
			}
			if m["type"] == "output_audio" || m["type"] == "output_done" {
				t.Fatal("stale audio", m)
			}
			if m["type"] == "heartbeat" {
				break
			}
		}
		requestTurn(p, op, 11, 3, false)
		abortInput(p, op, 12, 3)
		p.reply(12)
		return
	}
	f.provider(responsePCM("condition-notice", []byte{1, 2}))
	f.provider(responsePartDone("condition-notice"))
	f.provider(responseTerminal("condition-notice"))
	fixturePlayback(p, op)
	if condition {
		p.send(delta)
		heartbeat(p)
		f.wsBarrier()
		f.noCreate()
	}
	p.send(object{"type": activityRequest, "request_id": 10, "conversation_id": initial["conversation_id"],
		"activity": "dcs", "op": "end", "activity_revision": revision["activity_revision"]})
	retired := fixtureReadUntil(p, "core_relay_notice_scope", nil)
	if retired["retired_scope_id"] != scope["scope_id"] {
		t.Fatal(retired)
	}
	if condition {
		p.send(delta)
		p.send(object{"type": "heartbeat"})
		fixtureReadUntil(p, "heartbeat", nil)
		f.wsBarrier()
		f.noCreate()
		return
	}
	core.send(retired)
	p.send(core.read(coreRelayNotice))
}

func checkNoteContinuation(t *testing.T, f *realtimeFixture, p, core peer, scope, first object) {
	t.Helper()
	offset, ok := first["next_offset"].(float64)
	if first["result"] != "ok" || !ok || offset != float64(len(first["notes"].([]any))) {
		t.Fatal("expected first retained note page and continuation", first["result"], offset)
	}
	followup := f.wsCommand("response.create")["response"].(object)
	if !slices.ContainsFunc(followup["tools"].([]any), func(raw any) bool {
		return raw.(object)["name"] == "list_flight_notes"
	}) {
		t.Fatal("follow-up omitted the scoped note lookup")
	}
	f.provider(object{"type": "response.created", "response": object{"id": "note-page-two", "metadata": followup["metadata"]}})
	f.provider(object{"type": "response.done", "response": object{"id": "note-page-two", "status": "completed",
		"output": []object{{"type": "function_call", "id": "note-two", "call_id": "notes-two", "status": "completed",
			"name": "list_flight_notes", "arguments": fmt.Sprintf(`{"sortie":"current","offset":%.0f}`, offset)}}}})
	call := fixtureReadUntil(p, "core_relay_invoke", nil)
	if call["scope_id"] != scope["scope_id"] || call["arguments"].(object)["offset"] != offset {
		t.Fatal("note continuation changed authority or lost the cursor", call)
	}
	core.send(call)
	p.send(core.read(coreRelayResult))
	item := f.wsCommand("conversation.item.create")["item"].(object)
	var result object
	if err := json.Unmarshal([]byte(item["output"].(string)), &result); err != nil {
		t.Fatal(err)
	}
	second := result["data"].(object)
	if second["result"] != "ok" || second["next_offset"] != nil || offset+float64(len(second["notes"].([]any))) != 21 {
		t.Fatal("note continuation did not return the remaining records", second["result"], second["next_offset"])
	}
}

func TestRelayNoticeScopeRetiresUnsentCallsAndLeavesWritingCallsToSettle(t *testing.T) {
	op := &voiceOperation{state: conversation{id: newConversationID()}}
	reference := "00000000000000000000000000000001"
	relay := &attachedCoreRelay{
		binding:   activityCoreBinding{logicalID: "fixture", enrollment: make(chan struct{})},
		state:     newCoreRelayState(reference, func(coreRelaySettlement) {}),
		available: true, scope: "one", transition: 1,
	}
	publication, change := relay.state.publish("fixture", 0)
	if change != coreRelayAccepted {
		t.Fatal(change)
	}
	out := make([]object, 0, 3)
	p := &voiceAttachment{coreRelay: relay, capabilityEnrollment: capabilityEnrollment{
		device: [16]byte{1}, revoked: relay.binding.enrollment},
	}
	p.attachment = &attachment{hello: true, activityFeatures: []string{coreRelayNoticeFeature}, send: func(frame object) error {
		out = append(out, frame)
		return nil
	}}
	s := &voiceService{operation: op, peers: map[*voiceAttachment]struct{}{p: {}}}
	s.shared.Open()
	s.activities.selection = activitySelection{ID: legacyCoreActivity, Core: relay.binding}
	s.syncCoreRelayNoticeScopes()
	if len(out) != 1 || relay.noticeScope.id == "" {
		t.Fatal(out)
	}
	scope := relay.noticeScope.id
	queued := relay.state.queue(s.shared.ID(), publication)
	writing := relay.state.queue(s.shared.ID(), publication)
	queued.moduleScope, writing.moduleScope = scope, scope
	if !writing.beginWrite() {
		t.Fatal("unable to simulate original dispatch")
	}
	notice := object{"scope_id": scope, "sequence": "1", "notice_id": reference,
		"provider_id": reference, "publication_id": reference, "op": "queue", "text": "Fixture threshold reached."}
	if err := s.acceptRelayNotice(p, notice); err != nil || len(op.pendingTimerSpeech) != 1 {
		t.Fatal(op.pendingTimerSpeech, err)
	}
	if err := s.acceptRelayNotice(p, notice); err != nil || len(op.pendingTimerSpeech) != 1 {
		t.Fatal("duplicate notice entered the queue", op.pendingTimerSpeech, err)
	}
	cancel := relay.state.queue(s.shared.ID(), publication)
	cancel.moduleScope = scope
	cancel.noticeDiscardID = reference
	if !cancel.beginWrite() {
		t.Fatal("failed to dispatch cancel invocation")
	}
	receipt := object{"type": coreRelayResult, "provider_id": reference, "publication_id": reference,
		"conversation_id": s.shared.ID(), "call_id": strconv.FormatUint(cancel.ref.call, 10),
		"result": "executed", "output": object{"result": "ok"}, "notice_discard_id": reference}
	mismatched := relay.state.queue(s.shared.ID(), publication)
	mismatched.moduleScope, mismatched.noticeDiscardID = scope, newConversationID()
	if !mismatched.beginWrite() {
		t.Fatal("failed to dispatch unrelated cancellation")
	}
	receipt["call_id"] = strconv.FormatUint(mismatched.ref.call, 10)
	if err := s.handleCoreRelay(p, command{kind: coreRelayResult, data: receipt}); err != nil || len(op.pendingTimerSpeech) != 1 {
		t.Fatal("mismatched receipt discarded another notice", op.pendingTimerSpeech, err)
	}
	compatible := relay.state.queue(s.shared.ID(), publication)
	compatible.moduleScope, compatible.noticeDiscardID = scope, reference
	if !compatible.beginWrite() {
		t.Fatal("failed to dispatch compatibility invocation")
	}
	receipt["call_id"] = strconv.FormatUint(compatible.ref.call, 10)
	delete(receipt, "notice_discard_id")
	if err := s.handleCoreRelay(p, command{kind: coreRelayResult, data: receipt}); err != nil || len(op.pendingTimerSpeech) != 1 {
		t.Fatal("omitted discard field affected the notice queue", op.pendingTimerSpeech, err)
	}
	receipt["call_id"] = strconv.FormatUint(cancel.ref.call, 10)
	receipt["notice_discard_id"] = reference
	if err := s.handleCoreRelay(p, command{kind: coreRelayResult, data: receipt}); err != nil || len(op.pendingTimerSpeech) != 0 {
		t.Fatal("successful cancellation retained its pending notice", op.pendingTimerSpeech, err)
	}
	notice["sequence"] = "2"
	if err := s.acceptRelayNotice(p, notice); err != nil || len(op.pendingTimerSpeech) != 1 {
		t.Fatal("replacement notice did not enter its scope", op.pendingTimerSpeech, err)
	}
	// Once selected, a later cancellation cannot invalidate the acknowledgment
	// or clear another notice already queued on the same scope.
	s.current = p
	selected := op.pendingTimerSpeech[0].relayNotice
	op.pendingTimerSpeech = op.pendingTimerSpeech[1:]
	if !s.selectRelayNotice(selected, p) || out[len(out)-1]["status"] != "selected" {
		t.Fatal("notice was not acknowledged at selection", out)
	}
	notice["notice_id"] = "00000000000000000000000000000002"
	notice["sequence"] = "3"
	if err := s.acceptRelayNotice(p, notice); err != nil || len(op.pendingTimerSpeech) != 1 {
		t.Fatal("unrelated notice did not enter its scope", op.pendingTimerSpeech, err)
	}
	if err := s.handleCoreRelay(p, command{kind: coreRelayResult, data: receipt}); err != nil || len(op.pendingTimerSpeech) != 1 {
		t.Fatal("duplicate result was not safely ignored", err)
	}
	later := relay.state.queue(s.shared.ID(), publication)
	later.moduleScope, later.noticeDiscardID = scope, reference
	if !later.beginWrite() {
		t.Fatal("failed to dispatch cancellation after selection")
	}
	receipt["call_id"] = strconv.FormatUint(later.ref.call, 10)
	if err := s.handleCoreRelay(p, command{kind: coreRelayResult, data: receipt}); err != nil || len(op.pendingTimerSpeech) != 1 || out[len(out)-1]["status"] != "selected" {
		t.Fatal("later cancellation affected unrelated queue or acknowledgment", op.pendingTimerSpeech, out, err)
	}
	s.operation = nil
	s.syncCoreRelayNoticeScopes()
	if len(op.pendingTimerSpeech) != 0 || queued.beginWrite() {
		t.Fatal("retired scope retained queued work")
	}
	if !relay.state.acceptResult(writing.ref) || relay.state.acceptResult(writing.ref) {
		t.Fatal("writing result did not settle once on its original identity")
	}
	notice["sequence"] = "3"
	if err := s.acceptRelayNotice(p, notice); err != nil || len(op.pendingTimerSpeech) != 0 {
		t.Fatal("retired scope admitted a late notice", op.pendingTimerSpeech, err)
	}
	s.operation = op
	s.syncCoreRelayNoticeScopes()
	replacementScope := relay.noticeScope.id
	notice["scope_id"] = replacementScope
	if err := s.acceptRelayNotice(p, notice); err != nil || len(op.pendingTimerSpeech) != 1 {
		t.Fatal("replacement scope did not accept a notice", op.pendingTimerSpeech, err)
	}
	s.detachCoreRelay(p)
	if p.coreRelay != nil || len(op.pendingTimerSpeech) != 0 || !slices.ContainsFunc(out, func(frame object) bool {
		return frame["retired_scope_id"] == replacementScope
	}) {
		t.Fatal("detached owner retained notice capacity or missed retirement", op.pendingTimerSpeech, out)
	}
}
