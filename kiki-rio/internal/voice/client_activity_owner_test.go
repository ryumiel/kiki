package voice

import (
	"context"
	"encoding/json"
	"errors"
	"net"
	"slices"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

type ownerFixturePeer struct {
	peer
	conversation any
	publication  any
	voiceState   object
	next         int
	activityID   string
}

func attachOwnerFixture(t *testing.T, ln net.Listener, observer bool) *ownerFixturePeer {
	t.Helper()
	return attachActivityFixture(t, ln, observer, true)
}

func attachActivityFixture(t *testing.T, ln net.Listener, observer, tasks bool, extraFeatures ...string) *ownerFixturePeer {
	t.Helper()
	conn, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	if err := conn.SetDeadline(time.Now().Add(6 * time.Second)); err != nil {
		t.Fatal(err)
	}
	p := &ownerFixturePeer{peer: upgradePeer(t, conn), next: 3, activityID: "synthetic_drill"}
	features := []string{capabilityFeature, voiceHandoffFeature, activityFeature, clientActivityFeature, clientActivityOwnerFeature, clientActivityOutputFeature}
	features = append(features, extraFeatures...)
	if observer {
		features = append(features, clientActivityObserverFeature)
	}
	p.send(object{"type": "hello", "request_id": 1, "version": 4, "optional_features": features})
	hello := p.read("hello_reply")
	negotiated := hello["optional_features"].([]any)
	if slices.Contains(negotiated, any(clientActivityOwnerFeature)) != tasks ||
		slices.Contains(negotiated, any(clientActivityOutputFeature)) != tasks ||
		slices.Contains(negotiated, any(clientActivityObserverFeature)) != observer ||
		slices.Contains(negotiated, any(clientActivityModelAudioFeature)) != slices.Contains(extraFeatures, clientActivityModelAudioFeature) {
		t.Fatal("unexpected owner task or observer support", hello)
	}
	p.conversation = p.until("conversation_ready", nil)["conversation_id"]
	p.send(object{"type": capabilityPublish, "context": object{}, "request_id": 2, "capabilities": []object{}})
	p.voiceState = p.until(voiceStateType, nil)
	p.publication = p.until("capability_publish_reply", object{"request_id": float64(2)})["publication_id"]
	return p
}

func (p *ownerFixturePeer) until(kind string, fields object) object {
	return p.untilWithout(kind, fields)
}

func (p *ownerFixturePeer) untilWithout(kind string, fields object, forbidden ...string) object {
	p.t.Helper()
	for {
		line, err := p.readRaw()
		if err != nil {
			p.t.Fatalf("waiting for %s %v: %v", kind, fields, err)
		}
		var m object
		if err := json.Unmarshal(line, &m); err != nil {
			p.t.Fatal(err)
		}
		if slices.Contains(forbidden, m["type"].(string)) {
			p.t.Fatal("retired frame reached the peer", m)
		}
		matches := m["type"] == kind
		for k, v := range fields {
			matches = matches && m[k] == v
		}
		if matches {
			return m
		}
	}
}

func (p *ownerFixturePeer) request(op string, extra object) int {
	id := p.next
	p.next++
	m := object{"type": clientActivityRequest, "request_id": id, "op": op,
		"conversation_id": p.conversation, "activity_id": p.activityID, "definition_revision": "747261696e696e670000000000000001"}
	for k, v := range extra {
		m[k] = v
	}
	p.send(m)
	return id
}

func (p *ownerFixturePeer) admission() object {
	p.t.Helper()
	reg := p.answer(p.request("register", object{"publication_id": p.publication,
		"capability_ids": []string{}, "instructions": "Benign fixture", "driven": true}), "ok")
	selected := p.answer(p.request("select", object{"activity_revision": reg["activity_revision"]}), "ok")
	return p.answer(p.request("start", object{"activity_revision": selected["activity_revision"]}), "ok")
}

func (p *ownerFixturePeer) answer(id int, result string) object {
	p.t.Helper()
	reply := p.until("client_activity_reply", object{"request_id": float64(id)})
	if reply["result"] != result {
		p.t.Fatalf("owner request %d wanted %s: %v", id, result, reply)
	}
	return reply
}

func (p *ownerFixturePeer) startVoice() {
	p.send(object{"type": "media_ready", "request_id": 100, "ready": true})
	p.until("reply", object{"request_id": float64(100), "result": "ok"})
	p.send(object{"type": "start", "request_id": 101})
	p.until("reply", object{"request_id": float64(101), "result": "ok"})
}

func ownerMediaTask(media object, turn, text string) object {
	return object{"incarnation": media["incarnation"], "operation_id": media["operation_id"],
		"media_epoch": media["media_epoch"], "turn": turn, "text": text, "slow": false}
}

func TestClientActivityOwnerWireReceiptsAndReplacement(t *testing.T) {
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()

	late := make(chan struct{})
	started := make(chan struct{})
	advisory := make(chan struct{})
	advisoryStarted := make(chan struct{})
	defer func() {
		if late != nil {
			close(late)
		}
	}()
	service := serviceConfig{
		mode: "general",
		immediate: &responderProvider{respond: func(context.Context, []byte) ([]byte, error) {
			return nil, errors.New("unexpected public provider")
		}, slot: make(chan struct{}, 1)},
		activityFixtureTranscript: func([]byte) string { return "synthetic request" },
		activityModel: func(ctx context.Context, _ int, instructions, _ string, _ object, _ func(string) bool) (object, error) {
			if instructions == "delay advisory" {
				close(advisoryStarted)
				select {
				case <-advisory:
				case <-ctx.Done():
				}
				return nil, errors.New("synthetic advisory failure")
			}
			return object{"result": "fixture"}, nil
		},
		activitySpeech: func(_ context.Context, text string, _ bool) ([]byte, error) {
			if text == "late fixture" {
				close(started)
				<-late
			}
			return testPCM(48, 11), nil
		},
	}
	go func() { _ = serveTestVoice(ctx, &capabilityFixtureListener{Listener: ln}, service) }()
	owner := attachOwnerFixture(t, ln, false)
	mediaPeer := attachOwnerFixture(t, ln, false)
	start := owner.admission()
	owner.startVoice()
	media := owner.until("client_activity_fact", object{"event": "media", "incarnation": start["incarnation"]})
	request := owner.request("speak", ownerMediaTask(media, "0", "fixture briefing"))
	done := owner.until("output_done", nil)
	reply := owner.answer(request, "executed")
	output := reply["output"].(object)["output_id"]
	if output != done["output_id"] {
		t.Fatalf("reply bound wrong output: %v; %v", reply, done)
	}
	playback := object{"type": "playback", "operation_id": media["operation_id"],
		"output_id": output, "state": "playing", "played_samples": float64(1)}
	owner.send(playback)
	// A subsequent duplicate request proves the reader processed partial
	// playback, without allowing a receipt or additional synthesis.
	owner.send(object{"type": "heartbeat"})
	for {
		line, err := owner.readRaw()
		if err != nil {
			t.Fatal(err)
		}
		var frame object
		if err := json.Unmarshal(line, &frame); err != nil {
			t.Fatal(err)
		}
		if frame["type"] == "client_activity_fact" && frame["event"] == "played" {
			t.Fatal("partial playback earned credit", frame)
		}
		if frame["type"] == "heartbeat" {
			break
		}
	}
	playback["state"], playback["played_samples"] = "complete", done["final_samples"]
	owner.send(playback)
	ack := owner.until("client_activity_fact", object{"event": "played"})
	if ack["samples"] != done["final_samples"] || ack["request_id"] != float64(request) ||
		ack["output_id"] != output || ack["media_epoch"] != media["media_epoch"] {
		t.Fatal("incorrect owner receipt", ack)
	}
	owner.send(playback)
	owner.send(object{"type": "utterance_start", "request_id": 102, "operation_id": media["operation_id"],
		"utterance_id": 1, "interruption": object{"kind": "none"}})
	owner.until("reply", object{"request_id": float64(102), "result": "ok"})
	pcm := testPCM(48, 2)
	sendInputFrame(owner.peer, media["operation_id"], 1, 0, pcm)
	endInput(owner.peer, media["operation_id"], 103, 1, len(pcm)/2)
	turn := owner.until("client_activity_fact", object{"event": "turn"})
	if turn["text"] != "synthetic request" {
		t.Fatal("did not receive final input fact", turn)
	}
	model := object{"incarnation": media["incarnation"], "operation_id": media["operation_id"], "media_epoch": media["media_epoch"],
		"turn": turn["turn"], "input": turn["text"], "schema": object{"type": "object", "properties": object{}},
		"lane": "advisory", "instructions": "delay advisory"}
	advice := owner.request("model", model)
	select {
	case <-advisoryStarted:
	case <-time.After(time.Second):
		t.Fatal("advisory work did not start")
	}
	model["lane"], model["instructions"] = "primary", "fixture primary"
	owner.answer(owner.request("model", model), "executed")
	close(advisory)
	owner.answer(advice, "unavailable")
	voice := mediaPeer.voiceState
	mediaPeer.send(object{"type": voiceSelect, "request_id": 200, "conversation_id": owner.conversation,
		"voice_revision": voice["voice_revision"]})
	mediaPeer.until(voiceSelectReply, object{"result": "ok"})
	owner.until("client_activity_fact", object{"event": "media", "incarnation": start["incarnation"], "operation_id": nil})
	owner.answer(owner.request("speak", ownerMediaTask(media, "0", "old media")), "stale")
	mediaPeer.send(object{"type": "media_ready", "request_id": 201, "ready": true})
	mediaPeer.until("reply", object{"request_id": float64(201), "result": "ok"})
	second := owner.until("client_activity_fact", object{"event": "media", "incarnation": start["incarnation"]})
	if second["media_epoch"] == media["media_epoch"] {
		t.Fatal("handoff reused media authority")
	}
	lateID := owner.request("speak", ownerMediaTask(second, "0", "late fixture"))
	select {
	case <-started:
	case <-ctx.Done():
		t.Fatal("speech was not admitted")
	case <-time.After(time.Second):
		t.Fatal("speech did not start")
	}
	owner.answer(owner.request("end", object{"incarnation": start["incarnation"]}), "ok")
	restarted := owner.admission()
	if restarted["incarnation"] == start["incarnation"] {
		t.Fatal("fresh Start reused owner identity")
	}
	owner.answer(owner.request("speak", ownerMediaTask(second, "0", "old owner")), "stale")
	close(late)
	owner.answer(lateID, "stale")
	late = nil
	owner.c.Close()
	mediaPeer.until("activity_state", object{"selection": nil,
		"activity_revision": "6", "unavailable_client_activity": "synthetic_drill"})
	next := mediaPeer.admission()
	if next["incarnation"] == restarted["incarnation"] {
		t.Fatal("replacement inherited the old drill")
	}
}

func activityOwnerFixtureConfig() serviceConfig {
	return serviceConfig{
		mode: "general",
		immediate: &responderProvider{respond: func(context.Context, []byte) ([]byte, error) {
			return nil, errors.New("unexpected public provider")
		}, slot: make(chan struct{}, 1)},
		activityFixtureTranscript: func([]byte) string { return "synthetic request" },
		activityModel: func(context.Context, int, string, string, object, func(string) bool) (object, error) {
			return object{"result": "fixture"}, nil
		},
		activitySpeech: func(context.Context, string, bool) ([]byte, error) {
			return testPCM(48, 11), nil
		},
	}
}

func startActivityOwnerFixture(t *testing.T, cfg serviceConfig) net.Listener {
	t.Helper()
	return startActivityOwnerFixtureOnEnrollment(t, cfg, nil)
}

func TestClientActivityRegistersSeventeenCapabilities(t *testing.T) {
	owner := attachOwnerFixture(t, startActivityOwnerFixture(t, activityOwnerFixtureConfig()), false)
	tools := fixtureTools("activity_read_", 17, true)
	var ids []string
	for _, tool := range tools {
		entry := tool.(object)
		entry["activity_scoped"] = true
		ids = append(ids, entry["id"].(string))
	}
	owner.send(object{"type": capabilityPublish, "context": object{}, "request_id": 90, "capabilities": tools})
	reply := owner.until("capability_publish_reply", object{"request_id": float64(90)})
	if reply["result"] != "ok" {
		t.Fatal(reply)
	}
	owner.answer(owner.request("register", object{"publication_id": reply["publication_id"],
		"capability_ids": ids, "instructions": "Use the fixture tools.", "driven": true}), "ok")
}

func TestClientActivityOwnerGuardedRegistrationAndRemoteEnd(t *testing.T) {
	listener := startActivityOwnerFixture(t, activityOwnerFixtureConfig())
	owner := attachOwnerFixture(t, listener, false)
	media := attachOwnerFixture(t, listener, false)
	start := owner.admission()
	for _, check := range []struct{ revision, result string }{
		{"0", "stale"},
		{start["activity_revision"].(string), "already_selected"},
	} {
		request := owner.request("register", object{"publication_id": owner.publication, "driven": true,
			"capability_ids": []string{}, "instructions": "Synthetic replacement", "activity_revision": check.revision,
			"activity_id": "synthetic-module"})
		owner.answer(request, check.result)
	}
	media.send(object{"type": activityRequest, "request_id": 91, "op": "end",
		"conversation_id": media.conversation, "activity_revision": start["activity_revision"], "activity": "synthetic_drill"})
	media.until("activity_reply", object{"request_id": float64(91), "result": "ok"})
	owner.until("activity_state", object{"selection": nil, "activity_revision": "3"})
	fresh := owner.admission()
	if fresh["incarnation"] == start["incarnation"] {
		t.Fatal("remote End did not retire the original activity")
	}
}

func TestClientActivityOwnerRequiredForVoiceStart(t *testing.T) {
	config := activityOwnerFixtureConfig()
	config.requiredActivity = "synthetic_drill"
	listener := startActivityOwnerFixture(t, config)
	voice := attachOwnerFixture(t, listener, false)
	owner := attachOwnerFixture(t, listener, true)

	assertDenied := func(id int) {
		t.Helper()
		voice.send(object{"type": "media_ready", "request_id": id, "ready": true})
		voice.until("reply", object{"request_id": float64(id), "result": "ok"})
		voice.send(object{"type": "start", "request_id": id + 1})
		voice.until("reply", object{"request_id": float64(id + 1), "result": "not_ready",
			"reason": "activity_owner_required", "operation_id": nil})
	}
	assertDenied(30)
	owner.answer(owner.request("register", object{"publication_id": owner.publication,
		"capability_ids": []string{}, "instructions": "Unrelated fixture", "driven": true,
		"activity_id": "unrelated-activity"}), "unavailable")
	started := owner.admission()
	voice.startVoice()
	owner.until("client_activity_fact", object{"event": "media", "incarnation": started["incarnation"]})

	if err := owner.c.Close(); err != nil {
		t.Fatal(err)
	}
	voice.until("activity_state", object{"selection": nil, "unavailable_client_activity": "synthetic_drill"})
	assertDenied(32)

	replacement := attachOwnerFixture(t, listener, true)
	fresh := replacement.admission()
	if fresh["incarnation"] == started["incarnation"] {
		t.Fatal("replacement inherited the retired drill")
	}
	voice.startVoice()
}

func TestProtectedRealtimeDoesNotFallBackAfterActivityOwnerLoss(t *testing.T) {
	config := activityOwnerFixtureConfig()
	config.clientPolicy = true
	listener := startActivityOwnerFixture(t, config)
	voice := attachOwnerFixture(t, listener, false)
	owner := attachOwnerFixture(t, listener, true)
	registered := owner.answer(owner.request("register", object{"publication_id": owner.publication,
		"capability_ids": []string{}, "instructions": "Fixture activity", "driven": true}), "ok")
	selected := owner.answer(owner.request("select", object{"activity_revision": registered["activity_revision"]}), "ok")
	assertUnavailable := func(id int) {
		t.Helper()
		voice.send(object{"type": "media_ready", "request_id": id, "ready": true})
		voice.until("reply", object{"request_id": float64(id), "result": "ok"})
		voice.send(object{"type": "start", "request_id": id + 1})
		voice.until("reply", object{"request_id": float64(id + 1), "result": "not_ready",
			"reason": "activity_unavailable", "operation_id": nil})
	}
	assertUnavailable(28)
	initial := owner.answer(owner.request("start", object{"activity_revision": selected["activity_revision"]}), "ok")
	voice.startVoice()
	owner.until("client_activity_fact", object{"event": "media", "incarnation": initial["incarnation"]})
	if err := owner.c.Close(); err != nil {
		t.Fatal(err)
	}
	voice.until("activity_state", object{"selection": nil, "unavailable_client_activity": owner.activityID})
	assertUnavailable(30)

	replacement := attachOwnerFixture(t, listener, true)
	fresh := replacement.admission()
	if fresh["incarnation"] == initial["incarnation"] {
		t.Fatal("new activity owner inherited the retired incarnation")
	}
	voice.startVoice()
	replacement.until("client_activity_fact", object{"event": "media", "incarnation": fresh["incarnation"]})
}

func TestProtectedRealtimeFencesGeneralCaptureAcrossActivitySelection(t *testing.T) {
	for _, name := range []string{"ordinary", "driven"} {
		t.Run(name, func(t *testing.T) {
			config := activityOwnerFixtureConfig()
			config.clientPolicy = true
			listener := startActivityOwnerFixture(t, config)
			voice := attachActivityFixture(t, listener, false, true, baseDefinitionFeature)
			owner := attachOwnerFixture(t, listener, name == "driven")
			baseRequest(voice.peer, voice.conversation, 12, "register", "ok",
				object{"definition": baseDefinitionFixture("", "")})
			voice.startVoice()
			active := voice.until("status", object{"reason": "operation_started"})["operation_id"]

			registration := object{"publication_id": owner.publication,
				"capability_ids": []string{}, "instructions": "Fixture activity"}
			if name == "driven" {
				registration["driven"] = true
			} else {
				owner.activityID = "workspace-fixture"
			}
			registered := owner.answer(owner.request("register", registration), "ok")
			owner.answer(owner.request("select", object{"activity_revision": registered["activity_revision"]}), "ok")
			assertUnavailable := func(id int) {
				t.Helper()
				voice.send(object{"type": "utterance_start", "request_id": id, "operation_id": active,
					"utterance_id": 1, "interruption": object{"kind": "none"}})
				voice.until("reply", object{"request_id": float64(id), "result": "not_ready",
					"reason": "activity_unavailable"})
			}
			assertUnavailable(13)
			if err := owner.c.Close(); err != nil {
				t.Fatal(err)
			}
			voice.until("activity_state", object{"selection": nil, "unavailable_client_activity": owner.activityID})
			assertUnavailable(14)
		})
	}
}

type activityRevocationListener struct {
	net.Listener
	ownerRevoked <-chan struct{}
	legacyMedia  bool
	accepted     byte
}

func (l *activityRevocationListener) Accept() (net.Conn, error) {
	conn, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	l.accepted++
	var revoked <-chan struct{} = l.ownerRevoked
	if l.accepted > 1 {
		revoked = make(chan struct{})
	}
	return capabilityFixtureConn{
		sharedFixtureConn: sharedFixtureConn{Conn: conn, legacy: l.legacyMedia && l.accepted == 2},
		device:            [16]byte{l.accepted},
		revoked:           revoked,
	}, nil
}

func TestClientActivityOwnerRevocationFencesAdmittedProviderWrite(t *testing.T) {
	t.Run("shared media", func(t *testing.T) { testActivityOwnerRevocation(t, false) })
	t.Run("legacy media", func(t *testing.T) { testActivityOwnerRevocation(t, true) })
}

func testActivityOwnerRevocation(t *testing.T, legacyMedia bool) {
	t.Helper()
	revoked := make(chan struct{})
	writeEntered, resumeWrite := make(chan struct{}), make(chan struct{})
	actorHeld, resumeActor := make(chan struct{}), make(chan struct{})
	defer close(resumeActor)
	defer close(resumeWrite)
	dispatched := make(chan bool, 1)
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &activityRevocationListener{Listener: ln, ownerRevoked: revoked, legacyMedia: legacyMedia}
	}, nil, func(cfg *serviceConfig) {
		fixture := activityOwnerFixtureConfig()
		cfg.activityModel, cfg.activitySpeech = fixture.activityModel, fixture.activitySpeech
		observeDispatch(cfg, providerAppend, dispatched)
		cfg.beforeProviderWrite = func(ctx context.Context, id providerActionID) bool {
			if id.kind == providerAppend {
				close(writeEntered)
				select {
				case <-ctx.Done():
					return false
				case <-resumeWrite:
				}
			}
			return true
		}
		cfg.afterVoiceCommand = func(command command) {
			if command.kind == "heartbeat" {
				close(actorHeld)
				<-resumeActor
			}
		}
	})
	owner := attachOwnerFixture(t, f.ln, true)
	owner.activityID = "workspace_review"
	owner.admission()

	var voice *ownerFixturePeer
	if legacyMedia {
		conn, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { conn.Close() })
		if err := conn.SetDeadline(time.Now().Add(6 * time.Second)); err != nil {
			t.Fatal(err)
		}
		voice = &ownerFixturePeer{peer: upgradePeer(t, conn)}
		voice.send(object{"type": "hello", "request_id": 1, "version": 4})
		voice.until("hello_reply", object{"result": "ok"})
	} else {
		voice = attachOwnerFixture(t, f.ln, false)
	}
	voice.startVoice()
	f.watch(f.peers)
	status := voice.until("status", object{"provider": "ready"})
	op := status["operation_id"]
	voice.send(object{"type": "utterance_start", "request_id": 102, "operation_id": op,
		"utterance_id": 1, "interruption": object{"kind": "none"}})
	voice.until("reply", object{"request_id": float64(102), "result": "ok"})
	sendInputFrame(voice.peer, op, 1, 0, testPCM(48, 11))
	select {
	case <-writeEntered:
	case <-f.ctx.Done():
		t.Fatal("append never reached the provider writer")
	}
	voice.send(object{"type": "heartbeat"})
	select {
	case <-actorHeld:
	case <-f.ctx.Done():
		t.Fatal("voice actor did not reach the fixture barrier")
	}
	close(revoked)
	resumeWrite <- struct{}{}
	if awaitTestValue(t, f.ctx, dispatched) {
		t.Fatal("revoked write crossed the provider dispatch fence")
	}
	f.noCreate()
	resumeActor <- struct{}{}
	owner.until("activity_state", object{"selection": nil, "unavailable_client_activity": owner.activityID})
}

