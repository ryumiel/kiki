package voice

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net"
	"sync/atomic"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
)

// The configuration has reached the socket, but Write has not returned.
// A subsequent marker on the same connection proves the absence of an
// intervening tool result without waiting for a quiet interval.
func TestRequestDeliveryDuringConfiguration(t *testing.T) {
	for _, event := range []string{"cancel", "grant", "enrollment", "initial", "instructions", "replay"} {
		t.Run(event, func(t *testing.T) {
			var armed atomic.Bool
			entered, release := make(chan struct{}), make(chan struct{})
			connected := make(chan *realtimeProvider, 1)
			f := newRealtimeTransportFixture(t, nil, nil, func(cfg *serviceConfig) {
				setup := cfg.setup
				cfg.setup = func(ctx context.Context, o object) (streamingProvider, error) {
					provider, err := setup(ctx, o)
					if err == nil {
						p := provider.(*realtimeProvider)
						p.grok = true
						connected <- p
					}
					return provider, err
				}
			}, realtimeTestTransport{wrapSocket: func(c net.Conn) net.Conn {
				return &gatedWrite{Conn: c, entered: entered, release: release, afterWrite: true, match: func([]byte) bool { return armed.Swap(false) }}
			}})
			beginOperation(realPeer(t, f.ln))
			f.watch(f.peers)
			p := awaitTestValue(t, f.ctx, connected)
			set := &instructionSet{activity: "dcs"}
			dispatch := &providerDispatch{origin: set}
			granted := true
			dispatch.requireAuthorization(func() bool { return granted })
			a := providerAction{providerActionID: providerActionID{kind: providerCreate, turn: 1}, dispatch: dispatch,
				route: guideResultRoute{genericInteractionRoute{ctx: f.ctx, revision: "test"}}, tool: &calls.Call{CallID: "original"}, toolResult: object{"value": "private"}, dcsResultSequence: 1}
			revoked := make(chan struct{})
			if event == "initial" {
				a.kind = providerCommit
				a.tool = nil
				a.toolResult = nil
			}
			if event == "initial" || event == "enrollment" {
				owner := &voiceAttachment{capabilityEnrollment: capabilityEnrollment{revoked: revoked}}
				turnCtx, cancel := context.WithCancel(f.ctx)
				t.Cleanup(cancel)
				a.route = &clientActivityTurn{ctx: turnCtx, cancel: cancel, activity: &clientActivity{ctx: f.ctx, definition: &clientActivityDefinition{revision: "fixture", publication: &capabilityPublication{peer: owner}}}}
			}
			armed.Store(true)
			done := make(chan error, 1)
			go func() { done <- p.writeAction(f.ctx, a) }()
			select {
			case <-entered:
			case <-f.ctx.Done():
				close(release)
				t.Fatal("configuration never entered socket")
			}
			switch event {
			case "cancel":
				dispatch.cancel()
			case "enrollment", "initial":
				close(revoked)
			case "grant":
				granted = false
			case "instructions":
				set.retire()
			}
			close(release)
			err := awaitTestValue(t, f.ctx, done)
			f.wsCommand("session.update")
			if event == "replay" {
				if err != nil {
					t.Fatal(err)
				}
				f.wsCommand("conversation.item.create")
				f.wsCommand("response.create")
			} else if !errors.Is(err, context.Canceled) {
				t.Fatalf("withdrawn delivery: %v", err)
			}
			if err := p.writeAction(f.ctx, a); err != nil {
				t.Fatal(err)
			}
			if err := writeJSONMessage(f.ctx, p.conn, object{"type": "input_audio_buffer.clear"}); err != nil {
				t.Fatal(err)
			}
			f.wsCommand("input_audio_buffer.clear")
		})
	}
}

func TestRequestReplacementBeforeResult(t *testing.T) {
	for _, event := range []string{"activity", "input", "operation", "completion"} {
		t.Run(event, func(t *testing.T) {
			p := &voiceAttachment{attachment: &attachment{shared: true, ready: true}, epoch: &deliveryEpoch{}}
			op := &voiceOperation{state: conversation{id: "original"}, writes: make(chan providerAction, 2)}
			s := &voiceService{operation: op, current: p, shared: openedSharedConversation()}
			g := &generation{token: 7, origin: p, epoch: p.epoch, dcs: &dcsTurn{ctx: t.Context(), cancelCtx: func() {}}, createDispatch: &providerDispatch{}, stop: func() {}}
			s.generation = g
			s.startRequest(g)
			call := &calls.Call{CallID: "one"}
			if !g.tools.Admit(call, nil, false) {
				t.Fatal("missing admission")
			}
			result := dcsToolResult{operation: op, generation: g, call: call, reserved: true}
			s.pendingOutcomes = 1
			switch event {
			case "activity":
				s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "core"})
			case "input":
				p.epoch = &deliveryEpoch{}
			case "operation":
				s.operation = &voiceOperation{state: conversation{id: "replacement"}}
			case "completion":
				s.finishGeneration()
			}
			s.onDCSToolResult(result)
			s.onDCSToolResult(result)
			if s.pendingOutcomes != 0 || len(op.writes) != 0 || g.tools.Active() != nil {
				t.Fatal("lost or replayed original outcome")
			}
		})
	}
}

func TestRequestCommitClaimsAtSocket(t *testing.T) {
	client, remote := instructionSocket(t, t.Context())
	provider := &realtimeProvider{conn: client}
	d := &providerDispatch{}
	// The original connection is valid for one claim only. Once that claim
	// wins, retirement must wait for the receipt, never suppress the write.
	checks := 0
	d.requireAuthorization(func() bool { checks++; return checks == 1 })
	a := providerAction{providerActionID: providerActionID{kind: providerCommit, turn: 1}, dispatch: d}
	if err := provider.writeAction(t.Context(), a); err != nil || !d.started() || d.cancel() {
		t.Fatalf("claimed commit failed: %v, checks %d", err, checks)
	}
	if _, _, err := remote.Read(t.Context()); err != nil {
		t.Fatal(err)
	}
}

func TestRequestScopeRetiresPendingWork(t *testing.T) {
	for _, event := range []string{"renew", "queued", "terminal", "writing"} {
		t.Run(event, func(t *testing.T) {
			p := &voiceAttachment{attachment: &attachment{shared: true, ready: true, send: func(object) error { return nil }}, epoch: &deliveryEpoch{}}
			op := &voiceOperation{state: conversation{id: "original"}, ctx: t.Context(), writes: make(chan providerAction, 2)}
			p.session = &op.state
			s := &voiceService{ctx: t.Context(), operation: op, current: p, shared: openedSharedConversation()}
			s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "core"})
			g := &generation{token: 7, origin: p, epoch: p.epoch, response: "reply", createDispatch: &providerDispatch{}, stop: func() {}}
			s.generation = g
			s.startRequest(g)
			call := &calls.Call{CallID: "one", Name: "get_kiki_status", Arguments: "{}"}
			if !calls.NewRegistry(op.state.id, 2).Register(g.token, g.response, call, false) {
				t.Fatal("call registration")
			}
			if event == "renew" {
				g.dcs = &dcsTurn{ctx: t.Context(), cancelCtx: func() {}}
				g.tools.Admit(call, nil, false)
				g.response = ""
				s.pendingOutcomes = 1
				s.transitionConversation(renewConversation)
				seq := s.shared.Sequence()
				result := dcsToolResult{operation: op, generation: g, call: call, reserved: true, result: object{"trace_id": "trace-original", "intent": "CHK.LANDING", "outcome": "executed"}}
				s.onDCSToolResult(result)
				s.onDCSToolResult(result)
				if s.shared.Sequence() != seq || len(s.outcomes) != 1 || s.outcomes[0].wire["trace_id"] != "trace-original" {
					t.Fatal("outcome misattributed", s.shared.Snapshot(), s.outcomes)
				}
				if s.pendingOutcomes != 0 || g.tools.Active() != nil {
					t.Fatal("original outcome lost")
				}
			} else {
				var a providerAction
				if event != "terminal" {
					s.replyRioConversationTool(g, call, object{"result": "ok"})
					a = <-op.writes
					if event == "writing" && !s.beginProviderWrite(a) {
						t.Fatal("expected admission")
					}
				}
				s.activities.selection.End("dcs")
				s.activitySelectionChanged()
				switch event {
				case "terminal":
					s.onProvider(providerFact{kind: factRioConversationTool, token: g.token, response: g.response, tool: call})
				case "queued":
					if s.beginProviderWrite(a) {
						t.Fatal("stale reply admitted")
					}
				case "writing":
					if a.dispatch.start() {
						t.Fatal("admitted reply still eligible")
					}
				}
			}
			if s.generation != nil || s.operation != op || len(op.writes) != 0 {
				t.Fatal("request stranded the retained operation")
			}
		})
	}
}

