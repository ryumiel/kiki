package voice

import (
	"bufio"
	"context"
	"fmt"
	"net"
	"testing"
	"time"
)

func joinVoiceHandoff(t *testing.T, ln net.Listener, role string) (peer, object) {
	t.Helper()
	conn, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	if err := conn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	p.send(object{"type": "hello", "request_id": 1, "version": 3, "optional_features": []string{voiceHandoffFeature}})
	h := p.read("hello_reply")
	features, _ := h["optional_features"].([]any)
	if len(features) != 1 || features[0] != voiceHandoffFeature {
		t.Fatalf("voice handoff negotiation: %v", h)
	}
	p.read("status")
	snapshot := p.read("conversation_snapshot")
	p.read("conversation_ready")
	state := p.read(voiceStateType)
	if state["role"] != role || state["conversation_id"] != snapshot["conversation_id"] {
		t.Fatalf("expected %s for current conversation: %v", role, state)
	}
	return p, state
}

func selectVoiceRequest(ref object, request int) object {
	return object{
		"type": voiceSelect, "request_id": request,
		"conversation_id": ref["conversation_id"], "voice_revision": ref["voice_revision"],
	}
}

func TestSharedVoiceHandoffTransfersAndPauses(t *testing.T) {
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &sharedFixtureListener{Listener: ln}
	}, nil, func(*serviceConfig) {})
	a, first := joinVoiceHandoff(t, f.ln, "owner")
	b, observed := joinVoiceHandoff(t, f.ln, "observer")
	b.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	if got := b.read("reply"); got["result"] != "not_ready" {
		t.Fatalf("observer acquired voice from media readiness: %v", got)
	}
	b.send(selectVoiceRequest(observed, 3))
	selected := b.read(voiceStateType)
	if got := b.read(voiceSelectReply); got["result"] != "ok" || got["voice_revision"] != selected["voice_revision"] {
		t.Fatalf("unconfirmed voice selection: %v", got)
	}
	if got := a.read(voiceStateType); got["role"] != "observer" || got["voice_revision"] != selected["voice_revision"] {
		t.Fatalf("old owner not demoted: %v", got)
	}
	b.send(object{"type": "media_ready", "request_id": 4, "ready": true})
	b.reply(4)
	b.status(nil, false, false)
	a.send(selectVoiceRequest(first, 2))
	if got := a.read(voiceSelectReply); got["result"] != "stale" {
		t.Fatalf("outdated revision accepted: %v", got)
	}
	if err := b.c.Close(); err != nil {
		t.Fatal(err)
	}
	paused := a.read(voiceStateType)
	if paused["role"] != "paused" || paused["conversation_id"] != first["conversation_id"] {
		t.Fatalf("owner disconnect did not pause the same conversation: %v", paused)
	}
	c, _ := joinVoiceHandoff(t, f.ln, "paused")
	c.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	if got := c.read("reply"); got["result"] != "not_ready" {
		t.Fatalf("join resumed voice without selection: %v", got)
	}
	a.send(selectVoiceRequest(paused, 3))
	if got := a.read(voiceStateType); got["role"] != "owner" {
		t.Fatalf("explicit recovery failed: %v", got)
	}
	if got := a.read(voiceSelectReply); got["result"] != "ok" {
		t.Fatalf("explicit recovery not acknowledged: %v", got)
	}
}

func TestSharedVoiceHandoffRequiresCompatibleOwner(t *testing.T) {
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &sharedFixtureListener{Listener: ln}
	}, nil, func(*serviceConfig) {})
	a, ref := joinShared(t, f.ln, object{"type": "hello", "request_id": 1, "version": 3})
	expectSharedFrame(a, "conversation_ready", ref, "0")
	b, observed := joinVoiceHandoff(t, f.ln, "observer")
	b.send(selectVoiceRequest(observed, 2))
	if got := b.read(voiceSelectReply); got["result"] != "incompatible" {
		t.Fatalf("incompatible owner allowed handoff: %v", got)
	}
	a.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	a.reply(2)
	a.status(nil, false, false)
}