func TestClientActivityOwnerRevocationFencesTransportClaim(t *testing.T) {
	revoked := make(chan struct{})
	p := &voiceAttachment{capabilityEnrollment: capabilityEnrollment{device: [16]byte{1}, revoked: revoked}}
	op := voiceOperation{activityOwner: &clientActivity{ctx: t.Context(),
		definition: &clientActivityDefinition{publication: &capabilityPublication{peer: p}}}}
	dispatch := &providerDispatch{}
	if !op.activityAuthorized() {
		t.Fatal("fixture owner not authorized before provider frame preparation")
	}
	dispatch.requireAuthorization(op.activityAuthorized)
	now := time.Now()
	action := providerAction{
		providerActionID: providerActionID{kind: providerCommit},
		dispatch:         dispatch,
		cutoff: inputCutoff{at: now.Add(time.Second), now: func() time.Time {
			close(revoked)
			return now
		}},
	}
	if started, err := claimRealtimeResponse(action, false); started || !errors.Is(err, context.Canceled) {
		t.Fatalf("revoked owner reached the transport claim: started=%t err=%v", started, err)
	}
	if dispatch.started() || dispatch.start() {
		t.Fatal("revoked dispatch became claimable")
	}
}

func TestClientActivityOwnerInterruptedFirstFrameClaimsLateProgress(t *testing.T) {
	claimed, send, written, settle := make(chan struct{}), make(chan struct{}), make(chan struct{}), make(chan struct{})
	allowSend, allowSettle := sync.OnceFunc(func() { close(send) }), sync.OnceFunc(func() { close(settle) })
	defer allowSend()
	defer allowSettle()
	pressed, playing := make(chan struct{}, 1), make(chan struct{}, 1)
	fixture := newRealtimeFixtureWithConfig(t, func(listener net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: &reproClaimedPCMListener{
			Listener: listener, claimed: claimed, send: send, written: written, settle: settle,
		}}
	}, nil, func(cfg *serviceConfig) {
		base := activityOwnerFixtureConfig()
		cfg.activityModel, cfg.activitySpeech = base.activityModel, base.activitySpeech
		cfg.afterVoiceCommand = func(command command) {
			switch command.kind {
			case "utterance_start":
				pressed <- struct{}{}
			case "playback":
				playing <- struct{}{}
			}
		}
	})
	owner := attachOwnerFixture(t, fixture.ln, false)
	owner.admission()
	owner.startVoice()
	fixture.watch(fixture.peers)
	media := owner.until("client_activity_fact", object{"event": "media"})
	op := media["operation_id"]
	owner.request("speak", ownerMediaTask(media, "0", "Synthetic first phrase"))
	awaitActivityTiming(t, fixture.ctx, claimed, "the first PCM writer claim")
	stopAndStart(owner.peer, op, 103, 1, noStopReport())
	awaitActivityTiming(t, fixture.ctx, pressed, "stop before first PCM publication")
	allowSend()
	first := owner.until("output_audio", nil)
	awaitActivityTiming(t, fixture.ctx, written, "PCM write before accounting")
	owner.send(object{"type": "playback", "operation_id": op, "output_id": first["output_id"],
		"state": "playing", "played_samples": 1})
	awaitActivityTiming(t, fixture.ctx, playing, "late progress before writer accounting")
	allowSettle()
	owner.until("reply", object{"request_id": float64(103), "result": "ok"})
	owner.send(object{"type": "heartbeat"})
	owner.untilWithout("heartbeat", nil, "output_audio", "output_done")
}