func TestRequestPendingCommand(t *testing.T) {
	for _, event := range []string{"end", "create", "commit", "unsent"} {
		t.Run(event, func(t *testing.T) {
			var replies []object
			op := &voiceOperation{state: conversation{id: "original"}, ctx: t.Context(), writes: make(chan providerAction, 4)}
			p := &voiceAttachment{attachment: &attachment{shared: true, ready: true, session: &op.state, send: func(m object) error {
				if m["type"] == "reply" {
					replies = append(replies, m)
				}
				return nil
			}}, epoch: &deliveryEpoch{}}
			s := &voiceService{ctx: t.Context(), current: p, operation: op, shared: openedSharedConversation()}
			s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "core"})
			op.sharedID = s.shared.ID()
			c := &command{data: object{"request_id": 73, "type": "utterance_end"}}
			if event == "end" {
				g := s.reserveGeneration(7, p)
				g.reply = c
				call := &calls.Call{Name: "workspace_status"}
				if !g.tools.Admit(call, nil, false) {
					t.Fatal("missing admission")
				}
				s.activities.selection.End("dcs")
				s.activitySelectionChanged()
				if !g.tools.Settle(call) || s.currentRequest(g) || g.tools.Settle(call) {
					t.Fatal("late device completion")
				}
			} else {
				s.config.respondsOnCommit = event == "commit"
				d := &providerDispatch{}
				s.input = &inputLease{request: s.admitRequest(7, p), token: 7, transition: providerCommit, transitionDispatch: d, origin: p, epoch: p.epoch, reply: c, activityRevision: s.activities.selection.Revision, dcs: &dcsTurn{ctx: t.Context(), cancelCtx: func() {}}}
				if event != "unsent" && !d.start() {
					t.Fatal("claim")
				}
				s.transitionConversation(renewConversation)
				if event == "unsent" && d.start() {
					t.Fatal("stale commit escaped")
				}
				ack := providerFact{kind: factCommitted, item: "old-input", action: providerActionID{kind: providerCommit, turn: 7}}
				s.acknowledgeInput(ack)
				s.acknowledgeInput(ack)
				if g := s.generation; g != nil {
					defer s.finishGeneration()
					if !g.retired || s.currentRequest(g) {
						t.Fatal("old capture acquired replacement authority")
					}
				}
			}
			if len(replies) != 1 || replies[0]["request_id"] != 73 || replies[0]["result"] != "not_ready" || s.input != nil || len(op.writes) != 0 || s.pilot != nil {
				t.Fatal("unexpected settlement", replies)
			}
		})
	}
}

func requestFixture(t *testing.T) (*voiceService, *voiceAttachment) {
	op := &voiceOperation{ctx: t.Context(), state: conversation{id: newConversationID()}, writes: make(chan providerAction, 8)}
	p := &voiceAttachment{attachment: &attachment{session: &op.state, ready: true, shared: true, hello: true, send: func(object) error { return nil }}, epoch: &deliveryEpoch{}, out: make(chan deliveryItem, 8), capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})}}
	s := &voiceService{ctx: t.Context(), operation: op, current: p, shared: openedSharedConversation(), peers: map[*voiceAttachment]struct{}{p: {}}}
	s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "core"})
	op.sharedID = s.shared.ID()
	t.Cleanup(func() { s.finishGeneration() })
	return s, p
}

func TestRequestRenewalAtWriter(t *testing.T) {
	for _, kind := range []string{"create", "receipt"} {
		for _, stage := range []string{"queued", "permitted", "claimed", "normal", "same_ids"} {
			t.Run(kind+"_"+stage, func(t *testing.T) {
				s, p := requestFixture(t)
				g := s.reserveGeneration(7, p)
				a := providerAction{providerActionID: providerActionID{kind: providerCreate, turn: g.token}, dispatch: g.createDispatch}
				if kind == "receipt" {
					a.kind = providerProgramReceipt
					a.dispatch = g.receiptDispatch()
					a.rioResult = &realtimeToolReply{callID: "original", output: object{"quiet": true}}
					s.finishGeneration()
				}
				if stage != "queued" && !s.beginProviderWrite(a) {
					t.Fatal("admission")
				}
				if stage == "claimed" && !a.dispatch.start() {
					t.Fatal("claim")
				}
				switch stage {
				case "normal":
					if !a.dispatch.start() || a.dispatch.start() {
						t.Fatal("normal send count")
					}
					return
				case "same_ids":
					if s.generation != nil {
						s.finishGeneration()
					}
					s.reserveGeneration(7, p)
				default:
					s.transitionConversation(renewConversation)
				}
				if stage == "claimed" {
					if !a.dispatch.started() || a.dispatch.start() {
						t.Fatal("lost or replayed prior claim")
					}
					if kind == "create" && (s.generation != g || !g.retired) {
						t.Fatal("stale response still deliverable")
					}
				} else if (stage != "queued" || s.beginProviderWrite(a)) && a.dispatch.start() {
					t.Fatal("old effect claimed")
				}
			})
		}
	}
}

func TestRequestRelayLifetime(t *testing.T) {
	for _, stage := range []string{"queued", "claimed", "normal", "withdraw", "restart", "renew_restart", "disconnect"} {
		t.Run(stage, func(t *testing.T) {
			s, p := requestFixture(t)
			g := s.reserveGeneration(3, p)
			relay := &attachedCoreRelay{binding: s.activities.selection.Core, calls: make(map[coreRelayCallRef]relayCompletion)}
			p.coreRelay = relay
			relay.state = newCoreRelayState(newConversationID(), func(e coreRelaySettlement) {
				result := "rejected"
				if e.unknown {
					result = "unknown"
				}
				relay.finish(e.ref, result, nil)
			})
			pub := publishTestCore(t, relay.state, "core", 0)
			call := &calls.Call{CallID: "same", Name: "execute_checklist"}
			if !g.tools.Admit(call, nil, false) {
				t.Fatal("admission")
			}
			var results []string
			if !s.queueCoreRelay(p, relay, "execute_checklist", object{}, false, func(result string, output object) {
				if !g.tools.Settle(call) {
					t.Error("duplicate completion")
				}
				results = append(results, result)
				s.settleDCSOutcome(dcsToolResult{operation: s.operation, generation: g, call: call, result: object{"trace_id": "trace-original", "outcome": result}})
			}) {
				t.Fatal("queue")
			}
			d := (<-p.out).coreRelay
			t.Cleanup(func() { relay.state.close() })
			if stage != "queued" && !d.beginWrite() {
				t.Fatal("claim")
			}
			want := "executed"
			switch stage {
			case "restart", "renew_restart":
				if stage == "renew_restart" {
					s.transitionConversation(renewConversation)
				}
				s.resetActivities()
				s.shared.restart()
				want = "unknown"
			case "withdraw":
				relay.state.withdraw(relay.state.provider, pub)
				want = "unknown"
			case "disconnect":
				relay.state.close()
				want = "unknown"
			case "normal":
			default:
				s.transitionConversation(renewConversation)
			}
			if stage == "queued" {
				want = "rejected"
				if d.beginWrite() {
					t.Fatal("stale frame left Rio")
				}
			}
			before := s.shared.Sequence()
			m := object{"type": coreRelayResult, "provider_id": d.frame["provider_id"], "call_id": d.frame["call_id"], "publication_id": d.frame["publication_id"], "conversation_id": d.frame["conversation_id"], "result": "executed", "output": object{}}
			for range 2 {
				if err := s.handleActivityCommand(p, command{kind: coreRelayResult, data: m}); err != nil {
					t.Fatal(err)
				}
			}
			if len(results) != 1 || results[0] != want || len(s.outcomes) != 1 || len(relay.state.pending) != 0 {
				t.Fatal("wrong original terminal result", results)
			}
			if stage == "normal" {
				before++
			}
			if s.shared.Sequence() != before {
				t.Fatal("wrong history owner")
			}
		})
	}
}

