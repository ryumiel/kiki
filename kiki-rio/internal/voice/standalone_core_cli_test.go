package voice

import (
	"bufio"
	"context"
	"encoding/json"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strconv"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

func TestStandaloneCoreThroughCLI(t *testing.T) {
	if os.Getenv("KIKI_TEST_STANDALONE_CORE_CLI") != "1" {
		t.Skip("set KIKI_TEST_STANDALONE_CORE_CLI=1 to build and exercise the CLI with a loopback provider fixture")
	}
	ctx, cancel := context.WithTimeout(t.Context(), 90*time.Second)
	defer cancel()
	provider, connections := standaloneCoreProvider(t)
	binary := buildStandaloneCoreFixture(t, ctx, provider.URL)
	core := startStandaloneCoreFixture(t)
	address := launchStandaloneCoreFixture(t, ctx, binary, core.server.URL)
	connect := func() peer {
		t.Helper()
		conn, err := net.DialTimeout("tcp", address, time.Second)
		if err != nil {
			t.Fatal(err)
		}
		p := connectedPeer(t, conn)
		_ = conn.SetDeadline(time.Now().Add(8 * time.Second))
		readyPeer(p, nil)
		return p
	}
	turn := func(f *realtimeFixture, p peer, op any, request, utterance int, tool, arguments string, allowEffect bool) {
		t.Helper()
		suffix := strconv.Itoa(utterance)
		response, callID := "fixture-response-"+suffix, "fixture-call-"+suffix
		sendTurn(p, op, request, utterance, testPCM(8, 13))
		f.wsCommand("input_audio_buffer.append")
		cfg := coreFixtureTurnUpdate(f, utterance > 1)
		offered := map[string]bool{}
		for _, tool := range cfg["tools"].([]any) {
			offered[tool.(object)["name"].(string)] = true
		}
		if !offered["fixture_read"] || offered["fixture_write"] != allowEffect {
			t.Fatalf("unexpected Core tool admission: %v", offered)
		}
		f.wsCommand("input_audio_buffer.commit")
		f.provider(f.committed("fixture-input-" + suffix))
		p.reply(request + 1)
		f.provider(object{"type": "response.created", "response": object{"id": response}})
		f.provider(object{"type": "response.function_call_arguments.done", "call_id": callID,
			"name": tool, "arguments": arguments})
		f.provider(object{"type": "response.done", "response_id": response, "response": object{
			"status": "completed", "output": []object{{"type": "function_call", "id": "fixture-tool-" + suffix, "call_id": callID}},
		}})
	}
	run := func(p peer, tool, arguments string, allowEffect bool) (*realtimeFixture, any, coreFixtureStream) {
		t.Helper()
		p.send(object{"type": "start", "request_id": 50})
		op := p.reply(50)["operation_id"]
		if op == nil {
			t.Fatal("no operation after Start")
		}
		p.status(op, false, false)
		turnCtx, stop := context.WithTimeout(ctx, 8*time.Second)
		t.Cleanup(stop)
		f := &realtimeFixture{t: t, ctx: turnCtx, commands: make(chan object, 32)}
		f.watch(connections)
		stream := core.nextStream(t, turnCtx, core.instance.Load().(string))
		turn(f, p, op, 51, 1, tool, arguments, allowEffect)
		return f, op, stream
	}
	result := func(f *realtimeFixture, utterance int) object {
		t.Helper()
		f.wsCommand("session.update")
		item := f.wsCommand("conversation.item.create")["item"].(object)
		if item["type"] != "function_call_output" || item["call_id"] != "fixture-call-"+strconv.Itoa(utterance) {
			t.Fatalf("result did not match call: %v", item)
		}
		var output object
		if err := json.Unmarshal([]byte(item["output"].(string)), &output); err != nil {
			t.Fatal(err)
		}
		f.wsCommand("response.create")
		return output
	}

	p := connect()
	p.send(object{"type": "manual_core_auth_begin", "request_id": 40})
	p.read("manual_core_auth_challenge")
	p.send(object{"type": "manual_core_auth_prove", "request_id": 41, "proof": strings.Repeat("0", 64)})
	if reply := p.read("reply"); reply["request_id"] != float64(41) || reply["result"] != "invalid" || reply["reason"] != "manual_auth_failed" {
		t.Fatalf("wrong proof was not rejected: %v", reply)
	}
	f, op, _ := run(p, "fixture_read", "{}", false)
	if output := result(f, 1); output["value"] != "scoped fixture read" || core.reads.Load() != 1 || core.writes.Load() != 0 {
		t.Fatalf("unexpected scoped read result: %v", output)
	}
	p.send(object{"type": "end", "request_id": 53, "operation_id": op})
	p.reply(53)
	p.c.Close()
	f.expectClosed()

	var record object
	results := []struct{ intent, outcome, reason string }{
		{"fixture_confirmed", "executed", "executed"},
		{"fixture_rejected", "rejected", "tool_rejected"},
		{"fixture_unknown", "unknown", "core_response_unconfirmed"},
	}
	for index, scenario := range results {
		p = connect()
		authenticateManualCore(t, p, fixtureToken)
		arguments, err := json.Marshal(object{"intent": scenario.intent})
		if err != nil {
			t.Fatal(err)
		}
		f, _, _ = run(p, "fixture_write", string(arguments), true)
		record = p.read("outcome")["record"].(object)
		if output := result(f, 1); output["outcome"] != scenario.outcome ||
			output["trace_id"] != record["trace_id"] || record["result"] != scenario.outcome ||
			record["reason"] != scenario.reason || core.writes.Load() != int32(index+1) {
			t.Fatalf("Core effect did not settle against original call: %v / %v", output, record)
		}
		p.c.Close()
		f.expectClosed()
	}
	core.instance.Store("replacement-core")

	p = connect()
	query := func(id int) object {
		p.send(object{"type": "outcomes", "request_id": id, "operation_id": record["operation_id"]})
		return p.read("outcomes_snapshot")
	}
	if snapshot := query(60); snapshot["retention"] != "not_retained" {
		t.Fatalf("new peer inherited settlement access: %v", snapshot)
	}
	authenticateManualCore(t, p, fixtureToken)
	snapshot := query(61)
	if snapshot["operation_id"] != record["operation_id"] ||
		!reflect.DeepEqual(snapshot["records"], []any{record}) || core.writes.Load() != int32(len(results)) {
		t.Fatalf("original settlement was lost or retried after replacement: %v", snapshot)
	}
	f, op, stream := run(p, "fixture_read", "{}", true)
	if output := result(f, 1); output["value"] != "scoped fixture read" || core.reads.Load() != 2 {
		t.Fatalf("replacement Core read did not use the new binding: %v", output)
	}
	const continuation = "fixture-read-continuation"
	f.provider(object{"type": "response.created", "response": object{"id": continuation}})
	pcm := grokAudio(f, continuation, 0)
	output := grokPlayback(p, op, pcm)
	f.provider(object{"type": "response.audio.done", "response_id": continuation})
	grokTerminal(f, continuation, "completed")
	p.read("output_done")
	p.send(object{"type": "playback", "state": "complete", "operation_id": op, "output_id": output, "played_samples": len(pcm) / 2})
	p.status(op, false, false)

	// Drop the live context stream without ending the authenticated operation.
	core.offline.Store(true)
	stream.stop()
	fixtureReadUntil(p, "status", func(m object) bool { return m["operation_id"] == op && m["core"] == "unavailable" })
	core.instance.Store("reconnected-core")
	core.offline.Store(false)
	core.nextStream(t, f.ctx, "reconnected-core")
	fixtureReadUntil(p, "status", func(m object) bool { return m["operation_id"] == op && m["core"] == "ready" })
	turn(f, p, op, 54, 2, "fixture_read", "{}", true)
	if output := result(f, 2); output["value"] != "scoped fixture read" || core.reads.Load() != 3 ||
		core.writes.Load() != int32(len(results)) {
		t.Fatalf("reconnected operation did not use the new Core binding without replay: %v", output)
	}

	p.send(object{"type": "end", "request_id": 56, "operation_id": op})
	p.reply(56)
	f.expectClosed()

}

func coreFixtureTurnUpdate(f *realtimeFixture, wantTransition bool) object {
	f.t.Helper()
	transition := false
	for {
		select {
		case command, ok := <-f.commands:
			if !ok {
				f.t.Fatal("provider closed before selecting the turn")
			}
			switch command["type"] {
			case "conversation.item.delete":
				f.provider(object{"type": "conversation.item.deleted", "item_id": command["item_id"]})
			case "conversation.item.create":
				item := command["item"].(object)
				if item["role"] != "system" || item["type"] != "message" || transition {
					f.t.Fatalf("unexpected Core context notice: %v", item)
				}
				transition = true
			case "session.update":
				if transition != wantTransition {
					f.t.Fatalf("Core context transition notice = %v, want %v", transition, wantTransition)
				}
				return command["session"].(object)
			default:
				f.t.Fatalf("unexpected provider command before turn: %v", command)
			}
		case <-f.ctx.Done():
			f.t.Fatal("provider did not select the turn")
		}
	}
}

type coreFixtureStream struct {
	instance string
	stop     context.CancelFunc
}

type standaloneCoreFixture struct {
	server        *httptest.Server
	instance      atomic.Value
	offline       atomic.Bool
	streams       chan coreFixtureStream
	reads, writes atomic.Int32
}

func (f *standaloneCoreFixture) nextStream(t *testing.T, ctx context.Context, instance string) coreFixtureStream {
	t.Helper()
	select {
	case stream := <-f.streams:
		if stream.instance != instance {
			t.Fatalf("Core stream belongs to %s, want %s", stream.instance, instance)
		}
		return stream
	case <-ctx.Done():
		t.Fatalf("Core context stream for %s did not connect: %v", instance, ctx.Err())
		return coreFixtureStream{}
	}
}

func startStandaloneCoreFixture(t *testing.T) *standaloneCoreFixture {
	t.Helper()
	f := &standaloneCoreFixture{streams: make(chan coreFixtureStream, 1)}
	f.instance.Store("original-core")
	mission := "fixture-session"
	f.server = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if strings.EqualFold(r.Header.Get("Upgrade"), "websocket") {
			serveStandaloneCoreProbe(t, w, r)
			return
		}
		if r.Header.Get("Authorization") != "Bearer "+fixtureToken {
			http.Error(w, "missing fixture authorization", http.StatusUnauthorized)
			return
		}
		if f.offline.Load() {
			http.Error(w, "fixture Core unavailable", http.StatusServiceUnavailable)
			return
		}
		instance := f.instance.Load().(string)
		binding := coreBinding{Instance: instance, Mission: &mission, Sequence: 7, Revision: 3}
		scope := object{"source": "current"}
		catalog := object{"instance": instance, "mission": object{
			"mission": mission, "generation": float64(7), "player_revision": float64(3),
		}}
		snapshot := object{"binding": object{"core_instance_id": binding.Instance, "mission_id": binding.Mission, "generation": binding.Sequence, "player_revision": binding.Revision},
			"observation_id": "fixture-observation", "lifecycle": object{"status": "active"}, "observation_validity": scope}
		send := func(data object) { _ = json.NewEncoder(w).Encode(data) }
		switch r.URL.Path {
		case "/v1/context/snapshot":
			send(snapshot)
		case "/v1/tools":
			send(object{"binding": catalog, "tools": []object{
				{"id": "fixture_read", "readOnly": true, "tool": dcsTool("fixture_read", "Read inert fixture state.", object{})},
				{"id": "fixture_write", "readOnly": false, "tool": dcsTool("fixture_write", "Record an inert fixture effect.", object{
					"intent": object{"type": "string"},
				}, "intent")},
			}})
		case "/v1/tools/call":
			var call object
			if r.Method != http.MethodPost || json.NewDecoder(r.Body).Decode(&call) != nil || !reflect.DeepEqual(call["binding"], catalog) {
				t.Error("fixture Core call lost its discovered binding")
				http.Error(w, "invalid fixture binding", http.StatusBadRequest)
				return
			}
			switch call["name"] {
			case "fixture_read":
				if call["include_observation"] != true || call["trace_id"] != nil {
					t.Error("fixture read did not request the scoped observation")
				}
				f.reads.Add(1)
				send(object{"data": object{"value": "scoped fixture read"}, "observation": object{"binding": binding, "scopes": scope}})
			case "fixture_write":
				if call["trace_id"] == nil || call["include_observation"] != nil {
					t.Error("fixture effect missing its original trace")
				}
				f.writes.Add(1)
				args, _ := call["arguments"].(object)
				switch args["intent"] {
				case "fixture_confirmed":
					send(object{"trace_id": call["trace_id"], "outcome": "executed", "executed": true})
					return
				case "fixture_rejected":
					w.WriteHeader(http.StatusConflict)
					send(object{"error": object{"code": "TOOL_REJECTED"}})
					return
				case "fixture_unknown":
				default:
					t.Error("invalid fixture intent")
					http.Error(w, "invalid fixture intent", http.StatusBadRequest)
					return
				}
				// The only effect is the counter. Drop the reply after recording it.
				conn, _, err := w.(http.Hijacker).Hijack()
				if err != nil {
					t.Error(err)
					return
				}
				_ = conn.Close()
			default:
				t.Error("unexpected fixture tool")
				http.NotFound(w, r)
			}
		case "/v1/stream":
			ctx, stop := context.WithCancel(r.Context())
			defer stop()
			w.Header().Set("Content-Type", "text/event-stream")
			writeTestContextEvent(w, snapshot, 1)
			select {
			case f.streams <- coreFixtureStream{instance: instance, stop: stop}:
			case <-ctx.Done():
				return
			}
			<-ctx.Done()
		default:
			http.NotFound(w, r)
		}
	}))
	t.Cleanup(f.server.Close)
	return f
}