func TestSharedVoiceLegacyOwnerRecoversAndRefreshesExistingObserver(t *testing.T) {
	s := &voiceService{
		peers: make(map[*voiceAttachment]struct{}), retiring: make(map[*voiceAttachment]struct{}),
	}
	attach := func(upgraded bool, send func(object) error) *voiceAttachment {
		conn, remote := net.Pipe()
		t.Cleanup(func() { conn.Close(); remote.Close() })
		p := &voiceAttachment{
			attachment: &attachment{shared: true, send: send}, conn: conn,
			epoch: &deliveryEpoch{}, out: make(chan deliveryItem, 4),
		}
		if upgraded {
			s.negotiateVoiceHandoff(p, command{data: object{"optional_features": []any{voiceHandoffFeature}}})
		}
		s.peers[p] = struct{}{}
		s.admitSharedHello(p)
		p.hello = true
		return p
	}
	ignore := func(object) error { return nil }
	legacy := attach(false, ignore)
	departedObserver := attach(true, ignore)
	s.detach(departedObserver)
	s.detach(legacy)
	delete(s.retiring, legacy) // Detached writer has finished.
	recovered := attach(false, ignore)
	if s.current != recovered || s.voicePaused {
		t.Fatal("departed upgraded observer stranded legacy voice recovery")
	}

	var notices []object
	observer := attach(true, func(message object) error {
		notices = append(notices, message)
		return nil
	})
	before := s.voiceState(observer)
	revision := s.voiceRevision
	s.detach(recovered)
	delete(s.retiring, recovered)
	if len(notices) != 1 || notices[0]["role"] != "paused" || notices[0]["voice_revision"] == before["voice_revision"] ||
		notices[0]["conversation_id"] != before["conversation_id"] || s.shared.seq != 0 || s.voicePaused ||
		s.voiceRevision != revision+1 {
		t.Fatalf("legacy departure did not publish the empty slot while keeping implicit recovery: %v", notices)
	}
	paused := notices[0]
	if err := s.restartShared(observer, command{data: object{
		"request_id": float64(2), "conversation_id": before["conversation_id"],
	}}); err != nil {
		t.Fatal(err)
	}
	if len(notices) != 4 || notices[1]["type"] != "conversation_event" || notices[2]["role"] != "paused" ||
		notices[2]["voice_revision"] != paused["voice_revision"] || notices[2]["conversation_id"] == before["conversation_id"] ||
		notices[3]["type"] != "conversation_restart_reply" || s.shared.seq != 1 {
		t.Fatalf("restart did not keep the observer's current empty-slot role: %v", notices)
	}
	next := attach(true, ignore)
	if s.current != next || len(notices) != 5 || s.voiceRevision != revision+2 {
		t.Fatalf("implicit owner selection did not notify the existing observer: %v", notices)
	}
	updated := notices[4]
	if updated["role"] != "observer" || updated["conversation_id"] != s.shared.id ||
		updated["voice_revision"] == paused["voice_revision"] || s.shared.seq != 1 {
		t.Fatalf("role update changed the shared cursor or used a stale revision: %v", updated)
	}
	request := selectVoiceRequest(updated, 2)
	request["request_id"] = float64(2)
	if err := s.selectVoice(observer, command{data: request}); err != nil {
		t.Fatal(err)
	}
	if s.current != observer || notices[len(notices)-1]["result"] != "ok" {
		t.Fatalf("refreshed observer could not select voice: %v", notices)
	}
}

func TestSharedVoiceHandoffLatePilotFinalIsHistoryOnlyOnce(t *testing.T) {
	for _, tc := range []struct {
		name       string
		disconnect bool
		saturated  bool
	}{
		{name: "direct handoff"},
		{name: "paused slot with a new commit", disconnect: true},
		{name: "paused slot at capacity", disconnect: true, saturated: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			testSharedVoiceLatePilotFinal(t, tc.disconnect, tc.saturated)
		})
	}
}

