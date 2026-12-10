package voice

import (
	"bufio"
	"context"
	"encoding/json"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
)

func TestActivityHostedTrainingKeepsSelectionUntilEnd(t *testing.T) {
	role := &closingTrainingRole{closed: make(chan struct{})}
	composers := make(chan string, 3)
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &sharedFixtureListener{Listener: ln}
	}, nil, func(config *serviceConfig) {
		setup := config.setup
		config.setup = func(ctx context.Context, prompts object) (streamingProvider, error) {
			composers <- "general"
			return setup(ctx, prompts)
		}
		config.hostedTraining = &hostedTraining{
			openRole: func(context.Context) (trainingRoleVoice, error) { return role, nil },
			setup: func(ctx context.Context, prompts object) (streamingProvider, error) {
				if prompts != nil {
					t.Error("General prompts reached the hosted lesson")
				}
				composers <- "fallon"
				return setup(ctx, prompts)
			},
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
	p.send(object{"type": "hello", "request_id": 1, "version": 3, "optional_features": []string{activityFeature}})
	p.read("hello_reply")
	p.read("status")
	conversation := p.read("conversation_snapshot")["conversation_id"]
	p.read("conversation_ready")
	p.read("activity_state")
	p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	p.reply(2)
	p.read("status")
	startVoice := func(id int, target string) any {
		t.Helper()
		p.send(object{"type": "start", "request_id": id})
		p.reply(id)
		status := p.read("status")
		p.read("conversation_event")
		if got := <-composers; got != target {
			t.Fatalf("started %q composer, want %q", got, target)
		}
		return status["operation_id"]
	}
	selectTraining := func(id int, op, revision string) object {
		p.send(object{"type": activityRequest, "request_id": id, "op": op, "conversation_id": conversation,
			"activity_revision": revision, "activity": "flight_training"})
		if op == "end" {
			p.read("status")
			p.read("conversation_event")
		}
		state := p.read("activity_state")
		if reply := p.read("activity_reply"); reply["result"] != "ok" {
			t.Fatal(reply)
		}
		return state
	}
	general := startVoice(3, "general")
	if state := selectTraining(4, "start", "0"); state["selection"].(object)["activity"] != "flight_training" {
		t.Fatal(state)
	}
	p.send(object{"type": "media_ready", "request_id": 12, "ready": true})
	p.reply(12)
	if status := p.read("status"); status["operation_id"] != general {
		t.Fatal(status)
	}
	p.send(object{"type": "end", "request_id": 13, "operation_id": general})
	p.reply(13)
	p.read("status")
	p.read("conversation_event")
	startVoice(5, "fallon")
	p.send(object{"type": activityRequest, "request_id": 6, "op": "list", "conversation_id": conversation})
	p.read("activity_reply")
	if state := p.read("activity_state"); state["selection"].(object)["activity"] != "flight_training" {
		t.Fatal(state)
	}
	if state := selectTraining(7, "end", "1"); state["selection"] != nil {
		t.Fatal(state)
	}
	select {
	case <-role.closed:
	case <-time.After(time.Second):
		t.Fatal("End did not close the hosted role provider")
	}
	startVoice(8, "general")
}

func TestHostedFallonSpokenTransition(t *testing.T) {
	for _, scenario := range []string{"qualified playback", "observer enable and end during playback", "observer end during capture",
		"device playback failure", "standalone playback abort", "observer end during setup", "restart during setup",
		"detach during setup", "setup failure", "provider loss during playback"} {
		t.Run(scenario, func(t *testing.T) { testHostedFallonTransition(t, scenario) })
	}
}

type hostedSocket struct {
	role string
	conn *websocket.Conn
}

type lateHostedTestProvider struct {
	testTrainingInputProvider
	closed chan struct{}
}

func (p *lateHostedTestProvider) close() { close(p.closed) }

func testHostedFallonTransition(t *testing.T, scenario string) {
	t.Helper()
	sockets := make(chan hostedSocket, 3)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if conn, err := websocket.Accept(w, r, nil); err == nil {
			sockets <- hostedSocket{r.URL.RawQuery, conn}
		}
	}))
	t.Cleanup(server.Close)
	requested, release, cancelled := make(chan struct{}), make(chan struct{}), make(chan struct{})
	lateClosed := make(chan struct{})
	drained := make(chan trainingSceneContext, 1)
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(c *serviceConfig) {
		var scene *trainingScene
		c.trainingWriter = func() trainingWriter {
			scene = newTrainingScene()
			return scene
		}
		c.roleDrained = func(*deliveryState) { drained <- scene.context() }
		c.hostedTraining = &hostedTraining{
			openRole: func(context.Context) (trainingRoleVoice, error) {
				return &closingTrainingRole{closed: make(chan struct{})}, nil
			},
			setup: func(ctx context.Context, _ object) (streamingProvider, error) {
				close(requested)
				select {
				case <-ctx.Done():
					close(cancelled)
					return &lateHostedTestProvider{closed: lateClosed}, nil
				case <-release:
				}
				if scenario == "setup failure" {
					return nil, errTrainingVoice
				}
				opened := make(map[string]*websocket.Conn)
				for _, role := range []string{"transcription", "director", "instructor"} {
					conn, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http")+"?"+role, nil)
					if err != nil {
						for _, pending := range opened {
							pending.CloseNow()
						}
						return nil, err
					}
					opened[role] = conn
				}
				return newTrainingProvider(opened)
			},
		}
	})
	join := func() (peer, object) {
		conn, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { conn.Close() })
		if err := conn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
			t.Fatal(err)
		}
		p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
		p.send(object{"type": "hello", "request_id": 1, "version": 3,
			"optional_features": []string{activityFeature, voiceHandoffFeature}})
		snapshot := hostedRead(p, "conversation_snapshot", nil)
		role := hostedRead(p, voiceStateType, nil)
		return p, object{"conversation": snapshot["conversation_id"], "role": role["role"], "revision": role["voice_revision"]}
	}
	owner, identity := join()
	conversationID := identity["conversation"]
	if identity["role"] != "owner" {
		owner.send(object{"type": voiceSelect, "request_id": 2, "conversation_id": conversationID, "voice_revision": identity["revision"]})
		role := hostedRead(owner, voiceStateType, func(m object) bool { return m["role"] == "owner" })
		identity["revision"] = role["voice_revision"]
		if reply := hostedRead(owner, voiceSelectReply, nil); reply["result"] != "ok" {
			t.Fatal(reply)
		}
	}
	owner.send(object{"type": "media_ready", "request_id": 3, "ready": true})
	hostedRead(owner, "reply", func(m object) bool { return m["request_id"] == float64(3) && m["result"] == "ok" })
	observer, observerIdentity := join()
	if observerIdentity["role"] != "observer" || observerIdentity["conversation"] != conversationID {
		t.Fatal(observerIdentity)
	}
	owner.send(object{"type": "start", "request_id": 4})
	general := hostedRead(owner, "reply", func(m object) bool { return m["request_id"] == float64(4) })["operation_id"]
	f.watch(f.peers)
	pcm := testPCM(2400, 17)
	tool := func(request, utterance int, name, arguments string) {
		t.Helper()
		owner.send(object{"type": "utterance_start", "request_id": request, "operation_id": general,
			"utterance_id": utterance, "interruption": object{"kind": "none"}})
		hostedRead(owner, "reply", func(m object) bool { return m["request_id"] == float64(request) && m["result"] == "ok" })
		for offset := 0; offset < len(pcm); offset += maxFrame * 2 {
			sendInputFrame(owner, general, utterance, offset/2, pcm[offset:min(offset+maxFrame*2, len(pcm))])
		}
		owner.send(object{"type": "utterance_end", "request_id": request + 1, "operation_id": general, "utterance_id": utterance, "final_samples": len(pcm) / 2})
		f.commit(pcm)
		f.provider(f.committed("general-pilot-" + name))
		response := f.wsCommand("response.create")["response"].(object)
		token := response["metadata"].(object)["turn"].(string)
		id := "general-" + name
		f.provider(responseCreated(id, token))
		f.provider(object{"type": "response.done", "response": object{"id": id, "status": "completed", "output": []object{
			{"type": "function_call", "status": "completed", "id": "item-" + name, "call_id": "call-" + name, "name": name, "arguments": arguments},
		}}})
	}
	endActivity := func() {
		observer.send(object{"type": activityRequest, "request_id": 10, "conversation_id": conversationID, "op": "end", "activity": "flight_training", "activity_revision": "1"})
		if reply := hostedRead(observer, "activity_reply", nil); reply["result"] != "ok" {
			t.Fatal(reply)
		}
	}
	checkOwner := func(ready bool) object {
		owner.send(object{"type": "media_ready", "request_id": 19, "ready": ready})
		return hostedRead(owner, "reply", func(m object) bool { return m["request_id"] == float64(19) && m["result"] == "ok" })
	}
	observerEnable := scenario == "observer enable and end during playback"
	if observerEnable {
		observer.send(object{"type": activityRequest, "request_id": 12, "conversation_id": conversationID, "op": "start", "activity": "flight_training", "activity_revision": "0"})
	} else {
		tool(5, 1, "start_rio_activity", `{"activity":"flight_training"}`)
	}
	hostedRead(observer, "activity_state", func(m object) bool {
		return m["activity_revision"] == "1" && m["selection"].(object)["activity"] == "flight_training"
	})
	select {
	case <-requested:
		t.Fatal("Enable started provider setup")
	default:
	}
	if observerEnable {
		if reply := hostedRead(observer, "activity_reply", nil); reply["result"] != "ok" {
			t.Fatal(reply)
		}
	} else {
		item := f.wsCommand("conversation.item.create")["item"].(object)
		if item["call_id"] != "call-start_rio_activity" {
			t.Fatal(item)
		}
		follow := f.wsCommand("response.create")["response"].(object)
		token := follow["metadata"].(object)["turn"].(string)
		f.provider(object{"type": "response.created", "response": object{"id": "enable-reply", "metadata": object{"turn": token, "rio_tool_result": "true"}}})
		for _, data := range []object{responsePCM("enable-reply", []byte{1, 2}), responsePartDone("enable-reply"), assistantTerminalText("enable-reply", "Enabled.")} {
			f.provider(data)
		}
		hostedPlayback(owner, general)
	}
	tool(7, 2, "start_fallon_drill", `{}`)
	waitSignal(t, f.ctx, requested)
	switch scenario {
	case "observer end during setup":
		endActivity()
		waitSignal(t, f.ctx, cancelled)
		waitSignal(t, f.ctx, lateClosed)
		return
	case "restart during setup":
		observer.send(restartRequest(10, object{"conversation_id": conversationID}))
		if reply := hostedRead(observer, "conversation_restart_reply", nil); reply["result"] != "ok" {
			t.Fatal(reply)
		}
		waitSignal(t, f.ctx, cancelled)
		waitSignal(t, f.ctx, lateClosed)
		return
	case "detach during setup":
		owner.c.Close()
		waitSignal(t, f.ctx, cancelled)
		waitSignal(t, f.ctx, lateClosed)
		return
	}
	close(release)
	if scenario == "setup failure" {
		hostedRead(owner, "status", func(m object) bool { return m["reason"] == "provider_unavailable" && m["operation_id"] == nil })
		return
	}
	hosted := hostedRead(owner, "status", func(m object) bool { return m["operation_id"] != nil && m["operation_id"] != general })["operation_id"]
	providers := make(map[string]*websocket.Conn)
	for range 3 {
		select {
		case socket := <-sockets:
			providers[socket.role] = socket.conn
			t.Cleanup(func() { socket.conn.CloseNow() })
		case <-f.ctx.Done():
			t.Fatal("hosted provider did not connect")
		}
	}
	instructor := providers["instructor"]
	brief := readHostedProvider(t, f.ctx, instructor, "response.create")["response"].(object)
	if instructions := brief["instructions"].(string); !strings.Contains(instructions, `"action":"brief"`) ||
		strings.Contains(instructions, "general-pilot") {
		t.Fatal(instructions)
	}
	token := brief["metadata"].(object)["turn"].(string)
	for _, event := range []object{responseCreated("fallon-brief", token),
		{"type": "response.output_item.added", "response_id": "fallon-brief", "item": object{"id": "assistant-fallon-brief", "type": "message", "role": "assistant"}},
		responsePCM("fallon-brief", []byte{1, 2})} {
		if err := writeJSONMessage(f.ctx, instructor, event); err != nil {
			t.Fatal(err)
		}
	}
	if scenario == "provider loss during playback" {
		audio := hostedRead(owner, "output_audio", nil)
		instructor.CloseNow()
		hostedRead(owner, "status", func(m object) bool { return m["operation_id"] == nil && m["reason"] == "provider_lost" })
		owner.send(object{"type": "playback", "operation_id": hosted, "output_id": audio["output_id"], "played_samples": 1, "state": "playing"})
		if reply := checkOwner(true); reply["operation_id"] != nil {
			t.Fatal(reply)
		}
		select {
		case <-drained:
			t.Fatal("provider failure completed a briefing")
		default:
		}
		return
	}
	for _, event := range []object{responsePartDone("fallon-brief"), assistantTerminalText("fallon-brief", "Fallon briefing.")} {
		if err := writeJSONMessage(f.ctx, instructor, event); err != nil {
			t.Fatal(err)
		}
	}
	if observerEnable || scenario == "device playback failure" || scenario == "standalone playback abort" {
		output := hostedReadPlayback(owner, hosted)
		switch scenario {
		case "standalone playback abort":
			owner.send(object{"type": "playback", "operation_id": hosted, "state": "aborted",
				"interruption": object{"kind": "position_unavailable", "output_id": output}})
			hostedRead(owner, "status", func(m object) bool { return m["operation_id"] == nil && m["reason"] == "operation_ended" })
		case "observer enable and end during playback":
			endActivity()
		case "device playback failure":
			if reply := checkOwner(false); reply["operation_id"] != nil {
				t.Fatal(reply)
			}
		}
		hostedCompletePlayback(owner, hosted, output)
		if reply := checkOwner(true); reply["operation_id"] != nil {
			t.Fatal(reply)
		}
		select {
		case <-drained:
			t.Fatal("retired playback qualified a briefing")
		default:
		}
		return
	}
	if scenario == "qualified playback" {
		output := hostedReadPlayback(owner, hosted)
		other, otherIdentity := join()
		if otherIdentity["role"] != "observer" {
			t.Fatal(otherIdentity)
		}
		hostedCompletePlayback(other, hosted, output)
		// EOF confirms that Rio handled the observer's playback report.
		for {
			if _, err := readLine(other.r); err != nil {
				if timeout, ok := err.(net.Error); ok && timeout.Timeout() {
					t.Fatal("observer playback was not rejected")
				}
				break
			}
		}
		select {
		case <-drained:
			t.Fatal("observer advanced the selected Training writer")
		default:
		}
		hostedCompletePlayback(owner, hosted, output)
		hostedRead(owner, "status", func(m object) bool {
			return m["operation_id"] == hosted && m["output_active"] == false
		})
	} else {
		hostedPlayback(owner, hosted)
	}
	select {
	case state := <-drained:
		if state.Pending != "" {
			t.Fatal(state)
		}
	case <-f.ctx.Done():
		t.Fatal("brief was not qualified by playback")
	}
	transcription := providers["transcription"]
	owner.send(object{"type": "utterance_start", "request_id": 9, "operation_id": hosted,
		"utterance_id": 1, "interruption": object{"kind": "none"}})
	hostedRead(owner, "reply", func(m object) bool { return m["request_id"] == float64(9) && m["result"] == "ok" })
	if scenario == "observer end during capture" {
		endActivity()
		sendInputFrame(owner, hosted, 1, 0, pcm[:maxFrame*2])
		if reply := checkOwner(true); reply["operation_id"] != nil {
			t.Fatal(reply)
		}
		return
	}
	for offset := 0; offset < len(pcm); offset += maxFrame * 2 {
		sendInputFrame(owner, hosted, 1, offset/2, pcm[offset:min(offset+maxFrame*2, len(pcm))])
	}
	owner.send(object{"type": "utterance_end", "request_id": 10, "operation_id": hosted, "utterance_id": 1, "final_samples": len(pcm) / 2})
	readHostedProvider(t, f.ctx, transcription, "input_audio_buffer.commit")
	for _, event := range []object{
		{"type": "input_audio_buffer.committed", "event_id": "fallon-end-commit", "item_id": "fallon-end"},
		{"type": "conversation.item.input_audio_transcription.completed", "item_id": "fallon-end", "content_index": 0, "transcript": "End Flight Training."},
	} {
		if err := writeJSONMessage(f.ctx, transcription, event); err != nil {
			t.Fatal(err)
		}
	}
	hostedRead(observer, "activity_state", func(m object) bool {
		return m["conversation_id"] == conversationID && m["activity_revision"] == "2" && m["selection"] == nil
	})
	owner.send(object{"type": "start", "request_id": 11})
	if reply := hostedRead(owner, "reply", func(m object) bool { return m["request_id"] == float64(11) }); reply["result"] != "ok" {
		t.Fatal(reply)
	}
	observer.send(object{"type": voiceSelect, "request_id": 11, "conversation_id": conversationID, "voice_revision": identity["revision"]})
	// A request using the original revision remains valid. Only the explicit
	// request may change the owner, and only once the General voice is idle.
	if reply := hostedRead(observer, voiceSelectReply, nil); reply["result"] != "ok" {
		t.Fatal(reply)
	}
}