func TestRequestAdmissionIdentity(t *testing.T) {
	for _, mode := range []string{"create", "commit"} {
		t.Run(mode, func(t *testing.T) {
			s, p := requestFixture(t)
			s.config.respondsOnCommit = mode == "commit"
			if !s.admitInput(p, command{data: object{"utterance_id": float64(1)}}) {
				t.Fatal("input rejected")
			}
			in := s.input
			r := in.request
			if r == nil || r.operation != s.operation || r.origin != p || r.epoch != p.epoch || r.Conversation() != s.shared.ID() {
				t.Fatal("missing input authority")
			}
			in.reply = &command{data: object{"request_id": 73}}
			in.transition = providerCommit
			in.transitionDispatch = &providerDispatch{}
			in.transitionDispatch.delivery.Bind(r.Request)
			if !in.transitionDispatch.start() {
				t.Fatal("commit claim")
			}
			s.acknowledgeInput(providerFact{kind: factCommitted, item: "input", action: providerActionID{kind: providerCommit, turn: in.token}})
			if s.generation == nil || s.generation.tools.Owner != r.Request || !s.currentRequest(s.generation) {
				t.Fatal("new owner at acknowledgement")
			}
			old := s.generation
			s.finishGeneration()
			next := s.reserveGeneration(in.token, p)
			if next.tools.Owner == old.tools.Owner || r.Live() || s.currentRequest(old) || !s.currentRequest(next) {
				t.Fatal("reused request")
			}
			if mode == "create" {
				a := <-s.operation.writes
				if s.beginProviderWrite(a) || s.generation != next {
					t.Fatal("queued create rebound to reused token")
				}
			}
		})
	}
}

func TestRequestDeviceClaim(t *testing.T) {
	for _, stage := range []string{"queued", "claimed", "normal"} {
		t.Run(stage, func(t *testing.T) {
			s, p := requestFixture(t)
			p.capabilityNegotiated = true
			p.capabilityProvider = newConversationID()
			p.publication = &capabilityPublication{peer: p, revision: newConversationID()}
			tool := clientActivityFixtureTool()
			selected := capabilitySelection{publication: p.publication, definition: object{"id": "workspace-status", "readOnly": true, "tool": tool}}
			g := s.reserveGeneration(7, p)
			count := 0
			if !s.invokeCapability(selected, s.shared.ID(), s.operation.state.id, object{}, func(result string, _ object) {
				if result != "executed" {
					t.Fatal(result)
				}
				count++
			}) {
				t.Fatal("device queue")
			}
			call := (<-p.out).capability
			if call.owner != g.tools.Owner || call.owner == nil {
				t.Fatal("missing request")
			}
			if stage != "queued" && !call.claimWriting(p) {
				t.Fatal("claim")
			}
			if stage != "normal" {
				s.finishGeneration()
				s.reserveGeneration(7, p)
			}
			if stage == "queued" {
				if call.claimWriting(p) {
					t.Fatal("reused device authority")
				}
				s.retireQueuedCapability(call, false)
				return
			}
			c := command{data: object{"call_id": call.id, "conversation_id": call.conversation, "provider_id": p.capabilityProvider, "publication_id": p.publication.revision, "result": "executed", "output": object{}}}
			s.receiveCapabilityResult(p, c)
			s.receiveCapabilityResult(p, c)
			if count != 1 {
				t.Fatal("device settlement count", count)
			}
		})
	}
}

func TestRequestRefreshAfterTurn(t *testing.T) {
	for _, stage := range []string{"normal", "activity", "same_ids"} {
		t.Run(stage, func(t *testing.T) {
			s, p := requestFixture(t)
			p.capabilityNegotiated = true
			p.programAuthority.Store(true)
			p.savedCatalogRefresh = true
			s.operation.programASR = true
			s.nextToken = 3
			g := s.reserveGeneration(3, p)
			r := s.newSavedProgramRequest(p, "Run flight log.", &savedProgramProposal{command: "flight_log", inputs: object{}, request: "Run flight log."})
			s.finishGeneration()
			if !s.requestSavedRefresh(r, s.refreshProviders()) {
				t.Fatal("no refresh")
			}
			pending := s.refresh
			if !(<-p.out).refresh.dispatch.start() {
				t.Fatal("refresh not sent")
			}
			t.Cleanup(s.dropSavedRefresh)
			switch stage {
			case "activity":
				s.activities.selection.Revision++
				s.requestScopeChanged()
			case "same_ids":
				s.admitRequest(3, p)
			}
			before := s.shared.Sequence()
			p.capabilityProvider = newConversationID()
			def := object{"id": "flight_log", "readOnly": false, "tool": dcsTool("flight_log", "Log a fixture.", object{}), "saved_program": object{"device": "Desk", "confirmation": "never", "success": "completed", "feedback": "quiet"}}
			def["tool"].(object)["parameters"].(object)["required"] = []any{}
			p.publication = &capabilityPublication{peer: p, revision: newConversationID(), descriptors: []object{def}}
			s.finishSavedRefresh(pending, true)
			for _, call := range s.capabilityCalls {
				defer call.timer.Stop()
			}
			if stage == "normal" {
				if s.generation == nil || s.generation.tools.Owner != g.tools.Owner || len(s.capabilityCalls) != 1 {
					t.Fatal("missing original invocation")
				}
			} else if s.generation != nil || len(s.capabilityCalls) != 0 || s.shared.Sequence() != before || len(s.operation.writes) != 0 {
				t.Fatal("old refresh produced new work")
			}
		})
	}
}

func TestRequestPlaybackAfterTurn(t *testing.T) {
	for _, renew := range []bool{false, true} {
		s, p := requestFixture(t)
		s.fences = make(map[*deliveryEpoch]*voiceAttachment)
		g := s.reserveGeneration(3, p)
		if err := s.outputPCM(p, g, []byte{1, 2}); err != nil {
			t.Fatal(err)
		}
		item := <-p.out
		s.finishGeneration()
		if renew {
			s.transitionConversation(renewConversation)
		}
		if item.epoch.revoked.Load() != renew || (p.output == 0) != renew || (p.delivery == nil) != renew {
			t.Fatal("queued audio did not follow original request", renew)
		}
		if renew {
			if err := writeAudio(nil, item.epoch, item.pcm); err != nil {
				t.Fatal(err)
			}
			if item.pcm.state.published.Load() || s.fences[item.epoch] != p {
				t.Fatal("retirement accounting")
			}
		}
	}
}

func TestRequestLateTimerPermit(t *testing.T) {
	for _, id := range []string{startMissionTimer, cancelMissionTimer} {
		t.Run(id, func(t *testing.T) {
			s, p := requestFixture(t)
			p.activityFeatures = []string{activityFeature}
			desc := object{"id": id, "readOnly": false, "tool": dcsTool(id, "Timer.", object{})}
			desc["tool"].(object)["parameters"].(object)["required"] = []any{}
			relay := &attachedCoreRelay{binding: s.activities.selection.Core, calls: make(map[coreRelayCallRef]relayCompletion), available: true, rioTimers: true, capabilities: []object{desc}, moduleTools: map[string]relayModuleTool{id: {}}}
			p.coreRelay = relay
			relay.state = newCoreRelayState(newConversationID(), nil)
			pub := publishTestCore(t, relay.state, "core", 0)
			relay.noticeScope = relayNoticeScope{id: "n", operation: s.operation, publication: pub, activity: s.activities.selection.Revision}
			g := s.reserveGeneration(3, p)
			g.activityCore, g.activityPublication = relay, pub
			ctx, cancel := context.WithCancel(t.Context())
			g.dcs = &dcsTurn{ctx: ctx, cancelCtx: cancel, catalog: &publicationTurn{byName: map[string]*publishedTool{id: {descriptor: desc}}}}
			call := &calls.Call{CallID: "timer", Name: id, Arguments: "{}"}
			if !g.tools.Admit(call, nil, false) {
				t.Fatal("admission")
			}
			s.dispatchPublishedTool(g, s.operation, call, false)
			var d *coreRelayDelivery
			select {
			case item := <-p.out:
				d = item.coreRelay
			case <-time.After(time.Second):
				t.Fatal("timer not queued")
			}
			if !d.beginWrite() {
				t.Fatal("claim")
			}
			s.transitionConversation(renewConversation)
			before := s.shared.Sequence()
			m := object{"type": coreRelayResult, "provider_id": d.frame["provider_id"], "call_id": d.frame["call_id"], "publication_id": d.frame["publication_id"], "conversation_id": d.frame["conversation_id"], "result": "executed", "output": object{"timer_authorized": true}}
			for range 2 {
				if err := s.handleActivityCommand(p, command{kind: coreRelayResult, data: m}); err != nil {
					t.Fatal(err)
				}
			}
			if len(s.outcomes) != 1 || s.outcomes[0].wire["result"] != "rejected" || s.outcomes[0].wire["intent_id"] != id || s.shared.Sequence() != before || len(relay.calls) != 0 {
				t.Fatal("uncommitted timer outcome", s.outcomes)
			}
		})
	}
}

