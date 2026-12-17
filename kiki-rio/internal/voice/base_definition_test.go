package voice

import (
	"bufio"
	"context"
	"encoding/json"
	"io"
	"maps"
	"net"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
)

func TestProtectedRealtimeRejectsLegacyFraming(t *testing.T) {
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(startTestVoice(t, t.Context(), func(ctx context.Context) error {
		return serveVoice(WithClientPolicy(ctx), &sharedFixtureListener{Listener: listener, legacyFirst: true}, serviceConfig{})
	}))
	conn, err := net.DialTimeout("tcp", listener.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if err := conn.SetDeadline(time.Now().Add(2 * time.Second)); err != nil {
		t.Fatal(err)
	}
	p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	p.send(object{"type": "hello", "request_id": 1, "version": 3})
	reply := p.read("hello_reply")
	if reply["result"] != "invalid" || reply["reason"] != "protected_shared_required" {
		t.Fatal(reply)
	}
	if _, err := readLine(p.r); err != io.EOF {
		t.Fatalf("legacy realtime attachment did not retire: %v", err)
	}
}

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

func TestBaseDefinitionSelectsOneOfTwoPendingAuthors(t *testing.T) {
	f := newRealtimeFixture(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	})
	a, conversation := basePeer(t, f.ln)
	b, _ := basePeer(t, f.ln)
	request := object{"type": baseDefinitionRequest, "request_id": 2, "conversation_id": conversation, "op": "register", "definition": baseDefinitionFixture("", "")}
	a.send(request)
	b.send(request)
	aReply, bReply := readBaseFixture(a, "base_definition_reply"), readBaseFixture(b, "base_definition_reply")
	results := map[any]bool{aReply["result"]: true, bReply["result"]: true}
	if len(results) != 2 || !results["ok"] || !results["conflict"] {
		t.Fatalf("competing author requests resolved as %v and %v", aReply, bReply)
	}
}

func TestBaseDefinitionAndActivityModelAudioNegotiateTogether(t *testing.T) {
	backend := &fixtureActivityAudio{
		dispatch: make(chan string, 1), terminal: make(chan struct{}, 1),
		edit: make(chan int, 1), editAck: make(chan struct{}, 1),
	}
	backend.editAck <- struct{}{}
	config := activityOwnerFixtureConfig()
	config.activityAudio = func(context.Context) (activityAudioSession, error) { return backend, nil }
	listener := startActivityOwnerFixture(t, config)
	p := attachActivityFixture(t, listener, false, true, clientActivityModelAudioFeature, baseDefinitionFeature)
	base := func(op, want string, fields object) object {
		t.Helper()
		id := p.next
		p.next++
		return baseRequest(p.peer, p.conversation, id, op, want, fields)
	}
	base("status", "definition_required", nil)
	registered := base("register", "ok", object{"definition": baseDefinitionFixture("", "")})
	activity := registerAudioFixture(p)
	if activity["incarnation"] == registered["incarnation"] {
		t.Fatal("base and activity reused an incarnation")
	}
	p.startVoice()
	media := p.until("client_activity_fact", object{"event": "media", "incarnation": activity["incarnation"]})
	request := modelAudioFixtureRequest(p, media, "0", "Fictional briefing")
	p.until("client_activity_fact", object{"event": "speech_admitted", "request_id": float64(request)})
	select {
	case <-backend.dispatch:
	case <-time.After(time.Second):
		t.Fatal("the model-audio task did not dispatch on the shared attachment")
	}
	base("retire", "ok", object{"expected_incarnation": registered["incarnation"], "expected_revision": registered["revision"]})
	base("status", "definition_required", nil)
	backend.terminal <- struct{}{}
	done := p.until("output_done", nil)
	output := p.answer(request, "executed")["output"].(object)
	if output["output_id"] != done["output_id"] || output["transcript"] != "Generated garden radio coaching" {
		t.Fatalf("retiring the base definition changed the activity's output: %v", output)
	}
	p.send(object{"type": "playback", "operation_id": media["operation_id"], "output_id": done["output_id"],
		"state": "complete", "played_samples": done["final_samples"]})
	p.until("client_activity_fact", object{"event": "played", "request_id": float64(request), "incarnation": activity["incarnation"]})
}

