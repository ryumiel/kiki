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
	for _, event := range []string{"cancel", "grant", "instructions", "replay"} {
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