func testSharedVoiceLatePilotFinal(t *testing.T, disconnect, saturated bool) {
	attachment := func() *voiceAttachment {
		conn, remote := net.Pipe()
		t.Cleanup(func() { conn.Close(); remote.Close() })
		return &voiceAttachment{
			attachment: &attachment{shared: true, voiceHandoff: true, hello: true, send: func(object) error { return nil }},
			conn:       conn, epoch: &deliveryEpoch{}, out: make(chan deliveryItem, 4),
		}
	}
	old, next := attachment(), attachment()
	op := &voiceOperation{state: conversation{id: newConversationID()}, provider: &responderProvider{}}
	s := &voiceService{
		current: old, operation: op, peers: map[*voiceAttachment]struct{}{old: {}, next: {}},
		pilot:    &pilotTurn{origin: old, epoch: old.epoch, delivery: &deliveryEpoch{}, item: "old-item"},
		retiring: make(map[*voiceAttachment]struct{}),
	}
	s.shared.open()
	op.sharedID = s.shared.id
	if saturated {
		op.handoffPilotFinals = make(map[string]bool, maxRealtimeResponses)
		for n := 1; n < maxRealtimeResponses; n++ {
			op.handoffPilotFinals[fmt.Sprint(n)] = true
		}
	}
	if disconnect {
		s.detach(old)
		delete(s.retiring, old)
		if s.current != nil || !s.voicePaused || s.operation != op {
			t.Fatal("disconnect failed to preserve the paused operation")
		}
	}
	request := selectVoiceRequest(s.voiceState(next), 2)
	request["request_id"] = float64(2)
	if err := s.selectVoice(next, command{data: request}); err != nil {
		t.Fatal(err)
	}
	if s.current != next || s.pilot != nil {
		t.Fatal("retired pilot retained active input eligibility")
	}
	if saturated {
		if len(op.handoffPilotFinals) != maxRealtimeResponses {
			t.Fatal("paused owner departure did not reserve the last history slot")
		}
		next.ready = true
		next.session, s.state = &s.state, op.state
		var refused object
		next.send = func(message object) error { refused = message; return nil }
		s.handleReadCommand(readCommand{peer: next, cmd: command{
			kind: "utterance_start",
			data: object{"request_id": float64(9), "operation_id": op.state.id},
		}})
		if refused["result"] != "capacity" || refused["reason"] != "utterance_capacity" || s.input != nil {
			t.Fatalf("history saturation did not fence a new input: %v", refused)
		}
	}
	if !disconnect || saturated {
		s.receivePilotFinal(providerFact{item: "old-item", text: "late final"})
	}

	next.ready = true
	dispatch := &providerDispatch{}
	dispatch.start()
	s.input = &inputLease{origin: next, epoch: next.epoch, transition: providerCommit, transitionDispatch: dispatch}

	if disconnect && !saturated {
		s.receivePilotFinal(providerFact{item: "old-item", text: "late final"})
		if s.pilot != nil || s.generation != nil || len(s.input.provisional) != 0 {
			t.Fatal("the first late final entered the new commit or activated a provider turn")
		}
	}
	s.receivePilotFinal(providerFact{item: "old-item", text: "duplicate"})
	s.receivePilotFinal(providerFact{item: "new-item", text: "fresh final"})
	if text, ok := s.input.provisional["new-item"]; !ok || text != "fresh final" || len(s.input.provisional) != 1 {
		t.Fatalf("retired pilot reached the current provisional commit: %v", s.input.provisional)
	}
	history := s.shared.snapshot().history
	if len(history) != 1 {
		t.Fatalf("expected exactly one history record for the retired pilot: %v", history)
	}
	record := history[0]
	if record.id != op.sharedID || record.seq != 1 || record.payload["type"] != "transcript" ||
		record.payload["operation_id"] != op.state.id || record.payload["text"] != "late final" ||
		record.payload["speaker"] != "pilot" || record.payload["final"] != true {
		t.Fatalf("incorrect late-final history record: %v", record)
	}
}

