package voice

import (
	"encoding/json"
	"net"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
)

func TestPilotSteeringReadContinuationOnRelay(t *testing.T) {
	descriptors := []object{
		{"id": "query_f14_navigation_status", "readOnly": true, "tool": dcsTool("query_f14_navigation_status", "Read steering", object{})},
		{"id": "execute_jester", "readOnly": false, "tool": dcsTool("execute_jester", "Change steering", object{"intent": object{"type": "string"}}, "intent")},
	}
	tools := []object{descriptors[0]["tool"].(object), descriptors[1]["tool"].(object)}
	shared := &dcsTurn{relayTools: tools, catalog: &publicationTurn{byName: map[string]*publishedTool{
		"query_f14_navigation_status": {descriptor: descriptors[0]},
		"execute_jester":              {descriptor: descriptors[1]},
	}}}
	first := shared.availableTools(false, false)
	followup := shared.availableTools(true, true)
	if len(first) != 2 {
		t.Fatalf("initial catalog lost a steering operation: %v", first)
	}
	if len(followup) != 1 || followup[0]["name"] != "query_f14_navigation_status" {
		t.Fatalf("steering read is unavailable after explicit selection: %v", followup)
	}
}

// A provider continuation proposing a command after a read cannot dispatch
// an unrequested simulator action. An explicit initial action remains valid.
func TestPilotSteeringReadDoesNotAuthorizeMutation(t *testing.T) {
	turn := &dcsTurn{catalog: &publicationTurn{byName: map[string]*publishedTool{"execute_jester": {descriptor: object{"readOnly": false}}, "execute_checklist": {descriptor: object{"readOnly": false}}}}}
	provider := &realtimeProvider{}
	settlement := &realtimeDCSSettlement{}
	seen := calls.NewRegistry("op", maxRealtimeResponses)
	continuation := realtimeCreate{route: turn, followup: true, readFollowup: true, sequence: 2}
	proposal := &providerFact{tool: &calls.Call{Name: "execute_jester", CallID: "change"}}
	if provider.acceptDCSTool(continuation, settlement, seen, proposal) {
		t.Fatal("a steering read continuation admitted a mutation")
	}
	initial := realtimeCreate{route: turn, dcsFirst: true}
	if !provider.acceptDCSTool(initial, settlement, seen, proposal) {
		t.Fatal("an explicit initial steering request was rejected")
	}
}

// A continuation cannot turn a narration request into a checklist mutation.
func TestPilotChecklistNarrationHasNoCoreAction(t *testing.T) {
	turn := &dcsTurn{catalog: &publicationTurn{byName: map[string]*publishedTool{"execute_jester": {descriptor: object{"readOnly": false}}, "execute_checklist": {descriptor: object{"readOnly": false}}}}}
	provider := &realtimeProvider{}
	continuation := realtimeCreate{route: turn, followup: true, readFollowup: true}
	proposal := &providerFact{tool: &calls.Call{Name: "execute_checklist", CallID: "advance"}}
	if provider.acceptDCSTool(continuation, &realtimeDCSSettlement{}, calls.NewRegistry("op", maxRealtimeResponses), proposal) {
		t.Fatal("narration continuation advanced a Core checklist")
	}
}

func finishPilotSpeech(f *realtimeFixture, p peer, op any, create object, response, speech string, shared bool) {
	f.t.Helper()
	f.provider(object{"type": "response.created", "response": object{"id": response, "metadata": create["metadata"]}})
	f.provider(assistantItem(response, "assistant-"+response))
	f.provider(responsePCM(response, testPCM(4, 3)))
	if shared {
		fixtureReadUntil(p, "status", func(m object) bool { return m["operation_id"] == op && m["output_active"] == true })
	} else {
		p.status(op, false, true)
	}
	audio := p.read("output_audio")
	f.provider(responsePartDone(response))
	f.provider(assistantTerminalText(response, speech))
	if shared {
		seenTranscript, seenDone := false, false
		for !seenTranscript || !seenDone {
			line, err := p.readRaw()
			var frame object
			if err != nil || json.Unmarshal(line, &frame) != nil {
				f.t.Fatalf("waiting for clarification playback: %v", err)
			}
			if frame["type"] == "core_relay_invoke" {
				f.t.Fatalf("clarification invoked a Core tool: %v", frame)
			}
			if frame["type"] == "conversation_event" {
				event, _ := frame["event"].(object)
				seenTranscript = seenTranscript || event["text"] == speech
			}
			seenDone = seenDone || frame["type"] == "output_done"
		}
	} else {
		if transcript := p.read("transcript"); transcript["text"] != speech {
			f.t.Fatalf("clarification not delivered: %v", transcript)
		}
		p.read("output_done")
	}
	p.send(object{"type": "playback", "state": "complete", "operation_id": op, "output_id": audio["output_id"], "played_samples": 4})
	if shared {
		fixtureReadUntil(p, "status", func(m object) bool { return m["operation_id"] == op && m["output_active"] == false })
	} else {
		p.status(op, false, false)
	}
}