// Done is evaluated by the responder's select before it can acquire the slot.
type waitingResponseContext struct {
	context.Context
	waiting chan struct{}
}

func (c waitingResponseContext) Done() <-chan struct{} {
	select {
	case c.waiting <- struct{}{}:
	default:
	}
	return c.Context.Done()
}

func TestRequestResponderSlot(t *testing.T) {
	s, p := requestFixture(t)
	s.events = make(chan any, 8)
	ctx := waitingResponseContext{t.Context(), make(chan struct{}, 1)}
	s.operation.ctx = ctx
	var calls []byte
	slot := make(chan struct{}, 1)
	s.config.immediate = &responderProvider{slot: slot, respond: func(_ context.Context, pcm []byte) ([]byte, error) { calls = append(calls, pcm[0]); return pcm, nil }}
	slot <- struct{}{}
	for range 3 {
		g := s.reserveGeneration(7, p)
		s.submitDeterministicReply(s.operation, g, []byte{1, 0})
		<-ctx.waiting
		op := s.operation
		s.retireEpoch(p.epoch)
		p.epoch = &deliveryEpoch{}
		if s.admissionBlocked() || s.operation != op {
			<-slot
			s.workers.Wait()
			t.Fatal("unsent local request retained the generation")
		}
		// A cancelled request must release its worker and PCM even if the
		// prior invocation is still using the shared slot.
		exited := make(chan struct{})
		go func() { s.workers.Wait(); close(exited) }()
		select {
		case <-exited:
		case <-time.After(2 * time.Second):
			<-slot
			<-exited
			t.Fatal("canceled worker retained PCM until slot release")
		}
	}
	next := s.reserveGeneration(7, p)
	<-slot
	s.submitDeterministicReply(s.operation, next, []byte{2, 0})
	s.workers.Wait()
	if len(calls) != 1 || calls[0] != 2 || len(s.events) != 4 {
		t.Fatal("wrong responder calls", calls, len(s.events))
	}
}

func TestRequestRefreshAtWriter(t *testing.T) {
	s, p := requestFixture(t)
	p.capabilityNegotiated = true
	p.programAuthority.Store(true)
	p.savedCatalogRefresh = true
	s.operation.programASR = true
	p.send = func(m object) error { return p.enqueue(deliveryItem{message: m}) }
	t.Cleanup(s.dropSavedRefresh)
	for range 2 {
		s.admitRequest(7, p)
		r := s.newSavedProgramRequest(p, "Run flight log.", &savedProgramProposal{command: "flight_log"})
		if !s.requestSavedRefresh(r, s.refreshProviders()) {
			t.Fatal("refresh")
		}
	}
	close(p.out)
	a, b := net.Pipe()
	defer a.Close()
	defer b.Close()
	p.conn = a
	client := deliveryPeer(t, p, b)
	done := make(chan error, 1)
	go func() { done <- s.writeDelivery(p); a.Close() }()
	raw, err := client.readRaw()
	var got object
	if err != nil || json.Unmarshal(raw, &got) != nil || got["request_id"] != float64(s.refresh.id) {
		t.Fatal("wrong refresh", got, err)
	}
	if _, err := client.readRaw(); err != io.EOF {
		t.Fatal("extra refresh", got, err)
	}
	if err := <-done; err != nil {
		t.Fatal(err)
	}
}

func requestAdapter(t *testing.T) (*realtimeFixture, *realtimeProvider) {
	connected := make(chan *realtimeProvider, 1)
	f := newRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		setup := cfg.setup
		cfg.setup = func(ctx context.Context, o object) (streamingProvider, error) {
			provider, err := setup(ctx, o)
			if err == nil {
				connected <- provider.(*realtimeProvider)
			}
			return provider, err
		}
	})
	beginOperation(realPeer(t, f.ln))
	f.watch(f.peers)
	return f, awaitTestValue(t, f.ctx, connected)
}

func TestRequestObsoleteInput(t *testing.T) {
	f, adapter := requestAdapter(t)
	s, p := requestFixture(t)
	s.operation.provider = adapter
	d := &providerDispatch{}
	s.input = &inputLease{request: s.admitRequest(7, p), token: 7, transition: providerCommit, transitionDispatch: d, origin: p, epoch: p.epoch, reply: &command{data: object{"request_id": 73}}}
	if !d.start() {
		t.Fatal("commit")
	}
	s.activities.selection.Revision++
	s.requestScopeChanged()
	ack := providerFact{kind: factCommitted, item: "discard-old", action: providerActionID{kind: providerCommit, turn: 7}}
	s.acknowledgeInput(ack)
	s.acknowledgeInput(ack)
	if s.input != nil || s.generation != nil || len(adapter.dcsHistory) != 1 {
		t.Fatal("missing stale item", adapter.dcsHistory)
	}
	next := s.reserveGeneration(8, p)
	done := make(chan error, 1)
	go func() {
		done <- adapter.writeAction(f.ctx, providerAction{providerActionID: providerActionID{kind: providerCreate, turn: 8}, dispatch: next.createDispatch})
	}()
	if m := f.wsCommand("conversation.item.delete"); m["item_id"] != "discard-old" {
		t.Fatal(m)
	}
	f.provider(object{"type": "conversation.item.deleted", "item_id": "discard-old"})
	f.wsCommand("response.create")
	if err := <-done; err != nil {
		t.Fatal(err)
	}
}

func TestRequestReceiptBeforeTimer(t *testing.T) {
	f, adapter := requestAdapter(t)
	s, p := requestFixture(t)
	op := s.operation
	op.provider = adapter
	s.events = make(chan any, 8)
	g := s.reserveGeneration(7, p)
	op.enqueueNotice("real", "first", "")
	if !s.finishQuietConversationTool(g, &calls.Call{CallID: "original"}, object{"quiet": true, "result": "ok"}) {
		t.Fatal("quiet receipt")
	}
	s.advanceTimerSpeech()
	a := <-op.writes
	if a.kind != providerProgramReceipt || !s.beginProviderWrite(a) {
		t.Fatal("receipt displaced by reminder")
	}
	if err := adapter.writeAction(f.ctx, a); err != nil {
		t.Fatal(err)
	}
	if m := f.wsCommand("conversation.item.create"); m["item"].(object)["call_id"] != "original" {
		t.Fatal(m)
	}
	if err := adapter.writeAction(f.ctx, a); err != nil {
		t.Fatal(err)
	}
	s.advanceTimerSpeech()
	if len(op.writes) != 1 {
		t.Fatal("missing reminder")
	}
	b := <-op.writes
	if !b.announcement || !s.beginProviderWrite(b) {
		t.Fatal("reminder")
	}
	if err := adapter.writeAction(f.ctx, b); err != nil {
		t.Fatal(err)
	}
	f.wsCommand("response.create")
}

func TestRequestMemoryObservationOwner(t *testing.T) {
	s, p := requestFixture(t)
	g := s.reserveGeneration(7, p)
	g.generalExchange = 7
	old := &pilotTurn{owner: g.tools.Owner, origin: p, epoch: p.epoch, generalExchange: 7}
	s.pilot = old
	if s.observeGeneral(g, "{}") != "unverified" || old.selection == nil {
		t.Fatal("lost original observation")
	}
	old.selection = nil
	s.finishGeneration()
	next := s.reserveGeneration(7, p)
	next.generalExchange = 7
	if status := s.observeGeneral(next, "{}"); status != "skipped" || old.selection != nil {
		t.Fatal("attached observation to earlier pilot", status)
	}
}

func TestRequestReceiptOnlyClaimsAtWrite(t *testing.T) {
	client, _ := instructionSocket(t, t.Context())
	adapter := &realtimeProvider{conn: client}
	s, p := requestFixture(t)
	g := s.reserveGeneration(7, p)
	d := g.receiptDispatch()
	d.origin = &instructionSet{activity: "dcs"}
	d.origin.retire()
	a := providerAction{providerActionID: providerActionID{kind: providerProgramReceipt, turn: g.token}, dispatch: d, programReceipt: "discard"}
	s.finishGeneration()
	if err := adapter.writeAction(t.Context(), a); !errors.Is(err, context.Canceled) || d.started() {
		t.Fatal("classified rejected receipt as sent", err)
	}
	if err := adapter.writeAction(t.Context(), a); err != nil || d.started() {
		t.Fatal("replayed receipt", err)
	}
}