func serveStandaloneCoreProbe(t *testing.T, w http.ResponseWriter, r *http.Request) {
	t.Helper()
	ws, err := websocket.Accept(w, r, nil)
	if err != nil {
		return
	}
	defer ws.CloseNow()
	ctx, cancel := context.WithTimeout(r.Context(), time.Second)
	defer cancel()
	hello, err := coreRead(ctx, ws)
	if err != nil || hello["type"] != "handshake" || hello["auth_token"] != fixtureToken {
		t.Error("invalid Core control handshake")
		return
	}
	if writeJSONMessage(ctx, ws, object{"type": "handshake", "version": coreVersion, "role": "core"}) != nil {
		return
	}
	probe, err := coreRead(ctx, ws)
	if err == nil && probe["type"] == "health" {
		_ = writeJSONMessage(ctx, ws, object{"type": "health_ack", "timestamp": probe["timestamp"]})
	}
}

func standaloneCoreProvider(t *testing.T) (*httptest.Server, <-chan *websocket.Conn) {
	t.Helper()
	peers := make(chan *websocket.Conn, 2)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer fixture-provider" {
			http.Error(w, "invalid provider fixture", http.StatusUnauthorized)
			return
		}
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		ctx, cancel := context.WithTimeout(r.Context(), time.Second)
		defer cancel()
		for _, kind := range []string{"conversation.created", "session.created"} {
			if writeJSONMessage(ctx, ws, object{"type": kind}) != nil {
				ws.CloseNow()
				return
			}
		}
		update, err := coreRead(ctx, ws)
		if err != nil || update["type"] != "session.update" {
			t.Error("fixture provider did not receive session setup")
			ws.CloseNow()
			return
		}
		session := update["session"].(object)
		session["model"] = r.URL.Query().Get("model")
		if writeJSONMessage(ctx, ws, object{"type": "session.updated", "session": session}) != nil {
			ws.CloseNow()
			return
		}
		peers <- ws
	}))
	t.Cleanup(server.Close)
	return server, peers
}

