package voice

import (
	"bufio"
	"context"
	"encoding/json"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
)

// Both paths can read the resulting steering state after a requested change.
func TestPilotSteeringReadContinuationAcrossRioPaths(t *testing.T) {
	descriptors := []object{
		{"id": "query_f14_navigation_status", "readOnly": true, "tool": dcsTool("query_f14_navigation_status", "Read steering", object{})},
		{"id": "execute_jester", "readOnly": false, "tool": dcsTool("execute_jester", "Change steering", object{"intent": object{"type": "string"}}, "intent")},
	}
	tools := []object{descriptors[0]["tool"].(object), descriptors[1]["tool"].(object)}
	owned := &dcsTurn{attachment: &integrationDCSConn{ctx: t.Context()}, actions: true}
	fixtureCoreTurn(owned).Catalog.Store(&ownedCoreCatalog{Tools: descriptors})
	fixtureCoreTurn(owned).Baseline.Store(&coreContext{})
	shared := &dcsTurn{relayTools: tools, catalog: &publicationTurn{byName: map[string]*publishedTool{
		"query_f14_navigation_status": {descriptor: descriptors[0]},
		"execute_jester":              {descriptor: descriptors[1]},
	}}}
	for _, scenario := range []struct {
		name string
		turn *dcsTurn
	}{
		{"shared", shared},
		{"supervised", owned},
	} {
		t.Run(scenario.name, func(t *testing.T) {
			first := scenario.turn.availableTools(false, false)
			followup := scenario.turn.availableTools(true, true)
			if len(first) != 2 {
				t.Fatalf("initial catalog lost a steering operation: %v", first)
			}
			if len(followup) != 1 || followup[0]["name"] != "query_f14_navigation_status" {
				t.Fatalf("steering read is unavailable after explicit selection: %v", followup)
			}
		})
	}
}

// A provider continuation proposing a command after a read cannot dispatch
// an unrequested simulator action. An explicit initial action remains valid.
func TestPilotSteeringReadDoesNotAuthorizeMutation(t *testing.T) {
	turn := &dcsTurn{attachment: &integrationDCSConn{}}
	fixtureCoreTurn(turn).Baseline.Store(&coreContext{})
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
	turn := &dcsTurn{attachment: &integrationDCSConn{}}
	fixtureCoreTurn(turn).Baseline.Store(&coreContext{})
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
			line, err := readLine(p.r)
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
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(c *serviceConfig) {
		c.mode = "general"
		c.coreRelayGrant = func(e capabilityEnrollment) (coreRelayGrant, bool) {
			return coreRelayGrant{coreRef: fixtureCoreRef, name: "simulator"}, e.device == ([16]byte{1})
		}
	})
	conn, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	if err := conn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	p.send(object{"type": "hello", "request_id": 1, "version": 3, "optional_features": []string{activityFeature, coreRelayFeature, capabilityFeature, voiceHandoffFeature}})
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

type pilotOwnedListener struct {
	net.Listener
	ctx    context.Context
	client *http.Client
}

func (l pilotOwnedListener) Accept() (net.Conn, error) {
	c, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	ctx, cancel := context.WithCancel(l.ctx)
	return &integrationDCSConn{Conn: c, ctx: ctx, cancel: cancel, token: fixtureToken, client: l.client}, nil
}

func TestPilotSupervisedGenerationReadsAfterSteeringChange(t *testing.T) {
	for _, scenario := range []string{"change", "current", "ambiguous"} {
		t.Run(scenario, func(t *testing.T) { pilotSupervisedSteering(t, scenario) })
	}
}

