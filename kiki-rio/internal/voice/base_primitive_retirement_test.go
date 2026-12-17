package voice

import (
	"context"
	"slices"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

func TestRetiredGeneralDefinitionDiscardsLateProposals(t *testing.T) {
	for _, scenario := range []string{"end", "end_with_playback", "alias", "continuation_write", "saved_program", "deferred_saved_program"} {
		t.Run(scenario, func(t *testing.T) {
			ctx, retire := context.WithCancel(t.Context())
			defer retire()
			author := &baseAuthor{ctx: ctx, retire: retire,
				peer: &voiceAttachment{capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})}}}
			base := &baseDefinition{author: author, general: true}
			media := &voiceAttachment{epoch: &deliveryEpoch{}, out: make(chan deliveryItem, 4)}
			op := &voiceOperation{writes: make(chan providerAction, 1)}
			dispatch := &providerDispatch{}
			if !dispatch.start() {
				t.Fatal("fixture could not claim the initial response")
			}
			g := &generation{token: 1, origin: media, epoch: media.epoch, response: "response",
				base: base, stop: func() {}, createDispatch: dispatch}
			s := &voiceService{baseDefinition: base, generation: g, current: media, operation: op,
				fences: make(map[*deliveryEpoch]*voiceAttachment)}
			media.attachment = &attachment{session: &s.state, send: func(object) error { return nil }}
			s.retireBaseDefinition(author)
			proposal := &savedProgramProposal{command: "report_display_status"}
			switch scenario {
			case "end", "end_with_playback":
				if scenario == "end_with_playback" {
					g.progress.part = assistantPart{item: "assistant-response"}
					media.output = 1
					media.delivery = &deliveryState{token: g.token, mediaEpoch: media.epoch, part: g.progress.part}
				}
				s.onProvider(providerFact{kind: factEndConversation, token: g.token, response: g.response, part: g.progress.part})
			case "alias":
				s.onProvider(providerFact{kind: factRioConversationTool, token: g.token, response: g.response,
					tool: &calls.Call{Name: "workshop_status", Arguments: "{}"}})
			case "continuation_write":
				s.providerWriteFailed(providerWriteFailure{op: op,
					id: providerActionID{kind: providerCreate, turn: g.token}, baseRetired: true})
			case "saved_program":
				s.onProvider(providerFact{kind: factSavedProgram, token: g.token, response: g.response, program: proposal})
			default:
				g.progress.terminal = true
				g.program.offerPrograms([]capabilitySelection{{}}, nil)
				g.program.propose(proposal)
				s.settleSavedProgramProposal(g)
			}
			if scenario == "end_with_playback" {
				select {
				case delivery := <-media.out:
					if delivery.message["type"] != "output_abort" || media.output != 0 || media.delivery != nil {
						t.Fatalf("retired playback was not released: %v", delivery.message)
					}
				default:
					t.Fatal("retired playback did not receive a settlement")
				}
			}
			if s.operation != op || s.generation != nil || len(op.writes) != 0 || s.programRequest != nil {
				t.Fatal("a retired proposal affected the media operation or scheduled a new write")
			}
		})
	}
}

func TestBoundClockRetirementClosesOnlyUnclaimedReads(t *testing.T) {
	for _, scenario := range []string{"author_retired", "generation_finished", "writer_claimed"} {
		t.Run(scenario, func(t *testing.T) {
			ctx, retire := context.WithCancel(t.Context())
			defer retire()
			author := &baseAuthor{ctx: ctx, retire: retire,
				peer: &voiceAttachment{capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})}}}
			base := &baseDefinition{author: author, general: true}
			device := &voiceAttachment{capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})}}
			media := &voiceAttachment{epoch: &deliveryEpoch{}}
			op := &voiceOperation{}
			g := &generation{origin: media, epoch: media.epoch, base: base, stop: func() {}}
			g.tools.StartClock(&calls.Call{CallID: "clock"})
			timer := time.NewTimer(time.Hour)
			defer timer.Stop()
			call := &capabilityCall{id: "fixture-read", timer: timer,
				authorization: &capabilityAuthorization{baseAuthor: author, clock: g, origin: media, operation: op, epoch: media.epoch}}
			s := &voiceService{baseDefinition: base, generation: g, operation: op,
				capabilityCalls: map[string]*capabilityCall{call.id: call}}
			if scenario == "writer_claimed" && !call.claimWriting(device) {
				t.Fatal("fixture could not claim the original clock invocation")
			}
			if scenario == "generation_finished" {
				s.finishGeneration()
			} else {
				s.retireBaseDefinition(author)
			}
			if scenario == "writer_claimed" {
				if s.capabilityCalls[call.id] != call || call.state.Load() != capabilityWriting {
					t.Fatal("a claimed read lost its original settlement")
				}
			} else if s.capabilityCalls[call.id] != nil || call.state.Load() != capabilityRetired || call.claimWriting(device) {
				t.Fatal("the queued invocation survived retirement")
			}
		})
	}
}