func TestRequestProposalTerminalBeforeTranscript(t *testing.T) {
	s, p := requestFixture(t)
	g := s.reserveGeneration(7, p)
	if !g.createDispatch.start() {
		t.Fatal("first response")
	}
	g.response = "proposal"
	g.program.offerPrograms([]capabilitySelection{{}}, nil)
	s.pilot = &pilotTurn{owner: g.tools.Owner, origin: p, epoch: p.epoch, item: "pilot", delivery: &deliveryEpoch{}}
	s.onProvider(providerFact{kind: factSavedProgram, token: g.token, response: g.response, program: &savedProgramProposal{command: "flight_log"}, terminalIDs: []string{"call"}})
	if !g.progress.terminal || !g.program.pending() {
		t.Fatal("missing terminal proposal")
	}
	op := s.operation
	s.activities.selection.Revision++
	s.requestScopeChanged()
	s.receivePilotFinal(providerFact{kind: factPilotFinal, item: "pilot", text: "Run flight log.", reliableASR: true})
	if s.admissionBlocked() || s.operation != op || len(op.writes) != 0 || len(s.capabilityCalls) != 0 {
		t.Fatal("terminal request blocked its successor")
	}
	if !s.admitInput(p, command{data: object{"utterance_id": float64(2)}}) {
		t.Fatal("replacement input")
	}
	s.finishInput()
}

func TestRequestResponderBaseRetirement(t *testing.T) {
	for _, claimed := range []bool{false, true} {
		t.Run(map[bool]string{false: "waiting", true: "claimed"}[claimed], func(t *testing.T) {
			s, p := requestFixture(t)
			s.activities.selection.End("dcs")
			ctx, cancel := context.WithTimeout(t.Context(), 4*time.Second)
			defer cancel()
			wait := waitingResponseContext{ctx, make(chan struct{}, 1)}
			s.events = make(chan any, 8)
			slot := make(chan struct{}, 1)
			called := make(chan byte, 2)
			proceed := make(chan struct{})
			backend := &responderProvider{slot: slot, respond: func(ctx context.Context, pcm []byte) ([]byte, error) {
				called <- pcm[0]
				select {
				case <-proceed:
				case <-ctx.Done():
				}
				return pcm, nil
			}}
			s.config.mode, s.config.immediate = "general", backend
			s.operation.ctx, s.operation.provider, s.operation.writes = wait, backend, nil
			var replies []object
			p.send = func(m object) error {
				if m["type"] == "reply" {
					replies = append(replies, m)
				}
				return nil
			}
			_, authorPeer := requestFixture(t)
			s.peers[authorPeer] = struct{}{}
			submit := func(id int) *baseAuthor {
				aCtx, retire := context.WithCancel(ctx)
				a := &baseAuthor{peer: authorPeer, ctx: aCtx, retire: retire}
				s.baseDefinition = &baseDefinition{author: a}
				c := command{data: object{"request_id": float64(id), "utterance_id": float64(id)}}
				if !s.admitInput(p, c) || s.input == nil || s.input.base != s.baseDefinition {
					t.Fatal("admission")
				}
				if err := s.submit(p, c, []byte{byte(id), 0}); err != nil {
					t.Fatal(err)
				}
				return a
			}
			if !claimed {
				slot <- struct{}{}
			}
			a := submit(1)
			g := s.generation
			if claimed {
				if awaitTestValue(t, ctx, called) != 1 {
					t.Fatal("wrong invocation")
				}
			} else {
				awaitTestValue(t, ctx, wait.waiting)
			}
			s.retireBaseDefinition(a)
			s.retireBaseDefinition(a)
			if claimed {
				if len(replies) != 0 || s.generation != g || !g.createDispatch.started() {
					t.Fatal("claimed response dropped")
				}
				close(proceed)
			} else {
				exited := make(chan struct{})
				go func() { s.workers.Wait(); close(exited) }()
				select {
				case <-exited:
				case <-time.After(time.Second):
					<-slot
					<-exited
					t.Fatalf("worker retained after retirement, replies %v", replies)
				}
				if len(replies) != 1 || replies[0]["request_id"] != float64(1) || replies[0]["reason"] != "definition_required" || replies[0]["result"] != "not_ready" || s.admissionBlocked() || g.tools.Owner.Live() {
					t.Fatal("missing rejection", replies)
				}
				<-slot
				close(proceed)
				submit(2)
				if awaitTestValue(t, ctx, called) != 2 {
					t.Fatal("retired request invoked")
				}
			}
			s.workers.Wait()
			for range 2 {
				s.onProvider(awaitTestValue(t, ctx, s.events).(providerUpdate).fact)
			}
			n := 1
			if !claimed {
				n = 2
			}
			if len(replies) != n || replies[n-1]["request_id"] != float64(n) || replies[n-1]["result"] != "ok" || replies[n-1]["reason"] != "output_active" {
				t.Fatal(replies)
			}
		})
	}
}

func TestRequestExpiredInstructionsAtCommit(t *testing.T) {
	for _, automatic := range []bool{false, true} {
		s, p := requestFixture(t)
		provider := &realtimeProvider{grok: automatic}
		s.operation.provider = provider
		s.config.respondsOnCommit = automatic
		old := &instructionSet{}
		s.guidance = &instructionSet{activity: "dcs"}
		r := s.admitRequest(7, p)
		d := &providerDispatch{}
		d.delivery.Bind(r.Request)
		var replies []object
		p.send = func(m object) error {
			if m["type"] == "reply" {
				replies = append(replies, m)
			}
			return nil
		}
		s.input = &inputLease{request: r, token: 7, origin: p, epoch: p.epoch, transition: providerCommit, transitionDispatch: d, commitContext: &memoryScope{guidance: old}, reply: &command{data: object{"request_id": 73}}}
		if !d.start() {
			t.Fatal("commit")
		}
		old.retire()
		ack := providerFact{kind: factCommitted, item: "rejected", action: providerActionID{kind: providerCommit, turn: 7}}
		s.acknowledgeInput(ack)
		s.acknowledgeInput(ack)
		if len(replies) != 1 || replies[0]["request_id"] != 73 || replies[0]["result"] != "not_ready" || replies[0]["reason"] != "activity_unavailable" {
			t.Fatal(replies)
		}
		if r.Live() || s.input != nil || !provider.retiredInputPending.Load() || len(provider.dcsHistory) != 1 || provider.dcsHistory[0].part.item != "rejected" {
			t.Fatal("rejected input not settled", automatic)
		}
		if g := s.generation; (g != nil) != automatic || g != nil && (!g.rejectedCommit || !g.retired || g.tools.Owner != r.Request) {
			t.Fatal("wrong automatic response owner", automatic)
		}
	}
}

func TestRequestAutomaticCommitAcrossActivity(t *testing.T) {
	s, p := requestFixture(t)
	op := s.operation
	adapter := &realtimeProvider{grok: true}
	op.provider = adapter
	s.config.respondsOnCommit = true
	base := &baseDefinition{general: true}
	d := &providerDispatch{}
	r := s.admitRequest(7, p)
	d.delivery.Bind(r.Request)
	s.input = &inputLease{request: r, token: 7, transition: providerCommit, transitionDispatch: d, origin: p, epoch: p.epoch, reply: &command{data: object{"request_id": 73}}, base: base, dcs: &dcsTurn{commonOnly: true, base: base, ctx: t.Context(), cancelCtx: func() {}}}
	if !d.start() {
		t.Fatal("automatic commit")
	}
	s.activities.selection.Revision++
	s.requestScopeChanged()
	s.acknowledgeInput(providerFact{kind: factCommitted, item: "old-user", action: providerActionID{kind: providerCommit, turn: 7}})
	if s.generation == nil || !s.generation.retired || s.generation.tools.Owner != r.Request {
		t.Fatal("lost original drain")
	}
	s.onProvider(providerFact{kind: factCreated, token: 7, response: "old-reply"})
	if len(op.writes) != 1 || (<-op.writes).kind != providerCancel {
		t.Fatal("automatic reply not canceled")
	}
	s.onProvider(providerFact{kind: factTerminal, token: 7, response: "old-reply", terminalIDs: []string{"old-assistant"}, cancelled: true})
	if s.generation != nil || s.operation != op || !adapter.retiredInputPending.Load() || len(adapter.dcsHistory) != 2 || adapter.dcsHistory[0].part.item != "old-user" || adapter.dcsHistory[1].part.item != "old-assistant" {
		t.Fatal("wrong history", adapter.dcsHistory)
	}
}