func hostedRead(p peer, kind string, accept func(object) bool) object {
	p.t.Helper()
	for {
		line, err := readLine(p.r)
		var message object
		if err != nil || json.Unmarshal(line, &message) != nil {
			p.t.Fatalf("waiting for %s: %v (%s)", kind, err, line)
		}
		if message["type"] == kind && (accept == nil || accept(message)) {
			return message
		}
	}
}

func hostedPlayback(p peer, operationID any) {
	p.t.Helper()
	hostedCompletePlayback(p, operationID, hostedReadPlayback(p, operationID))
	hostedRead(p, "status", func(m object) bool { return m["operation_id"] == operationID && m["output_active"] == false })
}

func hostedReadPlayback(p peer, operationID any) any {
	p.t.Helper()
	audio := hostedRead(p, "output_audio", nil)
	done := hostedRead(p, "output_done", nil)
	if audio["operation_id"] != operationID || audio["output_id"] != done["output_id"] {
		p.t.Fatal(audio, done)
	}
	return done["output_id"]
}

func hostedCompletePlayback(p peer, operationID, outputID any) {
	p.t.Helper()
	p.send(object{"type": "playback", "operation_id": operationID, "output_id": outputID,
		"played_samples": 1, "state": "complete"})
}

func readHostedProvider(t *testing.T, ctx context.Context, conn *websocket.Conn, kind string) object {
	t.Helper()
	for {
		_, raw, err := conn.Read(ctx)
		var message object
		if err != nil || json.Unmarshal(raw, &message) != nil {
			t.Fatalf("waiting for provider %s: %v (%s)", kind, err, raw)
		}
		if message["type"] == kind {
			return message
		}
	}
}