type unauthorizedActivityPCMConn struct{ net.Conn }

func (unauthorizedActivityPCMConn) SetWriteDeadline(time.Time) error {
	return errors.New("revoked owner attempted a queued PCM write")
}

func TestClientActivityOwnerRevocationFencesQueuedPCM(t *testing.T) {
	revoked := make(chan struct{})
	owner := &voiceAttachment{capabilityEnrollment: capabilityEnrollment{revoked: revoked}}
	activity := &clientActivity{ctx: t.Context(), definition: &clientActivityDefinition{
		publication: &capabilityPublication{peer: owner},
	}}
	output := &clientActivityOutput{activity: activity}
	audio := &deliveryPCM{pcm: testPCM(48, 11), state: &deliveryState{activityOutput: output}}
	close(revoked)
	if err := writeAudio(unauthorizedActivityPCMConn{}, &deliveryEpoch{}, audio); err != nil {
		t.Fatal(err)
	}
}

func startActivityOwnerFixtureOnEnrollment(t *testing.T, cfg serviceConfig, enrollment *capabilityEnrollment) net.Listener {
	t.Helper()
	socket, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { socket.Close() })
	ln := &capabilityFixtureListener{Listener: socket, enrollment: enrollment}
	t.Cleanup(startTestVoice(t, t.Context(), func(ctx context.Context) error { return serveTestVoice(ctx, ln, cfg) }))
	return ln
}

