package voice

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

const fixtureToken = "kiki-local-simulation-test-token"

func nativeDCSFixture(t *testing.T, binary, scenario string) *DCSRoute {
	t.Helper()
	a, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	b, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		a.Close()
		t.Fatal(err)
	}
	control, state := a.Addr().String(), b.Addr().String()
	_, wsPort, _ := net.SplitHostPort(control)
	_, httpPort, _ := net.SplitHostPort(state)
	a.Close()
	b.Close()

	child := exec.Command(binary, "--simulate", scenario)
	root := t.TempDir()
	child.Env = append(os.Environ(), "KIKI_DATA_DIR="+root, "KIKI_LOG_DIR="+filepath.Join(root, "logs"), "KIKI_SESSION_DIR="+filepath.Join(root, "sessions"), "KIKI_IPC_TOKEN="+fixtureToken, "CORE_BIND_ADDR=127.0.0.1", "CORE_WS_PORT="+wsPort, "CORE_HTTP_PORT="+httpPort)
	if err := child.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { child.Process.Kill(); child.Wait() })
	route, err := NewDCSRoute("ws://"+control, "http://"+state, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	deadline, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	for deadline.Err() == nil {
		if _, err := route.readState(deadline); err == nil {
			return route
		}
		time.Sleep(20 * time.Millisecond)
	}
	t.Fatal("native fixture did not expose authenticated state")
	return nil
}

func dcsTestTurn(f *realtimeFixture, p peer, op any, request, utterance int, routing object, deleted ...string) object {
	f.t.Helper()
	start := object{"type": "utterance_start", "request_id": request, "operation_id": op, "utterance_id": utterance,
		"interruption": object{"kind": "none"}}
	if routing != nil {
		start["context"] = routing
	}
	p.send(start)
	p.reply(request)
	p.status(op, true, false)
	pcm := testPCM(8, 13)
	sendInputFrame(p, op, utterance, 0, pcm)
	endInput(p, op, request+1, utterance, len(pcm)/2)
	installed := dcsCommit(f, pcm, deleted...)
	f.provider(f.committed("pilot-" + string(rune('0'+utterance))))
	p.reply(request + 1)
	response := f.wsCommand("response.create")["response"].(object)
	if instructions := response["instructions"]; instructions != nil && installed != instructions {
		f.t.Fatalf("provider commit did not observe the same instructions first: %v / %v", installed, instructions)
	}
	return response
}

func dcsCommit(f *realtimeFixture, pcm []byte, deleted ...string) any {
	f.t.Helper()
	f.wsCommand("input_audio_buffer.append")
	for _, item := range deleted {
		deletion := f.wsCommand("conversation.item.delete")
		if deletion["item_id"] != item {
			f.t.Fatalf("removed unexpected item: %v", deletion)
		}
		f.provider(object{"type": "conversation.item.deleted", "item_id": item})
	}
	var installed any
	select {
	case next := <-f.commands:
		if next["type"] == "session.update" {
			installed = next["session"].(object)["instructions"]
			next = f.wsCommand("input_audio_buffer.commit")
		}
		if next["type"] != "input_audio_buffer.commit" || !bytes.Equal(next["captured_pcm"].([]byte), pcm) {
			f.t.Fatalf("unexpected provider commit: %v", next)
		}
	case <-f.ctx.Done():
		f.t.Fatal("provider did not commit")
	}
	return installed
}

func proposeDCSTool(f *realtimeFixture, token, id, tool, args string) {
	f.provider(responseCreated("first-"+id, token))
	f.provider(dcsToolTerminal(id, tool, args))
}

func dcsToolTerminal(id, tool, args string) object {
	return object{"type": "response.done", "response": object{
		"id": "first-" + id, "status": "completed", "output": []object{{
			"type": "function_call", "status": "completed", "id": "call-item-" + id,
			"call_id": "call-" + id, "name": tool, "arguments": args,
		}},
	}}
}