func TestGeneralActivityMutationUsesInputGrantRevision(t *testing.T) {
	ctx, retire := context.WithCancel(t.Context())
	defer retire()
	authorPeer := &voiceAttachment{
		attachment:           &attachment{send: func(object) error { return nil }},
		capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})},
	}
	author := &baseAuthor{peer: authorPeer, ctx: ctx, retire: retire}
	base := &baseDefinition{author: author, general: true, primitives: map[string]string{"close_activity": "activity_end"}}
	media := &voiceAttachment{epoch: &deliveryEpoch{}, capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})}}
	media.attachment = &attachment{hello: true, ready: true, shared: true,
		activityFeatures: []string{activityFeature}, send: func(object) error { return nil }}
	op := &voiceOperation{ctx: ctx, writes: make(chan providerAction, 1)}
	s := &voiceService{config: serviceConfig{mode: "general"}, baseDefinition: base, current: media, operation: op,
		activities: sharedActivities{selection: activitySelection{Revision: 7}}}
	media.session = &s.state
	if !s.admitInput(media, command{kind: "utterance_start", data: object{"utterance_id": float64(1)}}) {
		t.Fatal("fixture input was rejected")
	}
	in := s.input
	// The shared selection changes after the input grant.
	s.activities.selection = activitySelection{ID: "dcs", Revision: 7}
	s.activities.selection.Revision++
	dispatch := &providerDispatch{}
	if !dispatch.start() {
		t.Fatal("fixture could not claim the original commit")
	}
	in.transition, in.transitionDispatch = providerCommit, dispatch
	in.reply = &command{kind: "utterance_end", data: object{"request_id": float64(2)}}
	in.dcs = &dcsTurn{ctx: ctx, cancelCtx: func() {}, base: base, commonOnly: true}
	s.acknowledgeInput(providerFact{kind: factCommitted, item: "fixture-input", action: providerActionID{kind: providerCommit, turn: in.token}})
	if s.generation == nil {
		t.Fatal("fixture never created a generation")
	}
	defer s.finishGeneration()
	result := s.runBasePrimitive(s.generation, &calls.Call{Name: "close_activity"}, object{"activity": "dcs"})
	if result["result"] != "stale" || s.activities.selection.ID != "dcs" {
		t.Fatalf("a captured turn changed a later activity selection: %v", result)
	}
}

func TestGeneralReplacementProgramUsesCapturedDefinition(t *testing.T) {
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	media := &voiceAttachment{epoch: &deliveryEpoch{}}
	author := &baseAuthor{ctx: ctx, peer: media, retire: cancel}
	base := &baseDefinition{author: author, general: true, definition: interaction.Definition{
		Revision: "snapshot-a", Instructions: "Describe the workshop fixture.",
	}}
	program := &savedProgramRequest{}
	route := &dcsTurn{base: base, ctx: ctx, cancelCtx: func() {}, commonOnly: true}
	g := &generation{token: 1, origin: media, epoch: media.epoch, base: base, dcs: route,
		stop: func() {}, createDispatch: &providerDispatch{}}
	g.program.beginReply(program)
	op := &voiceOperation{writes: make(chan providerAction, 1)}
	s := &voiceService{current: media, operation: op, generation: g, programRequest: program,
		pilot: &pilotTurn{origin: media, epoch: media.epoch, item: "fixture-input"}}
	media.attachment = &attachment{session: &s.state, shared: true}
	defer s.finishGeneration()
	s.receivePilotFinal(providerFact{item: "fixture-input", text: "Run the saved workshop report", reliableASR: true})
	select {
	case action := <-op.writes:
		if action.route != route || g.program.pendingReply() != nil || s.programRequest != nil {
			t.Fatal("the replacement did not use the admitted route")
		}
		definition := action.route.interactionContext(true, false, false).Definition
		if definition.Revision != "snapshot-a" || definition.Instructions != "Describe the workshop fixture." {
			t.Fatalf("wrong provider definition: %v", definition)
		}
	default:
		t.Fatal("no response was queued for the replacement")
	}
}