func TestClientActivityOwnerEndFencesQueuedWork(t *testing.T) {
	for _, point := range []string{"model adapter claim", "speech adapter claim", "pcm writer"} {
		t.Run(point, func(t *testing.T) {
			ready := make(chan struct{}, 1)
			release := make(chan struct{})
			hold := func() {
				select {
				case ready <- struct{}{}:
				default:
				}
				select {
				case <-release:
				case <-t.Context().Done():
				}
			}
			cfg := activityOwnerFixtureConfig()
			var calls atomic.Int32
			cfg.activityModel = func(context.Context, int, string, string, object, func(string) bool) (object, error) {
				calls.Add(1)
				return object{"fixture": true}, nil
			}
			cfg.activitySpeech = func(context.Context, string, bool) ([]byte, error) {
				calls.Add(1)
				return testPCM(48, 11), nil
			}
			if point != "pcm writer" {
				cfg.beforeActivityDispatch = hold
			} else {
				cfg.beforeActivityPCM = hold
			}
			ln := startActivityOwnerFixture(t, cfg)
			defer func() {
				select {
				case <-release:
				default:
					close(release)
				}
			}()
			owner := attachOwnerFixture(t, ln, true)
			if owner.voiceState["role"] != "paused" {
				t.Fatal("owner observer claimed the media slot", owner.voiceState)
			}
			media := attachOwnerFixture(t, ln, false)
			if media.voiceState["role"] != "owner" {
				t.Fatal("independent media peer was not admitted", media.voiceState)
			}
			started := owner.admission()
			media.startVoice()
			turn := owner.until("client_activity_fact", object{"event": "media", "incarnation": started["incarnation"]})
			var request int
			if point == "model adapter claim" {
				media.send(object{"type": "utterance_start", "request_id": 102, "operation_id": turn["operation_id"], "utterance_id": 1,
					"interruption": object{"kind": "none"}})
				media.until("reply", object{"request_id": float64(102), "result": "ok"})
				pcm := testPCM(48, 11)
				sendInputFrame(media.peer, turn["operation_id"], 1, 0, pcm)
				endInput(media.peer, turn["operation_id"], 103, 1, len(pcm)/2)
				final := owner.until("client_activity_fact", object{"event": "turn"})
				request = owner.request("model", object{"incarnation": turn["incarnation"], "operation_id": turn["operation_id"], "media_epoch": turn["media_epoch"],
					"turn": final["turn"], "lane": "primary", "instructions": "fixture", "input": final["text"], "schema": object{"type": "object", "properties": object{}}})
			} else {
				request = owner.request("speak", ownerMediaTask(turn, "0", "queued fixture speech"))
			}
			select {
			case <-ready:
			case <-time.After(time.Second):
				t.Fatal("job did not reach designated dispatch gate")
			}
			if point == "pcm writer" {
				owner.answer(request, "executed")
			}
			owner.answer(owner.request("end", object{"incarnation": started["incarnation"]}), "ok")
			replacement := owner.admission()
			if replacement["incarnation"] == started["incarnation"] {
				t.Fatal("End reused original incarnation")
			}
			close(release)
			if point != "pcm writer" {
				owner.answer(request, "stale")
				if calls.Load() != 0 {
					t.Fatal("old adapter work dispatched")
				}
			}
			media.send(object{"type": "heartbeat"})
			media.untilWithout("heartbeat", nil, "output_audio", "output_done")
		})
	}
}