func settleDCSTool(f *realtimeFixture, p peer, op any, id, speech string) object {
	f.t.Helper()
	item := f.wsCommand("conversation.item.create")["item"].(object)
	if item["type"] != "function_call_output" || item["call_id"] != "call-"+id {
		f.t.Fatalf("unexpected tool result item: %v", item)
	}
	var result object
	if err := json.Unmarshal([]byte(item["output"].(string)), &result); err != nil {
		f.t.Fatal(err)
	}
	next := f.wsCommand("response.create")["response"].(object)
	if next["tool_choice"] != "none" {
		f.t.Fatalf("continuation may propose another command: %v", next)
	}
	speechID := "voice-" + id
	f.provider(object{"type": "response.created", "response": object{"id": speechID, "metadata": next["metadata"]}})
	f.provider(responsePCM(speechID, testPCM(4, 3)))
	p.status(op, false, true)
	output := p.read("output_audio")
	f.provider(responsePartDone(speechID))
	f.provider(object{"type": "response.done", "response": object{"id": speechID, "status": "completed", "output": []object{{
		"id": "assistant-" + speechID, "type": "message", "role": "assistant", "status": "completed",
		"content": []object{{"type": "output_audio", "transcript": speech}},
	}}}})
	if transcript := p.read("transcript"); transcript["text"] != speech {
		f.t.Fatalf("unexpected transcript: %v", transcript)
	}
	p.read("output_done")
	p.send(object{"type": "playback", "state": "complete", "operation_id": op, "output_id": output["output_id"], "played_samples": 4})
	p.status(op, false, false)
	return result
}

func TestDCSNativeFixture(t *testing.T) {
	binary := os.Getenv("KIKI_RIO_TEST_CORE")
	if binary == "" {
		t.Skip("set KIKI_RIO_TEST_CORE to the built kiki-headless simulation executable")
	}
	for _, scenario := range []struct{ name, action, reason string }{
		{"ready", "executed", ""}, {"stale", "blocked", "RECIPIENT_NOT_AVAILABLE"},
		{"unavailable", "blocked", "RECIPIENT_NOT_AVAILABLE"}, {"rejected", "blocked", "RADIO_NOT_TUNED"},
	} {
		t.Run(scenario.name, func(t *testing.T) {
			core := nativeDCSFixture(t, binary, scenario.name)
			f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) {
				c.mode, c.dcs = "dcs", core
				permitFixtureDCSActions(c)
			})
			p := realPeer(t, f.ln)
			readyPeer(p, nil)
			p.send(object{"type": "start", "request_id": 3, "prompts": object{
				"user_profile": "Synthetic DCS profile", "ai_persona": "Synthetic DCS persona",
			}})
			op := p.reply(3)["operation_id"]
			if status := p.read("status"); status["core"] != "ready" || status["mode"] != "dcs" {
				t.Fatalf("Core did not become ready at Start: %v", status)
			}
			f.watch(f.peers)
			route := object{"ptt_channel": object{"channel": "TX2", "radio_name": "SIMULATED UHF", "frequency_mhz": 265, "recipient": "UnverifiedReceiver", "recipient_type": "Radio", "recipient_category": "Tanker"}}

			create := dcsTestTurn(f, p, op, 4, 1, route)
			instructions := create["instructions"].(string)
			if !strings.Contains(instructions, "Synthetic DCS profile") ||
				!strings.Contains(instructions, "Synthetic DCS persona") {
				t.Fatal("DCS preferences missing from provider instructions")
			}
			if strings.Contains(instructions, "UnverifiedReceiver") {
				t.Fatal("client recipient hint reached an action-capable provider turn")
			}
			token := create["metadata"].(object)["turn"].(string)
			queryName := "query_flight_state"
			if scenario.name == "unavailable" {
				queryName = "query_mission"
			}
			speech := "The fixture supplied a current tuned radio."
			if scenario.name == "stale" || scenario.name == "unavailable" {
				speech = "The requested observation is unavailable."
			}
			proposeDCSTool(f, token, "one", queryName, `{}`)
			f.provider(dcsToolTerminal("one", queryName, `{}`))
			f.provider(object{"type": "error", "error": object{"event_id": "rio-" + token}})
			observation := settleDCSTool(f, p, op, "one", speech)
			if scenario.name == "stale" || scenario.name == "unavailable" {
				if observation["outcome"] != "unavailable" || observation["readings"] != nil {
					t.Fatal(observation)
				}
			} else {
				readings, _ := observation["readings"].(object)
				radios, _ := readings["radios"].([]any)
				want := float64(265)
				if scenario.name == "rejected" {
					want = 251
				}
				if len(radios) != 1 || radios[0].(object)["frequency_mhz"] != want {
					t.Fatal(observation)
				}
			}

			create = dcsTestTurn(f, p, op, 6, 2, route, "call-item-one", "rio_dcs_"+token)
			commandToken := create["metadata"].(object)["turn"].(string)
			const proposal = `{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}`
			proposeDCSTool(f, commandToken, "two", "execute_comm", proposal)
			f.provider(dcsToolTerminal("two", "execute_comm", proposal))
			outcome := p.read("outcome")["record"].(object)
			execution := settleDCSTool(f, p, op, "two", "I received the Core result.")
			if execution["outcome"] != scenario.action || execution["trace_id"] == "" ||
				execution["trace_id"] != outcome["trace_id"] || outcome["operation_id"] != op {
				t.Fatalf("uncorrelated action: %v, %v", execution, outcome)
			}
			if scenario.reason != "" && (execution["reason"] != scenario.reason || outcome["result"] != "rejected") {
				t.Fatalf("lost owner rejection: %v, %v", execution, outcome)
			}

			create = dcsTestTurn(f, p, op, 8, 3, nil)
			if strings.Contains(create["instructions"].(string), "UnverifiedReceiver") {
				t.Fatal("routing leaked into the next turn")
			}
			proposeDCSTool(f, create["metadata"].(object)["turn"].(string), "three", "execute_comm", `{"intent":"COMMS.TANKER_REQUEST_REFUEL"}`)
			relative := p.read("outcome")["record"].(object)
			if result := settleDCSTool(f, p, op, "three", "Core could not confirm a recipient on the active radio."); result["trace_id"] != relative["trace_id"] ||
				result["reason"] != "FREQ_NO_RECIPIENT" || relative["result"] != "rejected" {
				t.Fatalf("relative command did not use Core's active-radio resolution: %v, %v", result, relative)
			}
			p.send(object{"type": "end", "request_id": 10, "operation_id": op})
			p.reply(10)
			p.status(nil, false, false)
			p.send(object{"type": "outcomes", "request_id": 11, "operation_id": op})
			snapshot := p.read("outcomes_snapshot")
			records := snapshot["records"].([]any)
			if snapshot["retention"] != "retained" || len(records) != 2 || records[0].(object)["trace_id"] != outcome["trace_id"] ||
				records[1].(object)["trace_id"] != relative["trace_id"] {
				t.Fatalf("outcome missing after End: %v", snapshot)
			}
		})
	}
}