// Observe the outcome of the held provider write itself. Revocation can
// also close the socket, so an empty receive queue alone proves nothing.
func observeDispatch(cfg *serviceConfig, kind providerActionKind, result chan<- bool) {
	cfg.afterProviderWrite = func(id providerActionID, started bool) {
		if id.kind == kind {
			result <- started
		}
	}
}

func TestBaseDefinitionRevocationFencesUnsentCreate(t *testing.T) {
	revoked, queued, release := make(chan struct{}), make(chan struct{}), make(chan struct{})
	dispatched := make(chan bool, 1)
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln, enrollment: &capabilityEnrollment{device: [16]byte{1}, revoked: revoked}}
	}, nil, func(cfg *serviceConfig) {
		observeDispatch(cfg, providerCreate, dispatched)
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
	if fact := readBaseFixture(p, "base_definition_admission"); fact["source_token"] != nil {
		t.Fatal("the neutral definition acquired an unsolicited source token")
	}
	readBaseFixture(p, "reply")
	sendInputFrame(p, op, 1, 0, testPCM(4, 1))
	endInput(p, op, 6, 1, 4)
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
	if awaitTestValue(t, f.ctx, dispatched) {
		t.Fatal("revoked write crossed the provider dispatch fence")
	}
	f.noCreate()
}

func TestBaseDefinitionRevocationFencesUnsentPCM(t *testing.T) {
	revoked, queued, release := make(chan struct{}), make(chan struct{}), make(chan struct{})
	dispatched := make(chan bool, 1)
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln, enrollment: &capabilityEnrollment{device: [16]byte{1}, revoked: revoked}}
	}, nil, func(cfg *serviceConfig) {
		observeDispatch(cfg, providerAppend, dispatched)
		cfg.beforeProviderWrite = func(ctx context.Context, id providerActionID) bool {
			if id.kind == providerAppend {
				close(queued)
				select {
				case <-release:
				case <-ctx.Done():
				}
			}
			return ctx.Err() == nil
		}
	})
	media, conversation := basePeer(t, f.ln)
	author, _ := basePeer(t, f.ln)
	baseRequest(author, conversation, 2, "register", "ok", object{"definition": baseDefinitionFixture("", "")})
	media.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	readBaseFixture(media, "reply")
	media.send(object{"type": "start", "request_id": 3})
	op := readBaseFixture(media, "reply")["operation_id"]
	f.watch(f.peers)
	media.send(object{"type": "utterance_start", "request_id": 4, "operation_id": op, "utterance_id": 1, "interruption": object{"kind": "none"}})
	readBaseFixture(author, "base_definition_admission")
	readBaseFixture(media, "reply")
	sendInputFrame(media, op, 1, 0, testPCM(4, 1))
	select {
	case <-queued:
	case <-f.ctx.Done():
		t.Fatal("PCM did not reach the writer permit")
	}
	close(revoked)
	close(release)
	if awaitTestValue(t, f.ctx, dispatched) {
		t.Fatal("revoked write crossed the provider dispatch fence")
	}
	select {
	case command, ok := <-f.commands:
		if ok && command["type"] != "input_audio_buffer.clear" {
			t.Fatalf("retired PCM reached the provider: %v", command)
		}
	default:
	}
}