func TestRequestActivityModelsRenewal(t *testing.T) {
	for _, stage := range []string{"waiting", "claimed", "normal"} {
		t.Run(stage, func(t *testing.T) {
			ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
			defer cancel()
			s, p := requestFixture(t)
			s.events = make(chan any, 16)
			p.activityFeatures = []string{clientActivityFeature, clientActivityOutputFeature}
			p.capabilityNegotiated, p.capabilityProvider = true, "owner"
			p.publication = &capabilityPublication{peer: p}
			a := &clientActivity{ctx: ctx, definition: &clientActivityDefinition{driven: true, publication: p.publication}, ownerTurn: 1, media: clientActivityMedia{op: s.operation, peer: p, epoch: p.epoch, id: 1, ctx: ctx}}
			s.activities.client = a
			s.activities.view = object{}
			var facts []object
			p.send = func(m object) error {
				if m["event"] == "model_delta" || m["type"] == "client_activity_reply" {
					facts = append(facts, m)
				}
				return nil
			}
			arrived, release := make(chan struct{}, 2), make(chan struct{})
			hold := func() {
				arrived <- struct{}{}
				select {
				case <-release:
				case <-ctx.Done():
				}
			}
			if stage == "waiting" {
				s.config.beforeActivityDispatch = hold
			}
			var calls atomic.Int32
			s.config.activityModel = func(_ context.Context, lane int, _, input string, _ object, emit func(string) bool) (object, error) {
				calls.Add(1)
				if emit != nil {
					emit(input)
				}
				if stage == "claimed" && input == "old" {
					hold()
				}
				return object{"lane": lane}, nil
			}
			start := func(id int, input string) {
				for i, lane := range []string{"primary", "advisory"} {
					m := object{"op": "model", "operation_id": s.operation.state.id, "turn": "1", "media_epoch": "1", "request_id": float64(id + i), "instructions": "brief", "input": input, "schema": object{}, "lane": lane, "public_output": i == 0}
					reply := object{"type": "client_activity_reply", "conversation_id": s.shared.ID(), "request_id": m["request_id"]}
					if result := s.beginClientActivityJob(a, m, reply); result != "pending" {
						t.Fatal(result)
					}
				}
			}
			start(1, "old")
			old := a.modelJobs[0]
			if stage != "normal" {
				for range 2 {
					awaitTestValue(t, ctx, arrived)
				}
				s.transitionConversation(renewConversation)
				close(release)
				s.workers.Wait()
				if stage == "waiting" && calls.Load() != 0 {
					t.Fatal("old worker started", calls.Load())
				}
				if len(s.events) > 0 {
					// An already queued delta still belongs to the first request.
					e := <-s.events
					if d, ok := e.(clientActivityModelDelta); ok {
						s.publishClientActivityModelDelta(d)
					} else {
						s.events <- e
					}
				}
				if len(facts) != 0 {
					t.Fatal("relabeled old output", facts)
				}
				if a.modelJobs[0] != nil || a.modelJobs[1] != nil || a.publicModel != 0 || s.activities.client != a || a.ctx.Err() != nil {
					t.Fatal("wrong scope retired")
				}
				s.config.beforeActivityDispatch = nil
				start(3, "new")
				// Even a reused identifier cannot substitute for the current lease.
				s.publishClientActivityModelDelta(clientActivityModelDelta{job: clientActivityJob{activity: a, media: a.media, turn: 1, publicModel: 3, modelLease: old}, text: "old"})
			}
			s.workers.Wait()
			for len(s.events) > 0 {
				switch e := (<-s.events).(type) {
				case clientActivityModelDelta:
					s.publishClientActivityModelDelta(e)
				case clientActivityJob:
					s.finishClientActivityJob(e)
				}
			}
			expected := "new"
			if stage == "normal" {
				expected = "old"
			}
			if len(facts) != 3 || !a.publicModelComplete {
				t.Fatal(facts)
			}
			for _, m := range facts {
				if m["conversation_id"] != s.shared.ID() || m["event"] == "model_delta" && m["delta"] != expected || m["type"] == "client_activity_reply" && m["result"] != "executed" {
					t.Fatal(m)
				}
			}
		})
	}
}

func TestRequestActivityPlaybackRenewal(t *testing.T) {
	for _, tc := range []struct {
		name           string
		played, want   int
		inFlight, fail bool
	}{{"zero", 0, 0, false, false}, {"partial", 432, 432, false, false}, {"complete", 480, -1, false, false}, {"write success", 432, 432, true, false}, {"write failure", 432, 240, true, true}} {
		t.Run(tc.name, func(t *testing.T) {
			s, p := requestFixture(t)
			s.fences = make(map[*deliveryEpoch]*voiceAttachment)
			a := &clientActivity{ctx: t.Context(), definition: &clientActivityDefinition{publication: &capabilityPublication{peer: p}}, ownerTurn: 1, media: clientActivityMedia{op: s.operation, peer: p, epoch: p.epoch, id: 1, ctx: t.Context()}}
			s.activities.client = a
			s.activities.view = object{}
			ctx, cancel := context.WithTimeout(t.Context(), 4*time.Second)
			defer cancel()
			a.ctx = ctx
			s.events = make(chan any, 12)
			backend := &fixtureActivityAudio{dispatch: make(chan string, 2), terminal: make(chan struct{}, 2), edit: make(chan int, 2), editAck: make(chan struct{}, 2), samples: 480}
			lane := &clientActivityAudioLane{gate: make(chan struct{}, 1), session: backend}
			launch := func(g *generation, control *clientActivityModelAudio, input string) {
				g.createDispatch = g.newDispatch()
				job := clientActivityJob{activity: a, media: a.media, turn: g.token, audioGen: g, modelAudio: control}
				backend.terminal <- struct{}{}
				s.launch(func() { s.runClientActivityAudio(lane, job, "brief", input) })
			}
			g := s.reserveGeneration(1, p)
			audio := &clientActivityModelAudio{stopped: make(chan struct{}), settled: make(chan struct{})}
			g.clientTurn = &clientActivityTurn{activity: a, cancel: func() {}}
			g.activityOutput = &clientActivityOutput{activity: a, media: a.media, turn: 1, request: 1, modelAudio: audio}
			s.startActivityPlaybackDeadline(s.operation)
			launch(g, audio, "first")
			if awaitTestValue(t, ctx, backend.dispatch) != "first" {
				t.Fatal("first dispatch")
			}
			for range 4 {
				e := awaitTestValue(t, ctx, s.events).(clientActivityAudioEvent)
				if e.fact.kind == factPCM {
					if err := s.outputPCM(p, g, e.fact.pcm); err != nil {
						t.Fatal(err)
					}
				}
			}
			d := p.delivery
			d.itemVerified = true
			d.published.Store(true)
			var release chan struct{}
			var written chan error
			if tc.inFlight {
				item := <-p.out
				// The first 240 samples were recorded. Hold the next frame in
				// Write while the session loop accepts progress for that frame.
				d.sent = 240
				item.pcm.offset = 240
				item.pcm.pcm = item.pcm.pcm[480:]
				left, right := net.Pipe()
				defer left.Close()
				defer right.Close()
				entered := make(chan struct{}, 1)
				release = make(chan struct{})
				written = make(chan error, 1)
				conn := &savedProgramWriterConn{Conn: left, write: func(b []byte) (int, error) {
					entered <- struct{}{}
					select {
					case <-release:
					case <-ctx.Done():
						return 0, ctx.Err()
					}
					if tc.fail {
						return 0, io.ErrClosedPipe
					}
					return len(b), nil
				}}
				go func() { written <- writeAudio(conn, item.epoch, item.pcm) }()
				awaitTestValue(t, ctx, entered)
				if err := p.handle(command{kind: "playback", data: object{"operation_id": p.id(), "output_id": float64(p.output), "played_samples": float64(tc.played), "state": "playing"}}); err != nil || p.played != tc.played {
					t.Fatal("progress", err, p.played)
				}
			} else {
				d.sent, p.played = 480, tc.played
				d.complete.Store(true)
			}
			output := p.output
			s.finishGeneration()
			s.clientActivityDrained(p)
			s.transitionConversation(renewConversation)
			if tc.inFlight {
				select {
				case <-audio.settled:
					t.Errorf("premature settlement at %d", audio.samples)
				default:
				}
				close(release)
				if err := awaitTestValue(t, ctx, written); (err != nil) != tc.fail {
					t.Fatal(err)
				}
			}
			select {
			case <-audio.settled:
				if audio.samples != tc.want {
					t.Fatal(audio.samples)
				}
			default:
				t.Fatal("activity lane retained")
			}
			if s.operation.activityPlaybackDeadline != nil || s.activities.client != a {
				t.Fatal("playback deadline or activity")
			}
			if ok, err := s.handleInterruption(p, command{kind: "playback", data: object{"output_id": float64(output)}}); err != nil || !ok || audio.samples != tc.want {
				t.Fatal("late playback changed settlement", err)
			}
			if pos := awaitTestValue(t, ctx, backend.edit); pos != tc.want {
				t.Fatal(pos)
			}
			a.media.epoch = p.epoch
			next := &clientActivityModelAudio{stopped: make(chan struct{}), settled: make(chan struct{})}
			launch(s.reserveGeneration(2, p), next, "second")
			if len(backend.dispatch) != 0 || len(lane.gate) != 1 {
				t.Fatal("lane released before settlement")
			}
			backend.editAck <- struct{}{}
			if awaitTestValue(t, ctx, backend.dispatch) != "second" {
				t.Fatal("next dispatch")
			}
			next.finish(-1)
			backend.editAck <- struct{}{}
			s.workers.Wait()
			if len(backend.edit) != 1 || <-backend.edit != -1 || lane.failed {
				t.Fatal("duplicate history edit")
			}
		})
	}
}