func TestDCSCallIsolation(t *testing.T) {
	var touches atomic.Int32
	httpServer := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		touches.Add(1)
		http.Error(w, "unexpected Core request", 500)
	}))
	defer httpServer.Close()
	core, err := NewDCSRoute("ws"+strings.TrimPrefix(httpServer.URL, "http"), httpServer.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	for _, mode := range []string{"general", "training"} {
		t.Run(mode, func(t *testing.T) {
			f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) {
				c.mode, c.dcs = mode, core
				if mode == "training" {
					c.openRole = func(context.Context) (trainingRoleVoice, error) {
						return &closingTrainingRole{closed: make(chan struct{})}, nil
					}
				}
			})
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			response := dcsTestTurn(f, p, op, 4, 1, nil)
			if response["tools"] != nil {
				t.Fatalf("%s advertised DCS tools", mode)
			}
			proposeDCSTool(f, response["metadata"].(object)["turn"].(string), "injected", "execute_comm", `{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}`)
			p.status(nil, false, false)
			if touches.Load() != 0 {
				t.Fatal("isolated mode reached Core")
			}
		})
	}
}

func TestDCSUnknownIsNotRetried(t *testing.T) {
	var writes atomic.Int32
	const mission = "offline-fixture-mission"
	state := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		io.WriteString(w, `{"context":{"binding":{"core_instance_id":"fixture","mission_id":"offline-fixture-mission","generation":1,"player_revision":1},"lifecycle":{"status":"active"}}}`)
	}))
	defer state.Close()
	control := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
		ws, err := websocket.Accept(w, req, nil)
		if err != nil {
			return
		}
		defer ws.CloseNow()
		ctx, stop := context.WithTimeout(req.Context(), time.Second)
		defer stop()
		hello, err := coreRead(ctx, ws)
		if err != nil || hello["auth_token"] != fixtureToken {
			return
		}
		writeJSONMessage(ctx, ws, object{"type": "handshake", "version": coreVersion, "role": "core"})
		probe, err := coreRead(ctx, ws)
		if err != nil {
			return
		}
		writeJSONMessage(ctx, ws, object{"type": "health_ack", "timestamp": probe["timestamp"]})
		request, err := coreRead(ctx, ws)
		if err == nil && request["type"] == "tool_request" {
			writes.Add(1)
		}
		// The owner read the request, but the transport drops the response.
	}))
	defer control.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(control.URL, "http"), state.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), time.Second)
	defer cancel()
	ref := mission
	binding := coreBinding{Instance: "fixture", Mission: &ref, Sequence: 1, Revision: 1}
	result := route.execute(ctx, ctx, binding, "COMMS.TANKER_REQUEST_REFUEL", object{"recipient": "Texaco", "input": "radio"}, &providerDispatch{}, nil)
	if result["outcome"] != "unknown" || result["trace_id"] == nil || writes.Load() != 1 {
		t.Fatalf("uncertain command was mishandled: result %v, writes %d", result, writes.Load())
	}
}