// The provider is deterministic: the fixture submits the tool proposal that
// the pilot utterance is intended to produce. It validates generation routing,
// not speech recognition or a language model's intent classification.
func TestPilotSharedGenerationReadsAfterSteeringChange(t *testing.T) {
	for _, scenario := range []string{"change", "current", "ambiguous"} {
		t.Run(scenario, func(t *testing.T) { pilotSharedSteering(t, scenario) })
	}
}

func startSharedQueryTurn(t *testing.T, publicationFrame object) (*realtimeFixture, peer, object, any, object, string) {
	return startRelayTurn(t, publicationFrame, false)
}

func startRelayTurn(t *testing.T, publicationFrame object, grok bool) (*realtimeFixture, peer, object, any, object, string) {
	wrap := func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}
	configure := func(c *serviceConfig) {
		c.mode = "general"
		c.coreRelayGrant = func(e capabilityEnrollment) (coreRelayGrant, bool) {
			return coreRelayGrant{coreRef: fixtureCoreRef, name: "simulator"}, e.device == ([16]byte{1})
		}
	}
	var f *realtimeFixture
	if grok {
		f = newGrokFixtureWithListener(t, configure, nil, wrap, nil)
	} else {
		f = newRealtimeFixtureWithConfig(t, wrap, nil, configure)
	}
	conn, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	if err := conn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	p := upgradePeer(t, conn)
	p.send(object{"type": "hello", "request_id": 1, "version": 4, "optional_features": []string{activityFeature, coreRelayFeature, capabilityFeature, voiceHandoffFeature, clientActivityFeature, coreActivityFeature}})
	p.read("hello_reply")
	p.read("status")
	initial := p.read("conversation_snapshot")
	p.read("conversation_ready")
	p.read("capability_availability")
	p.read(voiceStateType)
	p.read("activity_state")
	if reply := publishClock(p, 12, true); reply["result"] != "ok" {
		t.Fatal(reply)
	}
	p.read("capability_availability")
	publicationFrame["activity_definition"] = fixtureRelayDefinition()
	p.send(publicationFrame)
	publication := p.read("core_relay_publish_reply")
	if publication["result"] != "ok" {
		t.Fatal(publication)
	}
	p.read("activity_state")
	p.send(object{"type": activityRequest, "request_id": 3, "conversation_id": initial["conversation_id"], "activity": "dcs", "op": "start", "activity_revision": "0"})
	p.read("activity_state")
	if reply := p.read("activity_reply"); reply["result"] != "ok" {
		t.Fatal(reply)
	}
	p.send(object{"type": "media_ready", "request_id": 4, "ready": true})
	p.reply(4)
	p.status(nil, false, false)
	p.send(object{"type": "start", "request_id": 5})
	op := p.reply(5)["operation_id"]
	p.status(op, false, false)
	expectSharedEvent(p, "conversation_event", initial, "1", "state")
	f.watch(f.peers)
	pcm := testPCM(12, 9)
	sendTurn(p, op, 6, 1, pcm)
	if grok {
		f.wsCommand("input_audio_buffer.append")
		session := f.wsCommand("session.update")["session"].(object)
		f.wsCommand("input_audio_buffer.commit")
		f.provider(f.committed("next-waypoint"))
		p.reply(7)
		return f, p, initial, op, session, ""
	}
	f.commit(pcm)
	f.provider(f.committed("next-waypoint"))
	first := f.wsCommand("response.create")["response"].(object)
	token := first["metadata"].(object)["turn"].(string)
	p.reply(7)
	return f, p, initial, op, first, token
}