func TestRequestActivityInterruptedPosition(t *testing.T) {
	for _, tc := range []struct {
		name                                string
		separate, fail, explicit, drop, ptt bool
		want                                int
	}{
		{name: "same writer", drop: true, want: 432},
		{name: "separate writer", separate: true, drop: true, want: 432},
		{name: "failed media write", separate: true, fail: true, drop: true, want: 240},
		{name: "stop same writer", explicit: true, want: 432},
		{name: "stop separate writer", separate: true, explicit: true, want: 432},
		{name: "stop then readiness loss", separate: true, explicit: true, drop: true, want: 432},
		{name: "stop then write failure", separate: true, fail: true, explicit: true, drop: true, want: 240},
		{name: "stop unavailable", explicit: true},
		{name: "stop unavailable separate", explicit: true, separate: true, drop: true},
		{name: "PTT", explicit: true, ptt: true, want: 432},
		{name: "stop same writer fails", explicit: true, fail: true, drop: true, want: 240},
		{name: "PTT same writer fails", explicit: true, ptt: true, fail: true, drop: true, want: 240},
		{name: "PTT separate", explicit: true, ptt: true, separate: true, want: 432},
		{name: "PTT unavailable", explicit: true, ptt: true},
		{name: "PTT unavailable separate", explicit: true, ptt: true, separate: true},
		{name: "PTT failure", explicit: true, ptt: true, separate: true, fail: true, drop: true, want: 240},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ctx, cancel := context.WithTimeout(t.Context(), 4*time.Second)
			defer cancel()
			s, p := requestFixture(t)
			s.ctx = ctx
			s.events = make(chan any, 8)
			s.fences = make(map[*deliveryEpoch]*voiceAttachment)
			owner := p
			if tc.separate {
				_, owner = requestFixture(t)
				s.peers[owner] = struct{}{}
			}
			owner.activityFeatures = []string{clientActivityFeature, clientActivityOutputFeature}
			owner.capabilityNegotiated, owner.capabilityProvider = true, "activity"
			owner.publication = &capabilityPublication{peer: owner}
			a := &clientActivity{incarnation: "original", ctx: ctx, definition: &clientActivityDefinition{driven: true, publication: owner.publication}, ownerTurn: 3, media: clientActivityMedia{op: s.operation, peer: p, epoch: p.epoch, id: 7, ctx: ctx}}
			s.activities.client = a
			s.operation.activityOwner = a
			audio := &clientActivityModelAudio{stopped: make(chan struct{}), settled: make(chan struct{})}
			g := s.reserveGeneration(3, p)
			g.clientTurn = &clientActivityTurn{activity: a, cancel: func() {}}
			g.activityOutput = &clientActivityOutput{activity: a, media: a.media, turn: 3, request: 11, modelAudio: audio}
			if err := s.outputPCM(p, g, testPCM(480, 7)); err != nil {
				t.Fatal(err)
			}
			d := p.delivery
			output := p.output
			s.finishGeneration()
			item := <-p.out
			d.sent = 240
			item.pcm.offset = 240
			item.pcm.pcm = item.pcm.pcm[480:]
			p.out <- item
			entered, release := make(chan struct{}, 1), make(chan struct{})
			facts := make(chan object, 8)
			prepare := func(peer *voiceAttachment) {
				left, right := net.Pipe()
				t.Cleanup(func() { left.Close(); right.Close() })
				peer.send = func(m object) error { return peer.enqueue(deliveryItem{message: m}) }
				peer.conn = &savedProgramWriterConn{Conn: left, write: func(b []byte) (int, error) {
					var m object
					if err := json.Unmarshal(b, &m); err != nil {
						return 0, err
					}
					switch m["type"] {
					case "output_audio":
						entered <- struct{}{}
						select {
						case <-release:
						case <-ctx.Done():
							return 0, ctx.Err()
						}
						if tc.fail {
							return 0, io.ErrClosedPipe
						}
					case "client_activity_fact":
						facts <- m
					}
					return len(b), nil
				}}
			}
			// The media writer checks the owner's connection before sending PCM.
			prepare(p)
			if tc.separate {
				prepare(owner)
			}
			start := func(peer *voiceAttachment) <-chan error {
				done := make(chan error, 1)
				go func() { done <- s.writeDelivery(peer) }()
				return done
			}
			mediaDone := start(p)
			var ownerDone <-chan error
			if tc.separate {
				ownerDone = start(owner)
			}
			awaitTestValue(t, ctx, entered)
			p.revoke = func(ending bool) error { return s.revoke(p, ending) }
			if tc.explicit {
				p.interrupt = func(c command) (bool, error) { return s.handleInterruption(p, c) }
				p.mediaOwner = true
				s.operation.provider = &realtimeProvider{}
				p.played = 240
				stop := object{"kind": "position_estimated", "output_id": float64(output), "played_samples": float64(432)}
				if tc.want == 0 {
					stop = object{"kind": "position_unavailable", "output_id": float64(output)}
				}
				c := command{kind: "playback", data: object{"operation_id": p.id(), "state": "aborted", "interruption": stop}}
				if tc.ptt {
					c = command{kind: "utterance_start", data: object{"operation_id": p.id(), "request_id": float64(13), "utterance_id": float64(1), "interruption": stop}}
				}
				if err := p.handle(c); err != nil {
					t.Fatal(err)
				}
				if s.operation.interrupt.current == nil {
					t.Fatal("stop not accepted")
				}
				s.syncClientActivityMedia()
			} else if err := p.handle(command{kind: "playback", data: object{"operation_id": p.id(), "output_id": float64(output), "played_samples": float64(432), "state": "playing"}}); err != nil {
				t.Fatal(err)
			}
			if tc.drop {
				if err := p.handle(command{kind: "media_ready", data: object{"ready": false, "request_id": float64(12)}}); err != nil {
					t.Fatal(err)
				}
				s.syncClientActivityMedia()
			}
			if tc.want > 0 {
				select {
				case <-audio.settled:
					t.Fatal("settled before frame completion")
				default:
				}
			}
			close(release)
			if tc.explicit && !tc.drop {
				fence := awaitTestValue(t, ctx, s.events).(writerFence)
				delete(s.fences, fence.epoch)
				s.interruptionFenced(fence.epoch)
				if !s.operation.interrupt.current.confirmed {
					t.Fatal("unconfirmed correction")
				}
			}
			close(p.out)
			if tc.separate {
				close(owner.out)
			}

			if err := awaitTestValue(t, ctx, mediaDone); (err != nil) != tc.fail {
				t.Fatal(err)
			}
			if ownerDone != nil {
				if err := awaitTestValue(t, ctx, ownerDone); err != nil {
					t.Fatal(err)
				}
			}
			if tc.fail && !tc.separate {
				// A failed shared connection can settle history but cannot send facts.
				select {
				case <-audio.settled:
				default:
					t.Fatal("failed frame not settled")
				}
				if audio.samples != tc.want || len(facts) != 0 {
					t.Fatal(audio.samples, len(facts))
				}
				return
			}
			wantFacts := 2
			if tc.explicit && tc.drop {
				wantFacts++
			}
			if len(facts) != wantFacts {
				t.Fatal("interruption and media required", len(facts))
			}
			first, next := <-facts, <-facts
			if first["event"] != "interrupted" || first["media_epoch"] != "7" || first["request_id"] != float64(11) || first["output_id"] != float64(output) || first["turn"] != "3" || first["operation_id"] != s.operation.state.id || first["conversation_id"] != s.shared.ID() || first["incarnation"] != "original" || next["event"] != "media" || next["media_epoch"] != "8" {
				t.Fatal(first, next)
			}
			if wantFacts == 3 {
				if last := <-facts; last["event"] != "media" || last["media_epoch"] != "9" || last["operation_id"] != nil {
					t.Fatal(last)
				}
			}
			select {
			case <-audio.settled:
				if audio.samples != tc.want || first["samples"] != float64(audio.samples) {
					t.Fatalf("owner %v, provider %d, want %d", first["samples"], audio.samples, tc.want)
				}
			default:
				t.Fatal("unsettled")
			}
		})
	}
}

