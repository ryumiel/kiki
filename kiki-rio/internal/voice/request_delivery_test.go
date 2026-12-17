package voice

import (
	"context"
	"errors"
	"net"
	"sync/atomic"
	"testing"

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
				s.input = &inputLease{token: 7, transition: providerCommit, transitionDispatch: d, origin: p, epoch: p.epoch, reply: c, activityRevision: s.activities.selection.Revision, dcs: &dcsTurn{ctx: t.Context(), cancelCtx: func() {}}}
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