func TestSharedVoiceHandoffBusyDoesNotQueueSelection(t *testing.T) {
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &sharedFixtureListener{Listener: ln}
	}, nil, func(*serviceConfig) {})
	a, first := joinVoiceHandoff(t, f.ln, "owner")
	b, observed := joinVoiceHandoff(t, f.ln, "observer")
	a.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	a.reply(2)
	a.status(nil, false, false)
	a.send(object{"type": "start", "request_id": 3})
	op := a.reply(3)["operation_id"]
	a.status(op, false, false)
	for _, client := range []peer{a, b} {
		expectSharedEvent(client, "conversation_event", first, "1", "state")
	}
	f.watch(f.peers)
	requestTurn(a, op, 4, 1, false)
	b.send(selectVoiceRequest(observed, 2))
	if got := b.read(voiceSelectReply); got["result"] != "busy_input" {
		t.Fatalf("active input admitted handoff: %v", got)
	}
	pcm := testPCM(17, 41)
	sendInputFrame(a, op, 1, 0, pcm)
	endInput(a, op, 5, 1, len(pcm)/2)
	f.commit(pcm)
	f.provider(f.committed("pilot-1"))
	f.provider(responseCreated("r1", f.responseCreate()))
	a.reply(5)
	f.provider(assistantItem("r1", "assistant-r1"))
	output := sendAnswer(f, a, op, 32, true)
	b.send(selectVoiceRequest(observed, 3))
	if got := b.read(voiceSelectReply); got["result"] != "busy_reply" {
		t.Fatalf("active reply admitted handoff: %v", got)
	}
	a.send(object{"type": "playback", "operation_id": op, "output_id": output, "played_samples": 32, "state": "complete"})
	a.status(op, false, false)
	heartbeat(b)
	b.send(selectVoiceRequest(observed, 3))
	if got := b.read(voiceSelectReply); got["result"] != "stale" {
		t.Fatalf("duplicate request admitted after idle: %v", got)
	}
	b.send(selectVoiceRequest(observed, 4))
	if got := b.read(voiceStateType); got["role"] != "owner" {
		t.Fatalf("fresh idle selection failed: %v", got)
	}
	if got := b.read(voiceSelectReply); got["result"] != "ok" {
		t.Fatalf("fresh idle selection not acknowledged: %v", got)
	}
}

func TestSharedVoicePromptsStayPinnedUntilConversationRestart(t *testing.T) {
	s := &voiceService{
		ctx: context.Background(),
		config: serviceConfig{
			mode: "general", immediate: &responderProvider{respond: DeterministicReply, slot: make(chan struct{}, 1)},
		},
	}
	s.shared.open()
	peer := &voiceAttachment{attachment: &attachment{
		session: &s.state, shared: true, voiceHandoff: true, send: func(object) error { return nil },
	}}
	start := func(general, dcs string) {
		t.Helper()
		cmd := command{data: object{"prompt_sets": object{
			"general": object{"user_profile": general}, "dcs": object{"ai_persona": dcs},
		}}}
		if err := s.startActive(peer, cmd, conversation{id: newConversationID()}); err != nil {
			t.Fatal(err)
		}
	}
	check := func(general, dcs string) {
		t.Helper()
		if s.state.prompts["user_profile"] != general || s.shared.promptSets["dcs"].(object)["ai_persona"] != dcs {
			t.Fatalf("wrong conversation prompt snapshot: %v", s.shared.promptSets)
		}
	}
	start("original General", "original DCS")
	check("original General", "original DCS")
	s.end()
	start("edited General", "edited DCS")
	check("original General", "original DCS")
	s.end()
	s.shared.restart()
	start("edited General", "edited DCS")
	check("edited General", "edited DCS")
	s.end()
	s.workers.Wait()
}

func TestSharedVoiceHandoffKeepsAnAlreadyBoundCapability(t *testing.T) {
	old := &voiceAttachment{
		attachment: &attachment{hello: true, voiceHandoff: true},
		epoch:      &deliveryEpoch{}, out: make(chan deliveryItem, 2),
	}
	next := &voiceAttachment{
		attachment: &attachment{hello: true, voiceHandoff: true},
		epoch:      &deliveryEpoch{}, out: make(chan deliveryItem, 2),
	}
	for _, p := range []*voiceAttachment{old, next} {
		p.send = func(message object) error { return p.enqueue(deliveryItem{message: message}) }
	}
	core := &coreContext{}
	op := &voiceOperation{origin: old, provider: &responderProvider{}, dcsActions: true, dcsCurrent: core}
	publication := &capabilityPublication{peer: old}
	call := &capabilityCall{selection: capabilitySelection{publication: publication}}
	s := &voiceService{
		peers:   map[*voiceAttachment]struct{}{old: {}, next: {}},
		current: old, operation: op, capabilityCalls: map[string]*capabilityCall{"1": call},
	}
	s.shared.open()
	if err := s.selectVoice(next, command{data: object{
		"request_id": float64(1), "conversation_id": s.shared.id, "voice_revision": "0",
	}}); err != nil {
		t.Fatal(err)
	}
	if s.current != next || s.operation != op || op.origin != old || !op.dcsActions || op.dcsCurrent != core {
		t.Fatal("voice selection rebound the operation instead of only the media attachment")
	}
	if got := s.capabilityCalls["1"]; got != call || got.selection.publication.peer != old {
		t.Fatal("voice selection rebound the already selected capability")
	}
}