func TestClientActivityObserverSharesEnrollmentWithoutTakingPublication(t *testing.T) {
	for _, first := range []string{"media", "observer"} {
		t.Run(first, func(t *testing.T) {
			enrollment := &capabilityEnrollment{device: [16]byte{1}, revoked: make(chan struct{})}
			ln := startActivityOwnerFixtureOnEnrollment(t, activityOwnerFixtureConfig(), enrollment)
			var primary, observer *ownerFixturePeer
			if first == "observer" {
				observer = attachOwnerFixture(t, ln, true)
				primary = attachOwnerFixture(t, ln, false)
			} else {
				primary = attachOwnerFixture(t, ln, false)
				observer = attachOwnerFixture(t, ln, true)
			}
			if primary.voiceState["role"] != "owner" || observer.voiceState["role"] == "owner" {
				t.Fatal("roles competed for voice", primary.voiceState, observer.voiceState)
			}
			publish := func(p *ownerFixturePeer, result string) {
				p.send(object{"type": capabilityPublish, "request_id": 71, "capabilities": []object{},
					"context": object{"device": "Fixture device"}})
				p.until("capability_publish_reply", object{"request_id": float64(71), "result": result})
			}
			publish(primary, "ok")
			publish(observer, "invalid")
			started := observer.admission()
			primary.c.Close()
			replacement := attachOwnerFixture(t, ln, false)
			publish(replacement, "ok")
			observer.answer(observer.request("end", object{"incarnation": started["incarnation"]}), "ok")

			retired := observer.admission()
			newObserver := attachOwnerFixture(t, ln, true)
			publish(replacement, "ok")
			if newObserver.admission()["incarnation"] == retired["incarnation"] {
				t.Fatal("replacement observer inherited the prior drill")
			}
		})
	}
}