func TestBaseDefinitionFailedInputReplyRetiresCommittedItem(t *testing.T) {
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	conn, remote := net.Pipe()
	t.Cleanup(func() { conn.Close(); remote.Close() })
	provider := &realtimeProvider{}
	op := &voiceOperation{provider: provider}
	author := &voiceAttachment{capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})}}
	base := &baseDefinition{author: &baseAuthor{peer: author, ctx: ctx, retire: cancel}}
	media := &voiceAttachment{conn: conn, out: make(chan deliveryItem, 1), epoch: &deliveryEpoch{}}
	media.out <- deliveryItem{}
	s := &voiceService{current: media, operation: op, baseDefinition: base, retiring: map[*voiceAttachment]struct{}{},
		peers: map[*voiceAttachment]struct{}{media: {}}}
	var rejected object
	media.attachment = &attachment{ready: true, session: &s.state, send: func(frame object) error {
		rejected = frame
		return media.enqueue(deliveryItem{message: frame})
	}}
	dispatch := &providerDispatch{}
	if !dispatch.start() {
		t.Fatal("fixture failed to claim commit")
	}
	s.input = &inputLease{request: s.admitRequest(1, media), origin: media, epoch: media.epoch, token: 1, base: base,
		dcs: &dcsTurn{ctx: ctx, cancelCtx: func() {}, base: base, commonOnly: true}, transition: providerCommit,
		transitionDispatch: dispatch, reply: &command{kind: "utterance_end", data: object{"request_id": float64(2)}}}
	s.acknowledgeInput(providerFact{kind: factCommitted, item: "unanswered-base-input", action: providerActionID{kind: providerCommit, turn: 1}})
	if rejected["result"] != "ok" || rejected["reason"] != "output_active" {
		t.Fatalf("fixture never rejected the accepted commit reply: %v", rejected)
	}
	if s.current != nil || s.operation != op || len(provider.dcsHistory) != 1 || provider.dcsHistory[0].part.item != "unanswered-base-input" {
		t.Fatalf("failed delivery did not preserve exact history cleanup: %v", provider.dcsHistory)
	}
}

func TestBaseDefinitionRetirementFencesGrokCommitAfterSetup(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 2*time.Second)
	defer cancel()
	authorCtx, retire := context.WithCancel(ctx)
	defer retire()
	peer := &voiceAttachment{capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})}}
	base := &baseDefinition{author: &baseAuthor{peer: peer, ctx: authorCtx, retire: retire}}
	base.definition.Revision = "fixture-revision"
	configured := make(chan struct{})
	unexpected := make(chan []byte, 1)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer ws.CloseNow()
		_, raw, err := ws.Read(ctx)
		var config object
		if err != nil || json.Unmarshal(raw, &config) != nil || config["type"] != "session.update" {
			return
		}
		retire()
		close(configured)
		if _, raw, err = ws.Read(ctx); err == nil {
			unexpected <- raw
		}
	}))
	defer server.Close()
	ws, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http"), nil)
	if err != nil {
		t.Fatal(err)
	}
	provider := newRealtimeProvider(ws)
	provider.grok = true
	dispatch := &providerDispatch{}
	// The first grant covers session.update. Hold the subsequent commit
	// claim until the server has retired the author.
	configuration := true
	dispatch.requireAuthorization(func() bool {
		if configuration {
			configuration = false
			return base.author.active()
		}
		select {
		case <-configured:
			return base.author.active()
		case <-ctx.Done():
			return false
		}
	})
	action := providerAction{providerActionID: providerActionID{kind: providerCommit, turn: 1}, route: &dcsTurn{base: base, ctx: ctx}, dispatch: dispatch}
	err = provider.writeAction(ctx, action)
	provider.close()
	select {
	case <-configured:
	default:
		t.Fatal("configuration never reached the provider before final claim")
	}
	if err != context.Canceled || dispatch.started() {
		t.Fatalf("retired author claimed generation: %v", err)
	}
	select {
	case frame := <-unexpected:
		t.Fatalf("retired commit reached the provider: %s", frame)
	default:
	}
}

func TestBaseDefinitionRequiredAtDeferredInputGrant(t *testing.T) {
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	var reply object
	epoch := &deliveryEpoch{}
	media := &voiceAttachment{attachment: &attachment{shared: true, ready: true, send: func(frame object) error { reply = frame; return nil }}, epoch: epoch}
	author := &baseAuthor{peer: &voiceAttachment{}, ctx: ctx, retire: cancel}
	correction := &outputCorrection{}
	waiting := &waitingUtterance{origin: media, epoch: epoch, correction: correction,
		command: command{kind: "utterance_start", data: object{"request_id": float64(1), "utterance_id": float64(1)}}}
	operation := &voiceOperation{writes: make(chan providerAction, 1), interrupt: interruptionState{waiting: waiting}}
	s := &voiceService{config: serviceConfig{mode: "general"}, current: media, operation: operation,
		baseDefinition: &baseDefinition{author: author}, baseRequired: true}
	media.session = &s.state
	media.admit = func(c command) bool { return s.admitInput(media, c) }
	s.retireBaseDefinition(author)
	s.advanceInterruption()
	if operation.interrupt.waiting != waiting || reply != nil {
		t.Fatal("retirement must settle the output correction first")
	}
	correction.resolved = true
	s.advanceInterruption()
	if reply["reason"] != "definition_required" || operation.interrupt.waiting != nil || !correction.consumed || media.input != 0 {
		t.Fatalf("deferred input survived retirement: %v", reply)
	}
}

