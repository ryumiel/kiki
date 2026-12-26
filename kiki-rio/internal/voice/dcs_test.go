package voice

import (
	"bufio"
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
	"reflect"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
)

const fixtureToken = "kiki-local-simulation-test-token"

func nativeDCSFixture(t *testing.T, binary, scenario string) *moduleHTTP {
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
	child.Env = append(os.Environ(), "RUST_LOG=info", "KIKI_DATA_DIR="+root, "KIKI_LOG_DIR="+filepath.Join(root, "logs"), "KIKI_SESSION_DIR="+filepath.Join(root, "sessions"), "KIKI_IPC_TOKEN="+fixtureToken, "CORE_BIND_ADDR=127.0.0.1", "CORE_WS_PORT="+wsPort, "CORE_HTTP_PORT="+httpPort)
	stderr, err := child.StderrPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := child.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { child.Process.Kill(); child.Wait() })
	route, err := newModuleHTTP("http://"+state, fixtureToken)
	if err != nil {
		t.Fatal(err)
	}
	deadline, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	// The simulation logs readiness after binding both actual listeners.
	// Drain stderr until exit even after startup so the child cannot block.
	ready := make(chan bool, 1)
	go func() {
		scanner := bufio.NewScanner(stderr)
		for scanner.Scan() {
			line := scanner.Text()
			if strings.Contains(line, "SIMULATION ready:") && strings.Contains(line, "control="+wsPort+", state="+httpPort+";") {
				ready <- true
				_, _ = io.Copy(io.Discard, stderr)
				return
			}
		}
		ready <- false
	}()
	if !awaitTestValue(t, deadline, ready) {
		t.Fatal("native fixture exited before publishing readiness")
	}
	if _, err := route.readContext(deadline); err != nil {
		t.Fatalf("native fixture did not expose authenticated state: %v", err)
	}
	return route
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
	// General can add a response-only storage notice without installing
	// a DCS session. Preserve exact equality for every installed definition.
	if installed == nil && response["instructions"] == memoryUnavailable {
		return response
	}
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
		if next["type"] == "conversation.item.create" {
			item := next["item"].(object)
			if item["type"] != "message" || item["role"] != "system" {
				f.t.Fatalf("unexpected conversation context event: %v", next)
			}
			next = <-f.commands
		}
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
			checkNativeRelay(t, core, scenario.action, scenario.reason)
		})
	}
}

func TestDCSCallIsolation(t *testing.T) {
	f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) { c.mode = "general" })
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	response := dcsTestTurn(f, p, op, 4, 1, nil)
	if tools, ok := response["tools"].([]any); ok && len(withoutRealTimerTools(tools)) != 0 {
		t.Fatal("General advertised DCS tools")
	}
	proposeDCSTool(f, response["metadata"].(object)["turn"].(string), "injected", "execute_comm", `{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}`)
	p.status(nil, false, false)
}

