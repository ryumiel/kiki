package voice

import (
	"testing"
	"time"
)

type revokingRefreshConn struct {
	sharedFixtureConn
	checks int
}

func (c *revokingRefreshConn) PairingRevoked() bool {
	// The device is available through catalog and refresh discovery, then
	// disappears before a second refresh lookup or a live dispatch.
	c.checks++
	return c.checks > 2
}

func TestSavedProgramTurnRefreshRevokedDuringOffer(t *testing.T) {
	device := &voiceAttachment{
		conn: &revokingRefreshConn{}, attachment: &attachment{hello: true, savedCatalogRefresh: true},
		capabilityNegotiated: true,
		capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})},
	}
	device.programAuthority.Store(true)
	op := &voiceOperation{programASR: true, writes: make(chan providerAction, 2)}
	s := &voiceService{operation: op, peers: map[*voiceAttachment]struct{}{device: {}}}
	s.shared.Open()
	p := &voiceAttachment{
		epoch: &deliveryEpoch{}, attachment: &attachment{session: &s.state, hello: true},
		capabilityNegotiated: true, capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})},
	}
	p.programAuthority.Store(true)
	s.current = p
	g := s.reserveGeneration(1, p)
	defer s.finishGeneration()
	const phrase = "Run flight log."
	s.pilot = &pilotTurn{origin: p, epoch: p.epoch, published: true, reliableASR: true, text: phrase}
	if s.offerSavedPrograms(g) == nil {
		t.Fatal("empty catalog did not offer refresh")
	}
	if !g.program.propose(&savedProgramProposal{command: "flight_log", request: phrase, callID: "call"}) {
		t.Fatal("revocation invalidated an advertised tool before its nomination could settle")
	}
	s.settleSavedProgramProposal(g)
	if s.operation != op || s.refresh != nil || len(s.capabilityCalls) != 0 ||
		len(op.writes) != 1 || (<-op.writes).programReceipt != "call" {
		t.Fatal("expected one receipt and no dispatch after revocation")
	}
	if len(s.shared.Snapshot()) != 1 || s.shared.Snapshot()[0].payload["record"].(object)["reason"] != "saved_program_unavailable" {
		t.Fatalf("missing route did not settle as unavailable: %v", s.shared.Snapshot())
	}
}

func TestSavedProgramTurnReply(t *testing.T) {
	for _, tc := range []struct {
		text     string
		reliable bool
		want     savedProgramDecision
	}{
		{"Confirm command", true, savedProgramApprove},
		{"Cancel command", true, savedProgramDeny},
		{"Confirm command", false, savedProgramUnclear},
		{"Run the saved workshop report", false, savedProgramUnclear},
	} {
		t.Run(tc.text, func(t *testing.T) {
			var turn savedProgramTurn
			r := &savedProgramRequest{selection: capabilitySelection{definition: object{"id": "report"}}}
			turn.beginReply(r)
			pilot := &pilotTurn{text: tc.text, reliableASR: tc.reliable}
			if turn.replace(pilot) || turn.pendingReply() != r || turn.decision(pilot) != tc.want {
				t.Fatalf("unexpected reply for %q (reliable=%v)", tc.text, tc.reliable)
			}
		})
	}
}

func TestSavedProgramTurnClarificationBindsOneAnswer(t *testing.T) {
	var turn savedProgramTurn
	p := &voiceAttachment{epoch: &deliveryEpoch{}}
	r := &savedProgramRequest{origin: p, epoch: p.epoch, clarification: &savedProgramClarification{catalog: []capabilitySelection{{}}}}
	turn.beginReply(r)
	answer := &pilotTurn{origin: p, epoch: p.epoch, text: "Run the saved workshop report", published: true, reliableASR: true}
	if !turn.clarifying() || turn.replace(answer) {
		t.Fatal("clarification was replaced by its answer")
	}
	turn.bindAnswer(answer)
	other := *answer
	if !turn.matchesAnswer(answer) || turn.matchesAnswer(&other) || !turn.propose(&savedProgramProposal{}) {
		t.Fatal("clarification did not bind the answering turn and catalog")
	}
	turn.retire()
	if turn.pending() || turn.matchesAnswer(answer) || turn.pendingReply() != nil || turn.propose(&savedProgramProposal{}) {
		t.Fatal("retired clarification still accepts evidence")
	}
}

func TestSavedProgramTurnReplacementDiscardsPreviousOffer(t *testing.T) {
	var turn savedProgramTurn
	turn.beginReply(&savedProgramRequest{})
	old := &savedProgramProposal{command: "first"}
	turn.offerPrograms([]capabilitySelection{{}}, nil)
	if !turn.propose(old) || !turn.pending() {
		t.Fatal("initial proposal not retained")
	}
	if !turn.replace(&pilotTurn{text: "Run the saved workshop report", reliableASR: true}) || turn.pending() || turn.pendingReply() != nil || turn.propose(old) {
		t.Fatal("replacement retained the old proposal, offer or reply")
	}
	peer := &voiceAttachment{}
	pub := &capabilityPublication{}
	turn.offerPrograms(nil, map[*voiceAttachment]*capabilityPublication{peer: pub})
	next := &savedProgramProposal{command: "second"}
	if !turn.propose(next) || turn.propose(old) {
		t.Fatal("expected exactly one pending proposal")
	}
	got, offer := turn.takeProposal()
	if got != next || !offer.replaced || offer.refresh[peer] != pub || turn.pending() || turn.propose(old) {
		t.Fatal("replacement lost approval or reused the consumed offer")
	}
}