func TestSharedVoiceHandoffContinuesTrainingAndFencesAssessment(t *testing.T) {
	for _, name := range []string{
		"assessment_before_select", "assessment_after_select", "paused_recovery",
		"coach_then_assessment_before_select", "coach_then_assessment_after_select",
	} {
		t.Run(name, func(t *testing.T) {
			newPeer := func() *voiceAttachment {
				p := &voiceAttachment{
					attachment: &attachment{hello: true, voiceHandoff: true},
					epoch:      &deliveryEpoch{},
					out:        make(chan deliveryItem, 8),
				}
				p.send = func(m object) error { return p.enqueue(deliveryItem{message: m}) }
				return p
			}
			a, b := newPeer(), newPeer()
			scene := newTrainingScene()
			provider := &trainingProvider{scene: scene, assessmentJobs: make(chan trainingAssessmentJob, 1)}
			op := &voiceOperation{origin: a, state: conversation{id: "operation"}, provider: provider}
			s := &voiceService{peers: map[*voiceAttachment]struct{}{a: {}, b: {}}, current: a, operation: op}
			s.shared.open()

			turn := func(p *voiceAttachment, n uint64) trainingTurnID {
				return trainingTurnID{Operation: op.state.id, Peer: fmt.Sprintf("%p", p), Epoch: p.epochID + 1, Turn: n}
			}
			deliver := func(id trainingTurnID, direction trainingDirection, output string) {
				t.Helper()
				r, err := scene.direct(id, direction, false)
				if err != nil {
					t.Fatal(err)
				}
				r, bound := scene.bindOutput(r, output)
				if !bound || !scene.delivered(r, trainingDelivery{ID: id, Output: output, Complete: true, Validated: true, Samples: 1, ExpectedSamples: 1}) {
					t.Fatalf("could not deliver %s", output)
				}
			}
			selectVoice := func(p *voiceAttachment, request int, revision, want string) {
				t.Helper()
				err := s.selectVoice(p, command{data: object{"request_id": float64(request), "conversation_id": s.shared.id, "voice_revision": revision}})
				if err != nil {
					t.Fatal(err)
				}
				var result any
				for len(p.out) > 0 {
					m := (<-p.out).message
					if m["type"] == voiceSelectReply {
						result = m["result"]
					}
				}
				if result != want {
					t.Fatalf("select result = %v, want %s", result, want)
				}
			}

			brief := turn(a, 1)
			if err := scene.begin(brief, "begin the drill", false); err != nil {
				t.Fatal(err)
			}
			deliver(brief, trainingDirection{Action: trainingBrief, Speaker: trainingInstructor}, "brief")
			attempt := turn(a, 2)
			if err := scene.begin(attempt, "ready for departure", true); err != nil {
				t.Fatal(err)
			}
			oldEpoch := a.epoch
			in := trainingInput{Operation: op, Peer: a, Epoch: oldEpoch, Turn: attempt.Turn, Item: "pilot-item"}
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			op.assessmentFinal, op.assessmentEpochCtx, op.assessmentEpochCancel = &in, ctx, cancel
			assessment := providerFact{kind: factTrainingAssessment, assessment: &trainingAssessmentResult{
				job: trainingAssessmentJob{input: in, id: attempt}, result: "correct",
			}}

			a.input = 1
			selectVoice(b, 1, "0", "busy_input")
			a.input = 0
			selectVoice(b, 2, "1", "stale")
			if s.current != a || scene.owner.Peer != attempt.Peer || scene.attempt.State != trainingPending ||
				op.assessmentFinal != &in || ctx.Err() != nil || oldEpoch.revoked.Load() {
				t.Fatal("rejected selection altered the active assessment or scene")
			}
			for len(b.out) < cap(b.out)-1 {
				b.out <- deliveryItem{}
			}
			err := s.selectVoice(b, command{data: object{"request_id": float64(3), "conversation_id": s.shared.id, "voice_revision": "0"}})
			if err == nil || s.current != a || op.assessmentFinal != &in || ctx.Err() != nil || scene.owner.Peer != attempt.Peer {
				t.Fatal("unreservable selection altered the active assessment or scene")
			}
			for len(b.out) != 0 {
				<-b.out
			}
			want := trainingUnavailable
			revision := "0"
			if name == "coach_then_assessment_before_select" || name == "coach_then_assessment_after_select" {
				coach := turn(a, 3)
				if err := scene.begin(coach, "please explain that", false); err != nil {
					t.Fatal(err)
				}
				deliver(coach, trainingDirection{Action: trainingCoach, Speaker: trainingInstructor}, "coach")
				coachInput := in
				coachInput.Turn, coachInput.Item = coach.Turn, "coach-item"
				s.startTrainingAssessment(op, provider, coachInput)
				if scene.attempt.ID != attempt || scene.attempt.State != trainingPending || op.assessmentFinal.Turn != coach.Turn {
					t.Fatal("coach turn should replace the final while preserving the pending graded attempt")
				}
			}
			previousTurn := scene.lastTurn
			if name == "assessment_before_select" || name == "coach_then_assessment_before_select" {
				s.onProvider(assessment)
				want = trainingAssessed
			}
			if name == "paused_recovery" {
				s.retiring = make(map[*voiceAttachment]struct{})
				s.voicePaused = true
				s.detachMedia(a)
				delete(s.retiring, a)
				delete(s.peers, a)
				s.voiceRevision++
				revision = "1"
				if s.current != nil || s.operation != op || scene.owner.Peer != attempt.Peer {
					t.Fatal("detach should preserve the paused drill without selecting a new owner")
				}
			}
			selectVoice(b, 4, revision, "ok")
			bTurn := turn(b, previousTurn+1)
			if bTurn.Epoch != attempt.Epoch || s.current != b || s.operation != op || b.ready ||
				scene.lastTurn != previousTurn || scene.stage != trainingInitial ||
				scene.attempt.ID != attempt || scene.attempt.State != want || ctx.Err() == nil || op.assessmentFinal != nil {
				t.Fatal("selection changed the drill or failed to settle the displaced assessment")
			}
			s.onProvider(assessment)
			if scene.attempt.State != want || (provider.latestAssessment != nil) != (want == trainingAssessed) {
				t.Fatal("late assessment modified the previously settled attempt")
			}
			oldTurn := attempt
			oldTurn.Turn = bTurn.Turn
			if err := scene.begin(oldTurn, "old turn", false); err == nil {
				t.Fatal("displaced peer could begin a turn")
			}
			if err := scene.begin(bTurn, "ready for departure", true); err != nil {
				t.Fatal(err)
			}
			deliver(bTurn, trainingDirection{Action: trainingClearance, Speaker: trainingTower, Dialogue: "cleared for takeoff"}, "clearance")
			if scene.stage != trainingReadback {
				t.Fatal("the new owner did not advance the existing drill")
			}
			if name != "paused_recovery" {
				selectVoice(a, 1, "1", "ok")
				returnTurn := turn(a, bTurn.Turn+1)
				if a.epoch == oldEpoch || returnTurn.Epoch == attempt.Epoch {
					t.Fatal("return reused the retired owner epoch")
				}
				if err := scene.begin(returnTurn, "runway three one left", true); err != nil {
					t.Fatal(err)
				}
				s.onProvider(assessment)
				if scene.attempt.ID != returnTurn || scene.attempt.State != trainingPending {
					t.Fatal("old epoch modified the new attempt after return")
				}
			}
		})
	}
}