func pilotSupervisedSteering(t *testing.T, scenario string) {
	snapshot := object{"observation_id": "sample", "binding": object{"core_instance_id": "fixture", "mission_id": "mission", "generation": 1, "player_revision": 1}, "lifecycle": object{"status": "active"}, "sources": []object{}, "observation_validity": object{"flight": "1"}}
	binding := object{"instance": "fixture", "mission": object{"mission": "mission", "generation": 1, "player_revision": 1}}
	var actions atomic.Int32
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/v1/context/snapshot":
			_ = json.NewEncoder(w).Encode(snapshot)
		case "/v1/state":
			_ = json.NewEncoder(w).Encode(object{"context": snapshot})
		case "/v1/stream":
			testContextStream(w, r, snapshot)
		case "/v1/tools":
			_ = json.NewEncoder(w).Encode(object{"binding": binding, "tools": []object{
				{"id": "query_f14_navigation_status", "readOnly": true, "tool": dcsTool("query_f14_navigation_status", "Read steering", object{})},
				{"id": "execute_jester", "readOnly": false, "tool": dcsTool("execute_jester", "Select navigation", object{"intent": object{"type": "string"}}, "intent")},
			}})
		case "/v1/tools/call":
			var request struct {
				Name    string `json:"name"`
				TraceID string `json:"trace_id"`
			}
			if json.NewDecoder(r.Body).Decode(&request) != nil {
				http.Error(w, "bad", 400)
				return
			}
			if request.Name == "execute_jester" {
				actions.Add(1)
				_ = json.NewEncoder(w).Encode(object{"outcome": "executed", "executed": true, "trace_id": request.TraceID})
				return
			}
			destination := "WAY PT 1"
			if actions.Load() != 0 {
				destination = "WAY PT 2"
			}
			_ = json.NewEncoder(w).Encode(object{"data": object{"status": "partial", "data": object{"steering": object{"destination": destination}}}, "observation": object{"binding": snapshot["binding"], "scopes": object{"flight": "1"}}})
		case "/":
			ws, err := websocket.Accept(w, r, nil)
			if err != nil {
				return
			}
			defer ws.CloseNow()
			if _, err = coreRead(r.Context(), ws); err != nil {
				return
			}
			_ = writeJSONMessage(r.Context(), ws, object{"type": "handshake", "version": coreVersion, "role": "core"})
			probe, err := coreRead(r.Context(), ws)
			if err != nil {
				return
			}
			_ = writeJSONMessage(r.Context(), ws, object{"type": "health_ack", "timestamp": probe["timestamp"]})
			_, _ = coreRead(r.Context(), ws)
		default:
			http.NotFound(w, r)
		}
	}))
	defer core.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	lifetime, cancel := context.WithCancel(context.Background())
	defer cancel()
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return pilotOwnedListener{Listener: ln, ctx: lifetime, client: route.client}
	}, nil, func(c *serviceConfig) { c.mode = "dcs"; c.dcs = route })
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	op := p.reply(3)["operation_id"]
	p.read("status")
	f.watch(f.peers)
	create := dcsTestTurn(f, p, op, 4, 1, nil)
	token := create["metadata"].(object)["turn"].(string)
	utterance := "Select the next waypoint."
	if scenario == "current" {
		utterance = "Which waypoint are we steering to?"
	} else if scenario == "ambiguous" {
		utterance = "Give me steering to the next waypoint."
	}
	f.provider(pilotFinal("pilot-1", utterance))
	expectPilotFinal(p, op, utterance)
	if scenario == "ambiguous" {
		finishPilotSpeech(f, p, op, create, "clarify", "Do you want me to select the next waypoint?", false)
		if actions.Load() != 0 {
			t.Fatal("clarification dispatched an action")
		}
		return
	}
	if scenario == "current" {
		proposeDCSTool(f, token, "current", "query_f14_navigation_status", `{}`)
		item := f.wsCommand("conversation.item.create")["item"].(object)
		if !strings.Contains(item["output"].(string), "WAY PT 1") || actions.Load() != 0 {
			t.Fatalf("current steering question mutated the simulator: %v, %d", item, actions.Load())
		}
		follow := f.wsCommand("response.create")["response"].(object)
		finishPilotSpeech(f, p, op, follow, "current-answer", "We are steering to waypoint one.", false)
		return
	}
	proposeDCSTool(f, token, "steer", "execute_jester", `{"intent":"JESTER.NAV_WPT_NEXT"}`)
	p.read("outcome")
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
			t.Fatalf("write exposed: %v", follow)
		}
	}
	if !found {
		t.Fatal(follow)
	}
	f.provider(object{"type": "response.created", "response": object{"id": "first-read", "metadata": follow["metadata"]}})
	f.provider(dcsToolTerminal("read", "query_f14_navigation_status", `{}`))
	item := f.wsCommand("conversation.item.create")["item"].(object)
	if !strings.Contains(item["output"].(string), "WAY PT 2") || actions.Load() != 1 {
		t.Fatalf("missing separate read or mutation duplicated: %v, actions %d", item, actions.Load())
	}
	answer := f.wsCommand("response.create")["response"].(object)
	finishPilotSpeech(f, p, op, answer, "new-steering", "We are steering to waypoint two.", false)
	if actions.Load() != 1 {
		t.Fatal("confirmation repeated the steering mutation")
	}
}