func pilotSharedSteering(t *testing.T, scenario string) {
	binding := object{"core_instance_id": "local-runtime", "mission_id": "local-mission", "generation": 1, "player_revision": 1}
	capabilities := []object{
		{"id": "query_f14_navigation_status", "readOnly": true, "tool": dcsTool("query_f14_navigation_status", "Read steering", object{})},
		{"id": "execute_jester", "readOnly": false, "tool": dcsTool("execute_jester", "Select navigation", object{"intent": object{"type": "string"}}, "intent")},
	}
	f, p, initial, op, first, token := startSharedQueryTurn(t, object{"type": coreRelayPublish, "context": object{}, "request_id": 2, "core_instance_id": "local-runtime", "capabilities": capabilities, "mission_state": object{"status": "current", "binding": binding}, "observation_validity": object{"flight": "1"}})
	utterance := "Select the next waypoint."
	if scenario == "current" {
		utterance = "Which waypoint are we steering to?"
	} else if scenario == "ambiguous" {
		utterance = "Give me steering to the next waypoint."
	}
	f.provider(pilotFinal("next-waypoint", utterance))
	if event := expectSharedEvent(p, "conversation_event", initial, "2", "transcript"); event["text"] != utterance {
		t.Fatalf("pilot request was not delivered: %v", event)
	}
	if scenario == "ambiguous" {
		finishPilotSpeech(f, p, op, first, "clarify", "Do you want me to select the next waypoint?", true)
		return
	}
	if scenario == "current" {
		proposeDCSTool(f, token, "current", "query_f14_navigation_status", `{}`)
		read := fixtureReadUntil(p, "core_relay_invoke", nil)
		if read["capability_id"] != "query_f14_navigation_status" || read["read_only"] != true {
			t.Fatalf("steering question sent a mutation: %v", read)
		}
		p.send(object{"type": coreRelayResult, "provider_id": read["provider_id"], "publication_id": read["publication_id"], "call_id": read["call_id"], "conversation_id": read["conversation_id"], "result": "executed", "observation_validity": object{"flight": "2"}, "output": object{"data": object{"status": "partial", "data": object{"steering": object{"destination": "WAY PT 1"}}}, "observation": object{"binding": binding, "scopes": object{"flight": "2"}}}})
		item := f.wsCommand("conversation.item.create")["item"].(object)
		if !strings.Contains(item["output"].(string), "WAY PT 1") {
			t.Fatalf("current steering observation missing: %v", item)
		}
		follow := f.wsCommand("response.create")["response"].(object)
		finishPilotSpeech(f, p, op, follow, "current-answer", "We are steering to waypoint one.", true)
		return
	}
	proposeDCSTool(f, token, "steer", "execute_jester", `{"intent":"JESTER.NAV_WPT_NEXT"}`)
	sent := p.read("core_relay_invoke")
	if sent["capability_id"] != "execute_jester" || sent["read_only"] != false {
		t.Fatal(sent)
	}
	p.send(object{"type": coreRelayResult, "provider_id": sent["provider_id"], "publication_id": sent["publication_id"], "call_id": sent["call_id"], "conversation_id": sent["conversation_id"], "result": "executed", "output": object{"outcome": "executed", "executed": true, "trace_id": "test-trace"}})
	f.wsCommand("conversation.item.create")
	follow := f.wsCommand("response.create")["response"].(object)
	entries, ok := follow["tools"].([]any)
	if !ok {
		t.Fatalf("no read continuation: %v", follow)
	}
	found := false
	for _, v := range entries {
		if v.(object)["name"] == "query_f14_navigation_status" {
			found = true
		}
		if v.(object)["name"] == "execute_jester" {
			t.Fatalf("write exposed after action: %v", follow)
		}
	}
	if !found {
		t.Fatalf("steering read missing: %v", follow)
	}
	f.provider(object{"type": "response.created", "response": object{"id": "first-read", "metadata": follow["metadata"]}})
	f.provider(dcsToolTerminal("read", "query_f14_navigation_status", `{}`))
	read := fixtureReadUntil(p, "core_relay_invoke", nil)
	if read["capability_id"] != "query_f14_navigation_status" || read["read_only"] != true {
		t.Fatalf("the post-action read was not sent independently: %v", read)
	}
	p.send(object{"type": coreRelayResult, "provider_id": read["provider_id"], "publication_id": read["publication_id"], "call_id": read["call_id"], "conversation_id": read["conversation_id"], "result": "executed", "output": object{"data": object{"status": "partial", "data": object{"steering": object{"destination": "WAY PT 2"}}}, "observation": object{"binding": binding, "scopes": object{"flight": "1"}}}})
	item := f.wsCommand("conversation.item.create")["item"].(object)
	if !strings.Contains(item["output"].(string), "WAY PT 2") {
		t.Fatalf("steering observation missing: %v", item)
	}
	answer := f.wsCommand("response.create")["response"].(object)
	finishPilotSpeech(f, p, op, answer, "new-steering", "We are steering to waypoint two.", true)
}