func TestSavedProgramTurnReadBack(t *testing.T) {
	var turn savedProgramTurn
	r := &savedProgramRequest{readBack: "Confirm report", armed: true}
	turn.beginReadBack(r)
	var d deliveryState
	if r.armed || turn.verifyReadBack(r, nil, r.readBack) || turn.verifyReadBack(r, &d, "different") || d.programReadBack != nil {
		t.Fatal("missing or incorrect playback could arm a reply")
	}
	if !turn.verifyReadBack(&savedProgramRequest{}, &d, r.readBack) || d.programReadBack != nil {
		t.Fatal("stale readback interfered with a new request")
	}
	if !turn.verifyReadBack(r, &d, r.readBack) || d.programReadBack != r || r.armed {
		t.Fatal("verified readback should wait for drain")
	}
	turn.retire()
	if turn.readingBack() || d.programReadBack != r {
		t.Fatal("delivery must outlive the readback generation")
	}
}

func TestSavedProgramTurnRetiresBeforeProviderTerminal(t *testing.T) {
	p := &voiceAttachment{attachment: &attachment{}, epoch: &deliveryEpoch{}}
	s := &voiceService{current: p, operation: &voiceOperation{writes: make(chan providerAction, 2)}}
	g := s.reserveGeneration(1, p)
	defer s.finishGeneration()
	g.response = "old-response"
	g.program.beginReply(&savedProgramRequest{clarification: &savedProgramClarification{catalog: []capabilitySelection{{}}}})
	g.program.bindAnswer(&pilotTurn{origin: p, epoch: p.epoch})
	if !g.createDispatch.start() {
		t.Fatal("could not start clarification")
	}
	s.retireEpoch(p.epoch)
	if s.generation != g || !g.retired || g.program.pendingReply() != nil || g.program.propose(&savedProgramProposal{}) {
		t.Fatal("program remained active while waiting for provider retirement")
	}
	if len(s.operation.writes) != 1 || (<-s.operation.writes).kind != providerCancel {
		t.Fatal("expected a single provider cancellation")
	}
	s.onProvider(providerFact{kind: factSavedProgram, token: g.token, response: g.response, program: &savedProgramProposal{command: "report"}})
	if s.generation != nil || len(s.operation.writes) != 0 || len(s.capabilityCalls) != 0 {
		t.Fatal("late terminal did more than release the retired generation")
	}
}

func TestSavedProgramTurnLateReply(t *testing.T) {
	for _, scenario := range []string{"cancel", "detach", "detach_during_transcript"} {
		t.Run(scenario, func(t *testing.T) {
			s := &voiceService{retiring: make(map[*voiceAttachment]struct{})}
			s.shared.Open()
			op := &voiceOperation{programASR: true, sharedID: s.shared.ID(), writes: make(chan providerAction, 4)}
			p := &voiceAttachment{epoch: &deliveryEpoch{}, capabilityNegotiated: true, capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})}}
			p.attachment = &attachment{session: &s.state, hello: true, shared: true}
			p.programAuthority.Store(true)
			s.current, s.operation = p, op
			r := &savedProgramRequest{
				origin: p, epoch: p.epoch, conversation: s.shared.ID(), operation: op,
				expires: time.Now().Add(time.Minute), proposal: savedProgramProposal{command: "report"},
			}
			s.programRequest = r
			g := s.reserveGeneration(1, p)
			r.owner = s.activeRequest
			g.program.beginReply(r)
			s.pilot = &pilotTurn{origin: p, epoch: p.epoch, item: "old", delivery: &deliveryEpoch{}}
			late := providerFact{item: "old", text: "Confirm command", reliableASR: true}
			switch scenario {
			case "cancel":
				s.receivePilotFinal(providerFact{item: "old", text: "Cancel command", reliableASR: true})
				history := s.shared.Snapshot()
				if s.programRequest != nil || len(history) != 2 || history[0].payload["type"] != "transcript" ||
					history[1].payload["type"] != "outcome" || history[1].payload["record"].(object)["reason"] != "saved_program_cancelled_by_pilot" {
					t.Fatalf("wrong cancellation or order: %v", history)
				}
			case "detach":
				s.detachMedia(p)
			case "detach_during_transcript":
				s.peers = map[*voiceAttachment]struct{}{p: {}}
				p.send = func(object) error { s.detachMedia(p); return nil }
				s.receivePilotFinal(late)
			}
			if s.generation != nil || g.program.pendingReply() != nil {
				t.Fatal("reply survived retirement")
			}
			next := &voiceAttachment{epoch: &deliveryEpoch{}, attachment: &attachment{session: &s.state, shared: true}}
			s.current = next
			pending := &savedProgramRequest{origin: next, epoch: next.epoch}
			s.programRequest = pending
			current := s.reserveGeneration(2, next)
			defer s.finishGeneration()
			current.program.beginReply(pending)
			s.pilot = &pilotTurn{origin: next, epoch: next.epoch, item: "new"}
			s.receivePilotFinal(late)
			s.onProvider(providerFact{kind: factSavedProgram, token: g.token, program: &savedProgramProposal{command: "report"}})
			if s.generation != current || s.programRequest != pending || s.pilot.published || len(s.capabilityCalls) != 0 || len(op.writes) != 0 {
				t.Fatal("late reply affected the new attachment")
			}
		})
	}
}