// The simulated Core owns the item. The fixture scripts the provider's
// decision and speech so this does not measure model intent recognition.
func TestPilotNarrationInterruptionPreservesChecklist(t *testing.T) {
	snapshot := object{"observation_id": "sample", "binding": object{"core_instance_id": "fixture", "mission_id": "mission", "generation": 1, "player_revision": 1}, "lifecycle": object{"status": "active"}, "sources": []object{}, "observation_validity": object{"flight": "1"}}
	binding := object{"instance": "fixture", "mission": object{"mission": "mission", "generation": 1, "player_revision": 1}}
	var queries, mutations atomic.Int32
	var advanced atomic.Bool
	var aborted atomic.Bool
	item := func() (string, string) {
		if aborted.Load() {
			return "", ""
		}
		if advanced.Load() {
			return "CHK.LANDING", "Check flaps"
		}
		return "CHK.LANDING", "Gear — DOWN"
	}
	core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/v1/context/snapshot":
			_ = json.NewEncoder(w).Encode(snapshot)
		case "/v1/state":
			_ = json.NewEncoder(w).Encode(object{"context": snapshot})
		case "/v1/stream":
			testContextStream(w, r, snapshot)
		case "/v1/tools":
			_ = json.NewEncoder(w).Encode(object{"binding": binding, "tools": []object{
				{"id": "query_checklist_status", "readOnly": true, "tool": dcsTool("query_checklist_status", "Read current checklist", object{})},
				{"id": "execute_checklist", "readOnly": false, "tool": dcsTool("execute_checklist", "Explicit checklist action", object{"intent": object{"type": "string"}, "action": object{"type": "string"}}, "intent", "action")},
			}})
		case "/v1/tools/call":
			var request struct {
				Name      string `json:"name"`
				TraceID   string `json:"trace_id"`
				Arguments object `json:"arguments"`
			}
			if json.NewDecoder(r.Body).Decode(&request) != nil {
				http.Error(w, "bad", 400)
				return
			}
			if request.Name == "query_checklist_status" {
				queries.Add(1)
				id, current := item()
				json.NewEncoder(w).Encode(object{"data": object{"status": "current", "data": object{"status": "active", "checklist_id": id, "current_step": current}}, "observation": object{"binding": snapshot["binding"], "scopes": object{"flight": "1"}}})
				return
			}
			if request.Name != "execute_checklist" || request.Arguments["action"] != "abort" {
				http.Error(w, "unexpected mutation", 400)
				return
			}
			mutations.Add(1)
			aborted.Store(true)
			_ = json.NewEncoder(w).Encode(object{"outcome": "executed", "executed": true, "trace_id": request.TraceID})
		case "/":
			ws, err := websocket.Accept(w, r, nil)
			if err != nil {
				return
			}
			defer ws.CloseNow()
			if _, err = coreRead(r.Context(), ws); err != nil {
				return
			}
			_ = writeJSONMessage(r.Context(), ws, object{"type": "handshake", "version": coreVersion, "role": "core"})
			probe, err := coreRead(r.Context(), ws)
			if err != nil {
				return
			}
			_ = writeJSONMessage(r.Context(), ws, object{"type": "health_ack", "timestamp": probe["timestamp"]})
			_, _ = coreRead(r.Context(), ws)
		default:
			http.NotFound(w, r)
		}
	}))
	defer core.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(core.URL, "http"), core.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	lifetime, cancel := context.WithCancel(context.Background())
	defer cancel()
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return pilotOwnedListener{Listener: ln, ctx: lifetime, client: route.client}
	}, nil, func(c *serviceConfig) { c.mode = "dcs"; c.dcs = route })
	p := realPeer(t, f.ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	op := p.reply(3)["operation_id"]
	p.read("status")
	f.watch(f.peers)
	first := dcsTestTurn(f, p, op, 4, 1, nil)
	f.provider(responseCreated("r1", first["metadata"].(object)["turn"].(string)))
	f.provider(assistantItem("r1", "assistant-r1"))
	output := sendAnswer(f, p, op, 48, true)
	stopAndStart(p, op, 6, 2, estimatedStop(output, 24))
	p.status(op, false, false)
	edit := assertEdit(f, "conversation.item.truncate", "assistant-r1", 1)
	f.provider(editACK(edit, "pause-ack"))
	p.reply(6)
	p.status(op, true, false)
	pcm := testPCM(31, 23)
	sendInputFrame(p, op, 2, 0, pcm)
	endInput(p, op, 7, 2, len(pcm)/2)
	dcsCommit(f, pcm)
	f.provider(f.committed("pilot-pause"))
	p.reply(7)
	pause := f.wsCommand("response.create")["response"].(object)
	f.provider(pilotFinal("pilot-pause", "Hold the checklist. I want to hear this."))
	expectPilotFinal(p, op, "Hold the checklist. I want to hear this.")
	finishDCSNoTool(f, p, op, pause, "pause-response")
	if id, current := item(); id != "CHK.LANDING" || current != "Gear — DOWN" || mutations.Load() != 0 {
		t.Fatalf("pause changed checklist: %q %q %d", id, current, mutations.Load())
	}
	advanced.Store(true) // Simulate Core advancing from cockpit evidence during the pause.
	resume := dcsTestTurn(f, p, op, 8, 3, nil)
	f.provider(pilotFinal("pilot-3", "Pick up at that item when they are done."))
	expectPilotFinal(p, op, "Pick up at that item when they are done.")
	token := resume["metadata"].(object)["turn"].(string)
	proposeDCSTool(f, token, "resume", "query_checklist_status", "{}")
	result := settleDCSTool(f, p, op, "resume", "Check flaps")
	if result["data"].(object)["current_step"] != "Check flaps" || queries.Load() != 1 {
		t.Fatalf("expected fresh read: %v", result)
	}
	if id, current := item(); id != "CHK.LANDING" || current != "Check flaps" || mutations.Load() != 0 {
		t.Fatalf("resume changed checklist: %q %q %d", id, current, mutations.Load())
	}
	abort := dcsTestTurn(f, p, op, 10, 4, nil, "call-item-resume", "rio_dcs_"+token)
	f.provider(pilotFinal("pilot-4", "Abort the landing checklist."))
	expectPilotFinal(p, op, "Abort the landing checklist.")
	proposeDCSTool(f, abort["metadata"].(object)["turn"].(string), "abort", "execute_checklist", `{"intent":"CHK.LANDING","action":"abort"}`)
	p.read("outcome")
	f.wsCommand("conversation.item.create")
	follow := f.wsCommand("response.create")["response"].(object)
	f.provider(object{"type": "response.created", "response": object{"id": "abort-response", "metadata": follow["metadata"]}})
	f.provider(object{"type": "response.done", "response": object{"id": "abort-response", "status": "completed", "output": []object{}}})
	p.status(op, false, false)
	if id, current := item(); id != "" || current != "" || mutations.Load() != 1 {
		t.Fatalf("abort did not mutate once: %q %q %d", id, current, mutations.Load())
	}
}