func TestRequestTimerPlaybackFence(t *testing.T) {
	for _, drained := range []bool{false, true} {
		s, p := requestFixture(t)
		s.events = make(chan any, 8)
		s.fences = make(map[*deliveryEpoch]*voiceAttachment)
		op := s.operation
		op.provider = &realtimeProvider{}
		left, right := net.Pipe()
		t.Cleanup(func() { left.Close(); right.Close() })
		var frames []object
		p.conn = &savedProgramWriterConn{Conn: left, write: func(b []byte) (int, error) {
			var m object
			if err := json.Unmarshal(b, &m); err != nil {
				return 0, err
			}
			frames = append(frames, m)
			return len(b), nil
		}}
		flush := func() {
			close(p.out)
			if err := s.writeDelivery(p); err != nil {
				t.Fatal(err)
			}
			p.out = make(chan deliveryItem, 8)
		}
		speak := func(id string) int {
			op.enqueueNotice("real", id, "")
			s.advanceTimerSpeech()
			if len(op.writes) != 1 || s.generation == nil {
				t.Fatal("missing timer", id)
			}
			if a := <-op.writes; !a.announcement || !s.beginProviderWrite(a) {
				t.Fatal("timer claim")
			}
			if err := s.outputPCM(p, s.generation, []byte{1, 2}); err != nil {
				t.Fatal(err)
			}
			if err := p.enqueue(deliveryItem{epoch: p.epoch, completed: p.delivery, message: object{"type": "output_done", "operation_id": p.id(), "output_id": p.output, "final_samples": 1}}); err != nil {
				t.Fatal(err)
			}
			s.finishGeneration()
			flush()
			if len(s.events) != 1 {
				t.Fatal("expected one completion")
			}
			if event, ok := (<-s.events).(writerFinal); !ok || event.state != p.delivery {
				t.Fatal("writer completion")
			}
			return p.output
		}
		first := speak("first")
		if drained {
			if err := p.handle(command{kind: "playback", data: object{"operation_id": p.id(), "output_id": float64(first), "state": "complete", "played_samples": float64(1)}}); err != nil {
				t.Fatal(err)
			}
		}
		s.activities.selection.Revision++
		s.requestScopeChanged()
		flush()
		if !drained {
			if len(s.events) != 1 {
				t.Fatal("missing writer fence")
			}
			fence := (<-s.events).(writerFence)
			delete(s.fences, fence.epoch)
		}
		second := speak("second")
		if !drained {
			if len(frames) != 5 || frames[2]["type"] != "output_abort" || frames[2]["output_id"] != float64(first) || frames[2]["operation_id"] != p.id() {
				t.Fatal("original output still occupies receiver", frames)
			}
		} else if len(frames) != 4 {
			t.Fatal("drained output aborted", frames)
		}
		if frames[0]["type"] != "output_audio" || frames[1]["type"] != "output_done" || frames[len(frames)-2]["type"] != "output_audio" || frames[len(frames)-2]["output_id"] != float64(second) || second == first {
			t.Fatal(frames)
		}
	}
}

func TestRequestArmedProgramOwner(t *testing.T) {
	for _, stage := range []string{"timer", "reply", "unarmed", "other_device", "refresh"} {
		t.Run(stage, func(t *testing.T) {
			s, p := requestFixture(t)
			p.capabilityNegotiated = true
			p.programAuthority.Store(true)
			p.capabilityProvider = newConversationID()
			s.operation.programASR = true
			s.operation.provider = &realtimeProvider{}
			def := object{"id": "flight_log", "readOnly": false, "tool": dcsTool("flight_log", "Log a fixture.", object{}), "saved_program": object{"device": "Desk", "confirmation": "always", "success": "completed", "feedback": "quiet"}}
			def["tool"].(object)["parameters"].(object)["required"] = []any{}
			publish := func() {
				p.publication = &capabilityPublication{peer: p, revision: newConversationID(), descriptors: []object{def}}
			}
			publish()
			original := s.admitRequest(1, p)
			r := s.newSavedProgramRequest(p, "Run flight log.", &savedProgramProposal{command: "flight_log", inputs: object{}, request: "Run flight log."})
			r.selection = s.savedProgramChoices()[0]
			r.policy = def["saved_program"].(object)
			r.armed = stage != "unarmed"
			s.programRequest = r
			if stage == "other_device" {
				_, next := requestFixture(t)
				s.current, p = next, next
			}
			if stage == "reply" || stage == "unarmed" || stage == "other_device" {
				if !s.admitInput(p, command{data: object{"utterance_id": float64(1)}}) {
					t.Fatal("pilot admission")
				}
				defer s.finishInput()
				if (s.input.programReply != nil) != (stage == "reply") {
					t.Fatal("wrong reply eligibility")
				}
				if next := s.input.programReply; next != nil && (next != s.programRequest || !next.originCurrent(s) || s.input.request == original || original.Live()) {
					t.Fatal("invalid handoff")
				}
				return
			}
			if stage == "timer" {
				s.operation.enqueueNotice("real", "timer", "")
				s.advanceTimerSpeech()
				if len(s.operation.writes) != 1 || !s.beginProviderWrite(<-s.operation.writes) {
					t.Fatal("timer admission")
				}
				s.finishGeneration()
			}
			publish()
			s.refreshSavedProgramIfChanged()
			if stage == "timer" {
				if s.programRequest != nil || s.generation != nil || len(s.operation.writes) != 0 || len(s.capabilityCalls) != 0 {
					t.Fatal("timer adopted the old proposal")
				}
			} else if s.generation == nil || s.generation.tools.Owner != original.Request || len(s.operation.writes) != 1 || len(s.capabilityCalls) != 0 {
				t.Fatal("original prompt lost")
			}
		})
	}
}

func TestRequestRejectedCommitDetach(t *testing.T) {
	for _, ended := range []bool{true, false} {
		s, p := requestFixture(t)
		s.config.respondsOnCommit = true
		if ended {
			s.config.foreground = &frontendLifetime{}
		}
		op := s.operation
		op.cancel = func() {}
		closed := make(chan struct{})
		op.provider = &realtimeProvider{grok: true}
		if ended {
			op.provider = &retiredSetupProvider{closed: closed}
		}
		s.retiring = make(map[*voiceAttachment]struct{})
		left, right := net.Pipe()
		p.conn = left
		t.Cleanup(func() { left.Close(); right.Close() })
		p.send = func(m object) error { return p.enqueue(deliveryItem{message: m}) }
		for len(p.out) < cap(p.out) {
			p.out <- deliveryItem{}
		}
		expired := &instructionSet{}
		expired.retired.Store(true)
		d := &providerDispatch{}
		r := s.admitRequest(7, p)
		s.input = &inputLease{request: r, token: 7, transition: providerCommit, transitionDispatch: d, origin: p, epoch: p.epoch, reply: &command{data: object{"request_id": float64(73)}}, commitContext: &memoryScope{guidance: expired}}
		if !d.start() {
			t.Fatal("commit")
		}
		ack := providerFact{kind: factCommitted, item: "discard-old", action: providerActionID{kind: providerCommit, turn: 7}}
		s.acknowledgeInput(ack)
		s.acknowledgeInput(ack)
		s.workers.Wait()
		delete(s.retiring, p)
		if s.input != nil || s.current != nil || r.Live() {
			t.Fatal("rejected input remained active")
		}
		if ended {
			select {
			case <-closed:
			default:
				t.Fatal("provider still running")
			}
			if s.operation != nil || s.generation != nil || s.admissionBlocked() {
				t.Fatal("ended provider acquired a drain")
			}
		} else if s.operation != op || s.generation == nil || !s.generation.rejectedCommit || !s.generation.retired || s.generation.tools.Owner != r.Request {
			t.Fatal("surviving provider lost its drain")
		}
	}
}