func buildStandaloneCoreFixture(t *testing.T, ctx context.Context, providerURL string) string {
	t.Helper()
	dir := t.TempDir()
	repo, err := filepath.Abs("../..")
	if err != nil {
		t.Fatal(err)
	}
	original := filepath.Join(repo, "internal", "voice", "grok_setup.go")
	source, err := os.ReadFile(original)
	if err != nil {
		t.Fatal(err)
	}
	// Preserve main and the real provider adapter. Point its compile-time
	// endpoint at the local fixture without adding a production network override.
	endpoint := strconv.Quote("ws" + strings.TrimPrefix(providerURL, "http"))
	replaced := strings.Replace(string(source), strconv.Quote(grokURL), endpoint, 1)
	if replaced == string(source) {
		t.Fatal("provider fixture endpoint was not selected")
	}
	alternative := filepath.Join(dir, "grok_setup.go")
	overlay, err := json.Marshal(object{"Replace": object{original: alternative}})
	if err != nil {
		t.Fatal(err)
	}
	overlayPath := filepath.Join(dir, "overlay.json")
	for path, data := range map[string][]byte{alternative: []byte(replaced), overlayPath: overlay} {
		if err := os.WriteFile(path, data, 0600); err != nil {
			t.Fatal(err)
		}
	}
	binary := filepath.Join(dir, "kiki-rio.exe")
	cmd := exec.CommandContext(ctx, "go", "build", "-overlay", overlayPath, "-trimpath", "-mod=readonly", "-o", binary, "./cmd/kiki-rio")
	cmd.Dir = repo
	if output, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("build CLI fixture: %v: %s", err, output)
	}
	return binary
}