func TestRetiredGeneralDefinitionReconcilesAbandonedProviderHistory(t *testing.T) {
	for _, scenario := range []string{
		"initial_write_failure_first", "initial_retirement_first", "continuation_write_failure",
		"deferred_proposal_retirement", "deferred_proposal_transcript_first", "deferred_proposal_expiry_first",
	} {
		t.Run(scenario, func(t *testing.T) {
			ctx, retire := context.WithCancel(t.Context())
			defer retire()
			revoked := make(chan struct{})
			author := &baseAuthor{ctx: ctx, retire: retire,
				peer: &voiceAttachment{capabilityEnrollment: capabilityEnrollment{revoked: revoked}}}
			base := &baseDefinition{author: author, general: true}
			media := &voiceAttachment{epoch: &deliveryEpoch{}}
			provider := &realtimeProvider{}
			op := &voiceOperation{provider: provider, writes: make(chan providerAction, 2)}
			firstCreate := &providerDispatch{}
			g := &generation{origin: media, epoch: media.epoch, token: 1, response: "old-response",
				base: base, createDispatch: firstCreate, baseInitialCreate: firstCreate,
				dcsInputItem: "original-input", stop: func() {}}
			s := &voiceService{baseDefinition: base, generation: g, current: media, operation: op}
			media.attachment = &attachment{session: &s.state, send: func(object) error { return nil }}
			failure := providerWriteFailure{op: op, id: providerActionID{kind: providerCreate, turn: g.token},
				baseRetired: true, unsent: true, dispatch: firstCreate}
			want := []string{"original-input"}
			switch scenario {
			case "initial_write_failure_first":
				close(revoked)
				s.providerWriteFailed(failure)
				s.retireBaseDefinition(author)
			case "initial_retirement_first":
				s.retireBaseDefinition(author)
				s.providerWriteFailed(failure)
			case "continuation_write_failure":
				firstCreate.start()
				g.createDispatch = &providerDispatch{}
				failure.dispatch = g.createDispatch
				close(revoked)
				s.providerWriteFailed(failure)
				s.retireBaseDefinition(author)
				want = nil
			default:
				firstCreate.start()
				g.program.offerPrograms([]capabilitySelection{{}}, nil)
				s.onProvider(providerFact{kind: factSavedProgram, token: g.token, response: g.response,
					program: &savedProgramProposal{command: "report_display_status"}, terminalIDs: []string{"abandoned-call"}})
				if !g.program.pending() || s.generation != g {
					t.Fatal("fixture did not defer the proposal until the transcript")
				}
				want = append(want, "abandoned-call")
				close(revoked)
				switch scenario {
				case "deferred_proposal_transcript_first":
					s.settleSavedProgramProposal(g)
				case "deferred_proposal_expiry_first":
					s.expireSavedProgram(g)
				}
				s.retireBaseDefinition(author)
			}
			if s.operation != op || s.generation != nil || len(op.writes) != 0 {
				t.Fatal("retirement changed the media operation or scheduled another provider write")
			}
			var got []string
			for _, edit := range provider.dcsHistory {
				if edit.kind != providerDelete {
					t.Fatalf("unexpected history edit: %v", edit)
				}
				got = append(got, edit.part.item)
			}
			if !slices.Equal(got, want) {
				t.Fatalf("provider history edits = %v, want %v", got, want)
			}
		})
	}
}