func TestClientActivityObserverWithoutAdaptersCannotClaimMedia(t *testing.T) {
	cfg := activityOwnerFixtureConfig()
	cfg.activityModel = nil
	ln := startActivityOwnerFixture(t, cfg)
	observer := attachActivityFixture(t, ln, true, false)
	if observer.voiceState["role"] != "paused" {
		t.Fatal("unsupported observer claimed the media slot", observer.voiceState)
	}
	observer.answer(observer.request("register", object{"publication_id": observer.publication,
		"capability_ids": []string{}, "instructions": "Benign fixture", "driven": true}), "unavailable")
	observer.c.Close()
	media := attachActivityFixture(t, ln, false, false)
	if media.voiceState["role"] != "owner" {
		t.Fatal("observer prevented ordinary media admission", media.voiceState)
	}
}

func TestClientActivityOwnerReportedFaultRetiresMatchingTurn(t *testing.T) {
	p := attachOwnerFixture(t, startActivityOwnerFixture(t, activityOwnerFixtureConfig()), false)
	p.admission()
	p.startVoice()
	media := p.until("client_activity_fact", object{"event": "media"})
	fault := object{"incarnation": media["incarnation"], "operation_id": media["operation_id"],
		"media_epoch": media["media_epoch"], "turn": "1"}
	p.answer(p.request("fault", fault), "stale")
	fault["turn"] = "0"
	id := p.request("fault", fault)
	p.untilWithout("activity_state", object{"selection": nil, "unavailable_client_activity": "synthetic_drill"}, "output_audio", "output_done")
	p.answer(id, "ok")
	p.admission()
}