func TestBaseDefinitionRetirementDeletesUnansweredInput(t *testing.T) {
	queued, release := make(chan struct{}), make(chan struct{})
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(cfg *serviceConfig) {
		firstCreate := true
		cfg.beforeProviderWrite = func(ctx context.Context, id providerActionID) bool {
			if id.kind == providerCreate && firstCreate {
				firstCreate = false
				close(queued)
				select {
				case <-release:
				case <-ctx.Done():
				}
			}
			return ctx.Err() == nil
		}
	})
	media, conversation := basePeer(t, f.ln)
	author, _ := basePeer(t, f.ln)
	definition := object{"definition": baseDefinitionFixture("", "")}
	registered := baseRequest(author, conversation, 2, "register", "ok", definition)
	media.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	readBaseFixture(media, "reply")
	media.send(object{"type": "start", "request_id": 3})
	op := readBaseFixture(media, "reply")["operation_id"]
	f.watch(f.peers)
	input := func(request, utterance int) {
		t.Helper()
		media.send(object{"type": "utterance_start", "request_id": request, "operation_id": op, "utterance_id": utterance, "interruption": object{"kind": "none"}})
		readBaseFixture(author, "base_definition_admission")
		if reply := readBaseFixture(media, "reply"); reply["result"] != "ok" {
			t.Fatal(reply)
		}
		sendInputFrame(media, op, utterance, 0, testPCM(4, 1))
		endInput(media, op, request+1, utterance, 4)
		f.wsCommand("input_audio_buffer.append")
	}
	input(4, 1)
	f.wsCommand("session.update")
	f.wsCommand("input_audio_buffer.commit")
	f.provider(f.committed("unanswered-base-input"))
	select {
	case <-queued:
	case <-f.ctx.Done():
		t.Fatal("old response was never queued")
	}
	baseRequest(author, conversation, 3, "retire", "ok", object{"expected_incarnation": registered["incarnation"], "expected_revision": registered["revision"]})
	close(release)
	baseRequest(author, conversation, 4, "register", "ok", definition)
	readBaseFixture(media, "reply") // Original input acknowledgement.
	input(6, 2)
	if deletion := f.wsCommand("conversation.item.delete"); deletion["item_id"] != "unanswered-base-input" {
		t.Fatalf("successor did not clear the exact abandoned item: %v", deletion)
	}
	f.provider(object{"type": "conversation.item.deleted", "item_id": "unanswered-base-input"})
	f.wsCommand("session.update")
	f.wsCommand("input_audio_buffer.commit")
	f.provider(f.committed("successor-input"))
	f.wsCommand("response.create")
}

func TestBaseDefinitionRetirementDeletesLateEndProposal(t *testing.T) {
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(cfg *serviceConfig) { cfg.generalEndTool = true })
	media, conversation := basePeer(t, f.ln, baseGeneralFeature)
	author, _ := basePeer(t, f.ln, baseGeneralFeature)
	definition := object{"definition": baseDefinitionFixture("", "")}
	registered := baseRequest(author, conversation, 2, "register", "ok", definition)
	media.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	readBaseFixture(media, "reply")
	media.send(object{"type": "start", "request_id": 3})
	op := readBaseFixture(media, "reply")["operation_id"]
	f.watch(f.peers)
	input := func(request, utterance int) object {
		t.Helper()
		media.send(object{"type": "utterance_start", "request_id": request, "operation_id": op, "utterance_id": utterance, "interruption": object{"kind": "none"}})
		admission := readBaseFixture(author, "base_definition_admission")
		if reply := readBaseFixture(media, "reply"); reply["result"] != "ok" {
			t.Fatal(reply)
		}
		sendInputFrame(media, op, utterance, 0, testPCM(4, 1))
		endInput(media, op, request+1, utterance, 4)
		f.wsCommand("input_audio_buffer.append")
		return admission
	}
	admission := input(4, 1)
	f.wsCommand("session.update")
	f.wsCommand("input_audio_buffer.commit")
	f.provider(f.committed("late-end-input"))
	f.wsCommand("response.create")
	f.provider(responseCreated("late-end", admission["turn"].(string)))
	baseRequest(author, conversation, 3, "retire", "ok", object{"expected_incarnation": registered["incarnation"], "expected_revision": registered["revision"]})
	f.provider(endConversationResponse("late-end"))
	readBaseFixture(media, "reply")
	for {
		status := readBaseFixture(media, "status")
		if status["reason"] == "response_completed" {
			if status["operation_id"] != op {
				t.Fatalf("late proposal changed the live operation: %v", status)
			}
			break
		}
	}
	baseRequest(author, conversation, 4, "register", "ok", definition)
	input(6, 2)
	for _, item := range []string{"late-end-input", "end-item-late-end"} {
		if deletion := f.wsCommand("conversation.item.delete"); deletion["item_id"] != item {
			t.Fatalf("successor did not clear %q: %v", item, deletion)
		}
		f.provider(object{"type": "conversation.item.deleted", "item_id": item})
	}
	f.wsCommand("session.update")
	f.wsCommand("input_audio_buffer.commit")
}