func launchStandaloneCoreFixture(t *testing.T, ctx context.Context, binary, coreURL string) string {
	t.Helper()
	ctx, cancel := context.WithCancel(ctx)
	cmd := exec.CommandContext(ctx, binary, "-provider", "grok", "--connect-core")
	cmd.Env = append(os.Environ(), "CORE_WS_URL=ws"+strings.TrimPrefix(coreURL, "http"), "CORE_HTTP_URL="+coreURL,
		"KIKI_IPC_TOKEN="+fixtureToken, "XAI_API_KEY=fixture-provider", "KIKI_RIO_OWNED_DCS=", "KIKI_RIO_DCS_PROFILE_OPTIONS=")
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		cancel()
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		cancel()
		t.Fatal(err)
	}
	t.Cleanup(func() { cancel(); _ = cmd.Wait() })
	result := make(chan string, 1)
	go func() {
		scanner := bufio.NewScanner(stdout)
		if scanner.Scan() {
			result <- scanner.Text()
		}
		close(result)
	}()
	select {
	case line := <-result:
		if address, ok := strings.CutPrefix(line, "Kiki Rio v3 listening on "); ok {
			return address
		}
		t.Fatal("CLI did not announce its listener")
	case <-ctx.Done():
		t.Fatalf("waiting for CLI listener: %v", ctx.Err())
	}
	return ""
}