func TestDCSWithdrawnObservationSuppressesSpeech(t *testing.T) {
	var withdrawn atomic.Bool
	coreHTTP := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		source := object{"source_id": "vaicom_state", "connected": !withdrawn.Load(), "stale": withdrawn.Load()}
		baseline := object{"observation_id": "fixture:1", "binding": object{
			"core_instance_id": "fixture", "mission_id": "synthetic", "generation": 1, "player_revision": 1,
		}, "lifecycle": object{"status": "active"}, "sources": []object{source}}
		switch r.URL.Path {
		case "/v1/state":
			json.NewEncoder(w).Encode(object{"context": baseline, "comms": object{
				"radios": []object{{"name": "UHF", "frequency_mhz": 265}},
			}})
		case "/v1/context/snapshot":
			json.NewEncoder(w).Encode(baseline)
		case "/v1/stream":
			testContextStream(w, r, baseline)
		default:
			http.NotFound(w, r)
		}
	}))
	t.Cleanup(coreHTTP.Close)
	core, err := NewDCSRoute("ws"+strings.TrimPrefix(coreHTTP.URL, "http"), coreHTTP.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) { c.mode, c.dcs = "dcs", core })
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	create := dcsTestTurn(f, p, op, 4, 1, nil)
	proposeDCSTool(f, create["metadata"].(object)["turn"].(string), "withdrawn", "query_flight_state", `{}`)
	item := f.wsCommand("conversation.item.create")["item"].(object)
	if !strings.Contains(item["output"].(string), "265") {
		t.Fatal(item)
	}
	followup := f.wsCommand("response.create")["response"].(object)
	f.provider(object{"type": "response.created", "response": object{"id": "withdrawn-voice", "metadata": followup["metadata"]}})
	f.provider(responsePCM("withdrawn-voice", testPCM(4, 2)))
	p.status(op, false, true)
	first := p.read("output_audio")
	withdrawn.Store(true)
	f.provider(responsePCM("withdrawn-voice", testPCM(4, 2)))
	if abort := p.read("output_abort"); abort["reason"] != "context_changed" || abort["output_id"] != first["output_id"] {
		t.Fatalf("withdrawn observation was not retired: %v", abort)
	}
	status := p.read("status")
	if status["reason"] != "context_changed" || status["output_active"] != false || status["operation_id"] != op {
		t.Fatalf("withdrawn observation reached the client: %v", status)
	}
	p.send(object{"type": "playback", "state": "playing", "operation_id": op, "output_id": first["output_id"], "played_samples": 4})
	heartbeat(p)
}

func TestDCSAlreadySentSettlesAfterTurnRetirement(t *testing.T) {
	t.Run("legacy turn", func(t *testing.T) { testDCSAlreadySentRetirement(t, false) })
	t.Run("owned attachment", func(t *testing.T) { testDCSAlreadySentRetirement(t, true) })
}