func basePeer(t *testing.T, listener net.Listener, optional ...string) (peer, any) {
	t.Helper()
	conn, err := net.DialTimeout("tcp", listener.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	conn.SetDeadline(time.Now().Add(5 * time.Second))
	p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	requested := append([]string{baseDefinitionFeature, voiceHandoffFeature}, optional...)
	p.send(object{"type": "hello", "version": 3, "request_id": 1, "optional_features": requested})
	features := p.read("hello_reply")["optional_features"].([]any)
	for _, feature := range requested {
		if !slices.Contains(features, any(feature)) {
			t.Fatalf("feature %s unavailable", feature)
		}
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
	testDefinitionRevisionAcrossRealtimeAdapters(t, baseStatusPrimitive)
}

func TestGeneralDefinitionCapturesRevisionAcrossRealtimeAdapters(t *testing.T) {
	testDefinitionRevisionAcrossRealtimeAdapters(t, "elapsed_timer_start")
}

func TestGeneralContextualCancellationAcrossRealtimeAdapters(t *testing.T) {
	testDefinitionRevisionAcrossRealtimeAdapters(t, "elapsed_timer_cancel")
}

func TestGeneralClockCapturesDeviceAcrossRealtimeAdapters(t *testing.T) {
	testDefinitionRevisionAcrossRealtimeAdapters(t, "device_clock")
}

func TestGeneralClockRejectsPublicationReplacedWhileHeld(t *testing.T) {
	testDefinitionRevisionAcrossRealtimeAdapters(t, "device_clock_republished")
}

func testDefinitionRevisionAcrossRealtimeAdapters(t *testing.T, primitive string) {
	guided := primitive == "guided"
	if guided {
		primitive = "elapsed_timer_start"
	}
	cancel := primitive == "elapsed_timer_cancel"
	if cancel {
		primitive = "elapsed_timer_start"
	}
	general := primitive != baseStatusPrimitive
	republished := primitive == "device_clock_republished"
	clock := primitive == "device_clock" || republished
	if clock {
		primitive = "device_clock"
	}
	const localTime = "2026-06-02T12:34:56+09:00"
	for _, name := range []string{"OpenAI", "Grok"} {
		t.Run(name, func(t *testing.T) {
			grok := name == "Grok"
			wrap := func(ln net.Listener) net.Listener { return &capabilityFixtureListener{Listener: ln} }
			if general {
				wrap = settingsFixture
			}
			var configure func(*serviceConfig)
			if guided {
				deliveries := 5
				if grok {
					deliveries = 3
				}
				r := instructionRegistry(t, "", 3, deliveries, false)
				configure = func(c *serviceConfig) { c.fixtureMemory = r }
			}
			var f *realtimeFixture
			if grok {
				f = newGrokFixtureWithListener(t, configure, nil, wrap, nil)
			} else {
				f = newRealtimeFixtureWithConfig(t, wrap, nil, configure)
			}
			var optional []string
			alias, arguments := "workspace_status", "{}"
			if general {
				optional = []string{baseGeneralFeature, generalFeature}
				alias, arguments = "set_break_timer", `{"duration_seconds":300}`
			}
			if clock {
				optional = append(optional, capabilityFeature)
				alias, arguments = "workshop_clock", "{}"
			}
			p, conversation := basePeer(t, f.ln, optional...)
			if clock {
				p.send(object{"type": capabilityPublish, "context": object{}, "request_id": 20, "capabilities": []object{
					{"id": deviceClockCapability, "readOnly": true, "tool": deviceClockTool},
				}})
				if published := readBaseFixture(p, "capability_publish_reply"); published["result"] != "ok" {
					t.Fatalf("fixture could not publish its clock: %v", published)
				}
			}
			observer, observerConversation := basePeer(t, f.ln, optional...)
			var observed object
			if general {
				observed = readBaseFixture(observer, voiceStateType)
			}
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
			definition := baseDefinitionFixture("Use the bound tool for this workspace fixture when asked.", "snapshot-A", object{
				"name": alias, "description": "Use the workspace fixture primitive", "primitive": primitive,
			})
			if general {
				baseRequest(p, conversation, 50, "register", "definition_required", object{"definition": definition})
				definition["instructions"] = ""
				delete(definition, "source_token")
			}
			a := baseRequest(p, conversation, 5, "register", "ok", object{"definition": definition})
			baseRequest(observer, conversation, 2, "register", "conflict", object{"definition": definition})
			p.send(object{"type": "start", "request_id": 6, "prompts": object{"user_profile": "legacy", "ai_persona": "legacy"}})
			started := readBaseFixture(p, "reply")
			if started["result"] != "ok" {
				t.Fatalf("base definition did not admit Start: %v", started)
			}
			f.watch(f.peers)
			operationID := started["operation_id"]
			p.send(object{"type": "utterance_start", "request_id": 7, "operation_id": operationID, "utterance_id": 1, "interruption": object{"kind": "none"}})
			fact := readBaseFixture(p, "base_definition_admission")
			if reply := readBaseFixture(p, "reply"); reply["result"] != "ok" {
				t.Fatal(reply)
			}
			replace := object{"expected_incarnation": a["incarnation"], "expected_revision": a["revision"], "definition": baseDefinitionFixture("New instructions.", "snapshot-B")}
			if general {
				saveDuringInput(t, observer)
				replace["definition"] = baseDefinitionFixture("", "")
			}
			if primitive == "elapsed_timer_start" {
				replace["definition"] = baseDefinitionFixture("", "", object{"name": "undo_timer", "description": "Cancel an elapsed timer by ID", "primitive": "elapsed_timer_cancel"})
			}
			baseRequest(observer, conversation, 3, "replace", "conflict", replace)
			b := baseRequest(p, conversation, 8, "replace", "ok", replace)
			if b["incarnation"] != a["incarnation"] || b["revision"] == a["revision"] {
				t.Fatalf("revision replacement changed the wrong identity: %v -> %v", a, b)
			}
			baseRequest(p, conversation, 9, "replace", "conflict", replace)
			if republished {
				p.send(object{"type": capabilityPublish, "context": object{"fixture": "B"}, "request_id": 21, "capabilities": []object{
					{"id": deviceClockCapability, "readOnly": true, "tool": deviceClockTool},
				}})
				if published := readBaseFixture(p, "capability_publish_reply"); published["result"] != "ok" {
					t.Fatalf("fixture could not replace its clock: %v", published)
				}
			}
			sendInputFrame(p, operationID, 1, 0, testPCM(4, 1))
			endInput(p, operationID, 10, 1, 4)
			if fact["source_token"] != definition["source_token"] || fact["revision"] != a["revision"] || fact["incarnation"] != a["incarnation"] || fact["conversation_id"] != conversation || fact["input_id"] != float64(1) {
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
				f.provider(object{"type": "response.function_call_arguments.done", "response_id": "base-response", "name": alias, "call_id": "base-call", "arguments": arguments})
			}
			if general {
				request := "Please remind me in five minutes."
				if clock {
					request = "What time is it in the real world?"
				}
				if grok {
					request = "5분 뒤에 알려줘"
					if clock {
						request = "지금 몇 시야?"
					}
				}
				f.provider(pilotFinal("base-pilot", request))
			}
			tools, _ := session["tools"].([]any)
			if guided {
				if !strings.Contains(session["instructions"].(string), "profile-A") {
					t.Fatal("lost General profile")
				}
				checkInstructionRequest(t, session, alias)
				return
			}
			if general {
				checkPinned(t, session, "A", "brief")
			}
			if !general && session["instructions"] != definition["instructions"] || len(tools) != 1 || tools[0].(object)["name"] != alias {
				t.Fatalf("provider received unexpected definition: %v", session)
			}
			if general && !clock {
				params := tools[0].(object)["parameters"].(object)
				if params["additionalProperties"] != false || !slices.Equal(params["required"].([]any), []any{"duration_seconds"}) {
					t.Fatalf("provider did not receive the fixed primitive schema: %v", params)
				}
			}
			f.provider(object{"type": "response.done", "response_id": "base-response", "response": object{
				"id": "base-response", "status": "completed", "output": []object{{"id": "base-item", "type": "function_call", "status": "completed", "call_id": "base-call", "name": alias, "arguments": arguments}},
			}})
			if clock && !republished {
				invoke := readBaseFixture(p, "capability_invoke")
				if invoke["capability_id"] != deviceClockCapability || invoke["read_only"] != true {
					t.Fatalf("wrong device invocation: %v", invoke)
				}
				p.send(object{"type": capabilityResult, "conversation_id": conversation, "call_id": invoke["call_id"],
					"provider_id": invoke["provider_id"], "publication_id": invoke["publication_id"],
					"result": "executed", "output": object{"local_time": localTime}})
			}
			if grok {
				continuation := f.wsCommand("session.update")["session"].(object)
				if continuation["instructions"] != session["instructions"] || len(continuation["tools"].([]any)) != 0 {
					t.Fatalf("wrong bounded continuation: %v", continuation)
				}
			}
			item := f.wsCommand("conversation.item.create")["item"].(object)
			var result object
			wantResult := "ok"
			if republished {
				wantResult = "unavailable"
			} else if clock {
				wantResult = "executed"
			}
			if item["call_id"] != "base-call" || json.Unmarshal([]byte(item["output"].(string)), &result) != nil || result["result"] != wantResult {
				t.Fatalf("registered tool did not settle: %v", item)
			}
			if general && !clock && (result["duration_seconds"] != float64(300) || result["timer_id"] == nil) ||
				!general && result["voice_ready"] != true ||
				clock && !republished && result["local_time"] != localTime || republished && result["local_time"] != nil {
				t.Fatalf("call did not execute the primitive captured in revision A: %v", result)
			}
			followup := f.wsCommand("response.create")
			if general && !grok {
				checkPinned(t, followup["response"].(object), "A", "brief")
			}
			if general {
				created := responseCreated("continued", fact["turn"].(string))
				if !grok {
					created["response"].(object)["metadata"] = followup["response"].(object)["metadata"]
				}
				f.provider(created)
				f.provider(object{"type": "response.done", "response": object{"id": "continued", "status": "completed", "output": []object{}}})
				for readBaseFixture(p, "status")["reason"] != "response_completed" {
				}
				speaker := p
				if !clock && !cancel {
					speaker = observer
					speaker.send(selectVoiceRequest(observed, 60))
					if got := readBaseFixture(speaker, voiceSelectReply); got["result"] != "ok" {
						t.Fatal(got)
					}
					speaker.send(object{"type": "media_ready", "request_id": 61, "ready": true})
					if got := readBaseFixture(speaker, "reply"); got["result"] != "ok" {
						t.Fatal(got)
					}
				}
				speaker.send(object{"type": "utterance_start", "operation_id": operationID, "request_id": 62, "utterance_id": 2, "interruption": object{"kind": "none"}})
				next := readBaseFixture(p, "base_definition_admission")
				if reply := readBaseFixture(speaker, "reply"); reply["result"] != "ok" {
					t.Fatal(reply)
				}
				sendInputFrame(speaker, operationID, 2, 0, testPCM(4, 1))
				endInput(speaker, operationID, 63, 2, 4)
				f.wsCommand("input_audio_buffer.append")
				deletion := f.wsCommand("conversation.item.delete")
				if deletion["item_id"] != "base-item" {
					t.Fatal(deletion)
				}
				f.provider(object{"type": "conversation.item.deleted", "item_id": deletion["item_id"]})
				if clock {
					resultItem := f.wsCommand("conversation.item.delete")
					f.provider(object{"type": "conversation.item.deleted", "item_id": resultItem["item_id"]})
				}
				second := f.wsCommand("session.update")["session"].(object)
				f.wsCommand("input_audio_buffer.commit")
				if !grok {
					f.provider(f.committed("second-input"))
					second = f.wsCommand("response.create")["response"].(object)
				}
				checkPinned(t, second, "B", "detailed")
				if !clock {
					tools, _ := second["tools"].([]any)
					if len(tools) != 1 || tools[0].(object)["name"] != "undo_timer" {
						t.Fatalf("expected cancellation offer after revision change, got %v", tools)
					}
					id := result["timer_id"].(string)
					if cancel {
						checkContextualCancel(t, f, grok, next, second, id)
					} else if strings.Contains(second["instructions"].(string), id) {
						t.Fatal("timer context crossed a speaker handoff")
					}
				}
				select {
				case <-f.peers:
					t.Fatal("unexpected additional provider connection")
				default:
				}
				if !clock {
					return
				} // The clock cases also exercise author disconnect and Restore.
			}
			p.c.Close()
			f.awaitState(f.ctx, "base author detach", func(s fixtureState) bool { return s.detached })
			baseRequest(observer, conversation, 4, "status", "definition_required", nil)
			c := baseRequest(observer, conversation, 30, "register", "ok", object{"definition": baseDefinitionFixture("", "")})
			if c["incarnation"] == a["incarnation"] {
				t.Fatal("new author reused a retired incarnation")
			}
			if general {
				observer.send(object{"type": generalGet, "request_id": 54})
				restored := readBaseFixture(observer, "general_settings_reply")
				if restored["settings"].(object)["ai_persona"] != "persona-B" {
					t.Fatal(restored)
				}
				observer.send(object{"type": "conversation_restart", "conversation_id": conversation, "request_id": 55})
				if restart := readBaseFixture(observer, "conversation_restart_reply"); restart["result"] != "ok" {
					t.Fatal(restart)
				}
				observer.send(object{"type": generalGet, "request_id": 56})
				if current := readBaseFixture(observer, "general_settings_reply"); current["revision"] != restored["revision"] {
					t.Fatal(current)
				}
			}
		})
	}
}

// The peer supplies the model proposal. The dispatch assertion is independent
// of transcription timing and does not score natural-language understanding.
func checkContextualCancel(t *testing.T, f *realtimeFixture, grok bool, admission, session object, id string) {
	t.Helper()
	text := session["instructions"].(string)
	if !strings.Contains(text, "timer_id "+id) || !strings.Contains(text, "ask which timer") {
		t.Fatalf("missing cancellation context: %v", session)
	}
	args := `{"timer_id":"` + id + `"}`
	request := "Cancel the one I just set"
	if grok {
		request = "방금 설정한 거 취소해"
		f.provider(object{"type": "input_audio_buffer.committed", "item_id": "second-input"})
		f.provider(object{"type": "response.created", "response": object{"id": "cancel-response"}})
		f.provider(object{"type": "response.function_call_arguments.done", "response_id": "cancel-response", "name": "undo_timer", "arguments": args, "call_id": "undo"})
	} else {
		f.provider(responseCreated("cancel-response", admission["turn"].(string)))
	}
	f.provider(pilotFinal("second-input", request))
	f.provider(object{"type": "response.done", "response_id": "cancel-response", "response": object{"id": "cancel-response", "status": "completed", "output": []object{{"id": "cancel-item", "type": "function_call", "status": "completed", "name": "undo_timer", "arguments": args, "call_id": "undo"}}}})
	if grok {
		f.wsCommand("session.update")
	}
	item := f.wsCommand("conversation.item.create")["item"].(object)
	var result object
	if item["call_id"] != "undo" || json.Unmarshal([]byte(item["output"].(string)), &result) != nil || result["result"] != "ok" || result["timer_id"] != id {
		t.Fatalf("wrong cancellation: %v", item)
	}
}