func TestDCSMixedToolResponse(t *testing.T) {
	for _, scenario := range []string{"audio_first", "call_first_late_audio_close", "retired_before_drain", "multiple_calls", "incomplete_call", "unpublished", "duplicate_item", "wrong_audio_part"} {
		t.Run(scenario, func(t *testing.T) {
			const name = "execute_jester"
			const response = "first-mixed"
			tool := dcsTool(name, "Select navigation", object{"intent": object{"type": "string"}}, "intent")
			f, p, initial, op, _, token := startSharedQueryTurn(t, object{
				"type": coreRelayPublish, "request_id": 2, "source_instance_id": "simulator",
				"context": object{}, "availability": "available", "transition_revision": "1",
				"context_scope_id": "flight", "observation_revision": "1", "observation_validity": object{},
				"capabilities": []object{{"id": name, "readOnly": false, "tool": tool}},
			})
			f.provider(responseCreated(response, token))
			f.provider(responsePCM(response, testPCM(6, 9)))
			p.status(op, false, true)
			output := p.read("output_audio")
			mixed := dcsToolTerminal("mixed", name, `{"intent":"JESTER.NAV_WPT_NEXT"}`)
			terminal := mixed["response"].(object)
			call := terminal["output"].([]object)[0]
			audio := responseTerminal(response)["response"].(object)["output"].([]object)[0]
			audio["content"].([]object)[0]["transcript"] = "One moment."
			parts := []object{call, audio}
			invalid := true
			switch scenario {
			case "audio_first", "retired_before_drain":
				parts = []object{audio, call}
				invalid = false
			case "call_first_late_audio_close":
				invalid = false
			case "multiple_calls":
				parts = append(parts, dcsToolTerminal("second", name, `{}`)["response"].(object)["output"].([]object)[0])
			case "incomplete_call":
				call["status"] = "incomplete"
			case "unpublished":
				call["name"] = "unknown"
			case "duplicate_item":
				call["id"] = audio["id"]
			case "wrong_audio_part":
				audio["id"] = "another-item"
			}
			terminal["output"] = parts
			if !invalid && scenario != "call_first_late_audio_close" {
				f.provider(responsePartDone(response))
			}
			f.provider(mixed)
			if invalid {
				if abort := p.read("output_abort"); abort["reason"] != "provider_lost" {
					t.Fatal(abort)
				}
				if status := p.read("status"); status["operation_id"] != nil || status["reason"] != "provider_lost" {
					t.Fatal(status)
				}
				f.noCreate()
				return
			}
			f.provider(mixed)
			if scenario == "call_first_late_audio_close" {
				f.provider(responsePartDone(response))
			}
			if done := p.read("output_done"); done["output_id"] != output["output_id"] || done["final_samples"] != float64(6) {
				t.Fatal(done)
			}
			if event := expectSharedEvent(p, "conversation_event", initial, "2", "transcript"); event["text"] != "One moment." {
				t.Fatal(event)
			}
			// A second invocation or a premature dispatch would precede the
			// heartbeat on the same ordered Voice connection.
			f.wsBarrier()
			heartbeat(p)
			if scenario == "retired_before_drain" {
				p.send(object{"type": "end", "request_id": 8, "operation_id": op})
				p.reply(8)
				p.status(nil, false, false)
				expectSharedEvent(p, "conversation_event", initial, "3", "state")
				heartbeat(p)
				f.noCreate()
				return
			}
			p.send(object{"type": "playback", "operation_id": op, "output_id": output["output_id"], "played_samples": 6, "state": "complete"})
			invoke := p.read("core_relay_invoke")
			if invoke["capability_id"] != name || invoke["read_only"] != false || invoke["arguments"].(object)["intent"] != "JESTER.NAV_WPT_NEXT" {
				t.Fatal(invoke)
			}
			p.status(op, false, false)
			heartbeat(p)
			p.send(object{"type": coreRelayResult, "provider_id": invoke["provider_id"], "publication_id": invoke["publication_id"], "conversation_id": invoke["conversation_id"], "call_id": invoke["call_id"], "result": "executed", "output": object{"outcome": "executed", "trace_id": "mixed-trace"}})
			item := f.wsCommand("conversation.item.create")["item"].(object)
			var result object
			if item["call_id"] != "call-mixed" || json.Unmarshal([]byte(item["output"].(string)), &result) != nil || result["trace_id"] != "mixed-trace" {
				t.Fatal(item)
			}
			f.wsCommand("response.create")
		})
	}
}