func TestClientActivityOwnerFailedSpeechRetiresDrill(t *testing.T) {
	cfg := activityOwnerFixtureConfig()
	cfg.activitySpeech = func(context.Context, string, bool) ([]byte, error) {
		return nil, errors.New("synthesis unavailable in fixture")
	}
	p := attachOwnerFixture(t, startActivityOwnerFixture(t, cfg), false)
	initial := p.admission()
	p.startVoice()
	media := p.until("client_activity_fact", object{"event": "media"})
	p.answer(p.request("speak", ownerMediaTask(media, "0", "fixture")), "unavailable")
	p.untilWithout("activity_state", object{"selection": nil, "unavailable_client_activity": "synthetic_drill"}, "output_audio", "output_done")
	fresh := p.admission()
	if initial["incarnation"] == fresh["incarnation"] {
		t.Fatal("a new Start inherited the failed drill")
	}
}

func TestClientActivityOwnerPlaybackDeadlineRetiresIncompleteOutput(t *testing.T) {
	for _, tc := range []struct{ activity, reason string }{
		{"synthetic_drill", "activity_playback_unavailable"},
		{"workspace-playback", "activity_playback_unavailable"},
	} {
		t.Run(tc.activity, func(t *testing.T) {
			cfg := activityOwnerFixtureConfig()
			clock := newInterruptionClock()
			cfg.activityPlaybackNow = clock.now
			cfg.activityPlaybackTimer = func(duration time.Duration) (<-chan time.Time, func()) {
				if duration != 60*time.Second {
					t.Error("incorrect activity delivery deadline", duration)
				}
				return clock.tick, func() {}
			}
			p := attachOwnerFixture(t, startActivityOwnerFixture(t, cfg), false)
			p.activityID = tc.activity
			initial := p.admission()
			p.startVoice()
			media := p.until("client_activity_fact", object{"event": "media"})
			id := p.request("speak", ownerMediaTask(media, "0", "synthetic briefing"))
			done := p.until("output_done", nil)
			p.answer(id, "executed")
			p.send(object{"type": "playback", "operation_id": media["operation_id"],
				"output_id": done["output_id"], "state": "playing", "played_samples": 1})
			p.send(object{"type": "heartbeat"})
			p.until("heartbeat", nil)
			clock.nanos.Add(int64(60 * time.Second))
			clock.tick <- clock.now()
			p.until("output_abort", object{"reason": tc.reason})
			p.untilWithout("activity_state", object{"selection": nil, "unavailable_client_activity": tc.activity}, "client_activity_fact")
			p.send(object{"type": "playback", "operation_id": media["operation_id"], "output_id": done["output_id"],
				"state": "complete", "played_samples": done["final_samples"]})
			p.send(object{"type": "heartbeat"})
			p.untilWithout("heartbeat", nil, "client_activity_fact", "output_audio", "output_done")
			if p.admission()["incarnation"] == initial["incarnation"] {
				t.Fatal("fresh Start reused the expired activity")
			}
		})
	}
}