func testDCSAlreadySentRetirement(t *testing.T, owned bool) {
	var writes atomic.Int32
	gotRequest := make(chan struct{})
	allowResult := make(chan struct{})
	token := fixtureToken
	if owned {
		token = dcsAttachmentPrefix + strings.Repeat("1", 32)
	}
	state := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		io.WriteString(w, `{"context":{"binding":{"core_instance_id":"fixture","mission_id":"retired","generation":1,"player_revision":1},"lifecycle":{"status":"active"}}}`)
	}))
	defer state.Close()
	control := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
		ws, err := websocket.Accept(w, req, nil)
		if err != nil {
			return
		}
		defer ws.CloseNow()
		ctx, stop := context.WithTimeout(req.Context(), time.Second)
		defer stop()
		if hello, err := coreRead(ctx, ws); err != nil || hello["auth_token"] != token {
			return
		}
		writeJSONMessage(ctx, ws, object{"type": "handshake", "version": coreVersion, "role": "core"})
		probe, err := coreRead(ctx, ws)
		if err != nil {
			return
		}
		writeJSONMessage(ctx, ws, object{"type": "health_ack", "timestamp": probe["timestamp"]})
		request, err := coreRead(ctx, ws)
		if err != nil || request["type"] != "tool_request" {
			return
		}
		if writes.Add(1) == 1 {
			close(gotRequest)
		}
		select {
		case <-ctx.Done():
			return
		case <-allowResult:
		}
		trace := request["payload"].(object)["trace_id"]
		writeJSONMessage(ctx, ws, object{"type": "tool_response", "payload": object{"version": coreVersion, "trace_id": "wrong", "outcome": "blocked", "executed": false}})
		writeJSONMessage(ctx, ws, object{"type": "tool_response", "payload": object{"version": coreVersion, "trace_id": trace, "outcome": "executed", "executed": true}})
	}))
	defer control.Close()
	route, err := NewDCSRoute("ws"+strings.TrimPrefix(control.URL, "http"), state.URL, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	session, cancel := context.WithTimeout(context.Background(), time.Second)
	defer cancel()
	turn, retire := context.WithCancel(session)
	defer retire()
	var attachment *integrationDCSConn
	if owned {
		lifetime, revoke := context.WithCancel(session)
		defer revoke()
		attachment = &integrationDCSConn{token: token, client: route.client, ctx: lifetime, cancel: revoke}
	}
	dispatch := &providerDispatch{}
	results := make(chan object, 1)
	go func() {
		mission := "retired"
		binding := coreBinding{Instance: "fixture", Mission: &mission, Sequence: 1, Revision: 1}
		// Keep the finite per-request deadline separate from the service's lifetime.
		action, stop := context.WithTimeout(turn, time.Second)
		defer stop()
		results <- route.execute(action, session, binding, "COMMS.TANKER_REQUEST_REFUEL", object{"recipient": "Texaco"}, dispatch, attachment)
	}()
	select {
	case <-gotRequest:
	case <-session.Done():
		t.Fatal("fixture never saw the initial command")
	}
	if dispatch.cancel() {
		t.Fatal("the already-sent command was retired as unsent")
	}
	retire()
	want := "executed"
	if owned {
		attachment.cancel()
		want = "unknown"
	}
	close(allowResult)
	select {
	case result := <-results:
		if result["outcome"] != want || result["trace_id"] == "wrong" || writes.Load() != 1 {
			t.Fatalf("could not settle original command: %v, writes %d", result, writes.Load())
		}
	case <-session.Done():
		t.Fatal("already-sent command did not settle after retirement")
	}
}

func testContextStream(w http.ResponseWriter, r *http.Request, snapshot object) {
	w.Header().Set("Content-Type", "text/event-stream")
	writeTestContextEvent(w, snapshot, 0)
	<-r.Context().Done()
}

func writeTestContextEvent(w http.ResponseWriter, snapshot object, sequence int) {
	raw, _ := json.Marshal(object{"type": "event", "payload": object{
		"kind": "context_event", "version": 1,
		"core_instance_id": snapshot["binding"].(object)["core_instance_id"],
		"event_sequence":   sequence, "event": object{"kind": "snapshot", "snapshot": snapshot},
	}})
	io.WriteString(w, "data: "+string(raw)+"\n\n")
	w.(http.Flusher).Flush()
}

// Synthetic, out-of-band identity for the offline fixture. No production
// listener uses this attestation or derives it from address or hello.
func permitFixtureDCSActions(c *serviceConfig) {
	c.authorizeDCSActions = func(net.Conn) bool { return true }
}