func checkNativeRelay(t *testing.T, core *moduleHTTP, want, reason string) {
	var catalog ownedCoreCatalog
	if err := core.readJSON(t.Context(), "/v1/tools", nil, 128<<10, &catalog); err != nil {
		t.Fatal(err)
	}
	snapshot, err := core.readContext(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	f, p, _, _, _, token := startSharedQueryTurn(t, object{"type": coreRelayPublish, "request_id": 2, "source_instance_id": snapshot.Binding.Instance, "context": object{}, "capabilities": catalog.Tools, "availability": "available", "transition_revision": "1", "context_scope_id": "context-1", "observation_revision": "1", "observation_validity": snapshot.ObservationValidity})
	const args = `{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}`
	proposeDCSTool(f, token, "native", "execute_comm", args)
	f.provider(dcsToolTerminal("native", "execute_comm", args))
	call := p.read("core_relay_invoke")
	if call["capability_id"] != "execute_comm" || call["read_only"] != false {
		t.Fatal(call)
	}
	module := &moduleFixture{route: core, ctx: t.Context(), authority: t.Context(), actions: true}
	module.core.Catalog.Store(&catalog)
	result := module.callCoreTool(t.Context(), t.Context(), calls.Call{Name: "execute_comm"}, call["arguments"].(object), snapshot, nil)
	trace, _ := result["trace_id"].(string)
	if result["outcome"] != want || trace == "" || reason != "" && result["blocked_reason"] != reason {
		t.Fatal(result)
	}
	p.send(object{"type": coreRelayResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"], "conversation_id": call["conversation_id"], "call_id": call["call_id"], "result": "executed", "output": result})
	item := f.wsCommand("conversation.item.create")["item"].(object)
	var delivered object
	if item["call_id"] != "call-native" || json.Unmarshal([]byte(item["output"].(string)), &delivered) != nil || delivered["outcome"] != want || delivered["trace_id"] != trace || reason != "" && delivered["reason"] != reason {
		t.Fatal(item)
	}
	follow := f.wsCommand("response.create")["response"].(object)
	f.provider(object{"type": "response.created", "response": object{"id": "first-flight", "metadata": follow["metadata"]}})
	f.provider(dcsToolTerminal("flight", "query_flight_state", `{}`))
	read := fixtureReadUntil(p, "core_relay_invoke", nil)
	if read["capability_id"] != "query_flight_state" || read["read_only"] != true || read["publication_id"] != call["publication_id"] {
		t.Fatal(read)
	}
	var output object
	request := object{"name": read["capability_id"], "binding": catalog.Binding, "arguments": read["arguments"], "include_observation": true}
	if err := core.readJSON(t.Context(), "/v1/tools/call", request, 128<<10, &output); err != nil {
		t.Fatal(err)
	}
	p.send(object{"type": coreRelayResult, "provider_id": read["provider_id"], "publication_id": read["publication_id"], "conversation_id": read["conversation_id"], "call_id": read["call_id"], "result": "executed", "output": output})
	item = f.wsCommand("conversation.item.create")["item"].(object)
	var reading object
	if item["call_id"] != "call-flight" || json.Unmarshal([]byte(item["output"].(string)), &reading) != nil || output["data"] == nil || !reflect.DeepEqual(reading["data"], output["data"]) {
		t.Fatal(item, output)
	}
}

func TestDCSAlreadySentSettlesAfterTurnRetirement(t *testing.T) {
	for _, revoke := range []bool{false, true} {
		gotRequest := make(chan struct{})
		release := make(chan struct{})
		var writes atomic.Int32
		core := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if r.URL.Path != "/v1/tools/call" || r.Method != http.MethodPost {
				t.Errorf("unexpected Core request: %s %s", r.Method, r.URL.Path)
				return
			}
			var request object
			if err := json.NewDecoder(r.Body).Decode(&request); err != nil {
				t.Error(err)
				return
			}
			if writes.Add(1) == 1 {
				close(gotRequest)
			}
			<-release
			json.NewEncoder(w).Encode(object{"outcome": "executed", "executed": true, "trace_id": request["trace_id"]})
		}))
		t.Cleanup(core.Close)
		route, err := newModuleHTTP(core.URL, fixtureToken)
		if err != nil {
			t.Fatal(err)
		}
		seat, revokeSeat := context.WithCancel(context.Background())
		ctx, retire := context.WithCancel(context.Background())
		turn := &moduleFixture{route: route, authority: seat, actions: true, ctx: ctx}
		turn.core.Catalog.Store(&ownedCoreCatalog{Binding: object{"instance": "fixture"}, Tools: []object{{"id": "execute_comm", "readOnly": false}}})
		result := make(chan object, 1)
		go func() {
			result <- turn.callCoreTool(ctx, context.Background(), calls.Call{Name: "execute_comm"}, object{"intent": "COMMS.GROUND_POWER_ON"}, coreContext{}, nil)
		}()
		select {
		case <-gotRequest:
		case <-time.After(3 * time.Second):
			close(release)
			revokeSeat()
			retire()
			t.Fatal("Core did not receive the request")
		}
		retire()
		want := "executed"
		if revoke {
			revokeSeat()
			want = "unknown"
			select {
			case got := <-result:
				if got["outcome"] != want || writes.Load() != 1 {
					t.Errorf("retired attachment: %v, writes %d", got, writes.Load())
				}
			case <-time.After(3 * time.Second):
				t.Error("revocation did not cancel the pending response")
			}
			close(release)
		} else {
			close(release)
			select {
			case got := <-result:
				if got["outcome"] != want || writes.Load() != 1 {
					t.Errorf("retired turn: %v, writes %d", got, writes.Load())
				}
			case <-time.After(3 * time.Second):
				t.Error("settlement did not complete")
			}
			revokeSeat()
		}
	}
}