func TestClientActivityOwnerRequiredVoiceLossRequiresFreshStart(t *testing.T) {
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(cfg *serviceConfig) {
		owner := activityOwnerFixtureConfig()
		cfg.activityModel, cfg.activitySpeech = owner.activityModel, owner.activitySpeech
	})
	p := attachOwnerFixture(t, f.ln, false)
	initial := p.admission()
	p.startVoice()
	f.watch(f.peers)
	media := p.until("client_activity_fact", object{"event": "media"})
	id := p.request("speak", ownerMediaTask(media, "0", "synthetic briefing"))
	done := p.until("output_done", nil)
	p.answer(id, "executed")
	p.send(object{"type": "playback", "operation_id": media["operation_id"],
		"output_id": done["output_id"], "state": "complete", "played_samples": done["final_samples"]})
	p.until("client_activity_fact", object{"event": "played", "request_id": float64(id)})
	if err := f.wire.CloseNow(); err != nil {
		t.Fatal(err)
	}
	p.until("activity_state", object{"selection": nil, "unavailable_client_activity": "synthetic_drill"})
	if p.admission()["incarnation"] == initial["incarnation"] {
		t.Fatal("fresh Start reused the retired drill")
	}
}

func TestClientActivityOwnerRejectsDigitalSilenceBeforeProviderCommit(t *testing.T) {
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(cfg *serviceConfig) {
		owner := activityOwnerFixtureConfig()
		cfg.activityModel, cfg.activitySpeech = owner.activityModel, owner.activitySpeech
	})
	p := attachOwnerFixture(t, f.ln, false)
	p.admission()
	p.startVoice()
	f.watch(f.peers)
	media := p.until("client_activity_fact", object{"event": "media"})
	op := media["operation_id"]
	p.send(object{"type": "utterance_start", "request_id": 102, "operation_id": op,
		"utterance_id": 1, "interruption": object{"kind": "none"}})
	p.until("reply", object{"request_id": float64(102), "result": "ok"})
	const samples = 2400
	pcm := make([]byte, samples*2)
	for start := 0; start < len(pcm); start += maxFrame * 2 {
		sendInputFrame(p.peer, op, 1, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
		f.wsCommand("input_audio_buffer.append")
	}
	endInput(p.peer, op, 103, 1, samples)
	p.untilWithout("reply", object{"request_id": float64(103), "result": "not_ready"}, "client_activity_fact")
	f.wsCommand("input_audio_buffer.clear")
	f.provider(f.cleared())
	f.provider(pilotFinal("unowned-silence", fixtureTrainingInitial))
	f.wsBarrier()
	p.send(object{"type": "heartbeat"})
	p.untilWithout("heartbeat", nil, "client_activity_fact", "output_audio", "output_done")
}

func TestClientActivityOwnerOpenAIInterruptionSkipsProviderHistory(t *testing.T) {
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(cfg *serviceConfig) {
		owner := activityOwnerFixtureConfig()
		cfg.activityModel, cfg.activitySpeech = owner.activityModel, owner.activitySpeech
	})
	p := attachOwnerFixture(t, f.ln, false)
	p.admission()
	p.startVoice()
	f.watch(f.peers)
	media := p.until("client_activity_fact", object{"event": "media"})
	id := p.request("speak", ownerMediaTask(media, "0", "local fixture"))
	output := p.until("output_audio", nil)
	p.answer(id, "executed")
	op := media["operation_id"]
	stopAndStart(p.peer, op, 104, 1, estimatedStop(output["output_id"], 1))
	p.untilWithout("reply", object{"request_id": float64(104), "result": "ok"}, "output_audio")
	select {
	case command := <-f.commands:
		t.Fatalf("local speech interrupted through provider history: %v", command)
	default:
	}
}
