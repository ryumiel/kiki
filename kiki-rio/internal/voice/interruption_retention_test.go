package voice

import (
	"context"
	"errors"
	"fmt"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

type historyLookupCounts struct {
	active  int
	retired int
	wire    int
}

func historyLookups(op *voiceOperation) historyLookupCounts {
	state := &op.interrupt
	counts := historyLookupCounts{active: len(state.history), retired: len(state.retiredHistory)}
	if edits := op.provider.(*realtimeProvider).edits.Load(); edits != nil {
		counts.wire = len(*edits)
	}
	return counts
}

func sendHistoryRetentionAnswer(f *realtimeFixture, p peer, op any, turn, endRequest int, item string) any {
	pcm := testPCM(19, 23)
	sendInputFrame(p, op, turn, 0, pcm)
	endInput(p, op, endRequest, turn, len(pcm)/2)
	response := fmt.Sprintf("history-response-%d", turn)
	f.provider(responseCreated(response, f.create(pcm)))
	p.reply(endRequest)
	f.provider(assistantItem(response, item))
	audio := responsePCM(response, testPCM(48, turn+7))
	audio["item_id"] = item
	f.provider(audio)
	p.status(op, false, true)
	output := p.read("output_audio")["output_id"]
	part := responsePartDone(response)
	part["item_id"] = item
	f.provider(part)
	terminal := responseTerminal(response)
	terminal["response"].(object)["output"].([]object)[0]["id"] = item
	f.provider(terminal)
	p.read("output_done")
	return output
}

func TestRealtimeInterruptionReclaimsSettledHistory(t *testing.T) {
	clock := newInterruptionClock()
	observations := make(chan correctionObservation, 8)
	writeHandled := make(chan historyLookupCounts, 1)
	ackHandled := make(chan historyLookupCounts, 1)
	release := make(chan struct{})
	free := sync.OnceFunc(func() { close(release) })
	var owner *voiceOperation // Accessed only in the owner callbacks.
	fixture := newRealtimeTransportFixture(t, nil, nil, func(cfg *serviceConfig) {
		clock.configure(cfg)
		cfg.observeCorrection = func(v correctionObservation) { observations <- v }
		cfg.beforeInterruptionResult = func(ctx context.Context, result interruptionWriteResult) {
			if result.action.edit.part.item == "history-item-65" {
				select {
				case <-release:
				case <-ctx.Done():
				}
			}
		}
		cfg.afterInterruptionResult = func(result interruptionWriteResult, current bool) {
			if current && result.action.edit.part.item != "" {
				owner = result.op
				writeHandled <- historyLookups(owner)
			}
		}
		cfg.afterProviderFact = func(fact providerFact) {
			if fact.kind == factHistoryEdited && fact.action.turn != 0 && owner != nil {
				ackHandled <- historyLookups(owner)
			}
		}
	}, realtimeTestTransport{timeout: 10 * time.Second})
	t.Cleanup(free)
	p := realPeer(t, fixture.ln)
	p.c.SetDeadline(time.Now().Add(10 * time.Second))
	op := beginOperation(p)
	fixture.watch(fixture.peers)
	requestTurn(p, op, 4, 1, false)
	for turn := 1; turn <= 66; turn++ {
		endRequest := 5 + 2*(turn-1)
		startRequest := endRequest + 1
		item := fmt.Sprintf("history-item-%d", turn)
		output := sendHistoryRetentionAnswer(fixture, p, op, turn, endRequest, item)
		report := estimatedStop(output, 24)
		kind := "conversation.item.truncate"
		if turn%2 == 0 {
			report = object{"kind": "position_unavailable", "output_id": output}
			kind = "conversation.item.delete"
		}
		stopAndStart(p, op, startRequest, turn+1, report)
		p.status(op, false, false)
		edit := assertEdit(fixture, kind, item, 1)
		ack := editACK(edit, fmt.Sprintf("history-ack-%d", turn))
		pending := historyLookupCounts{active: 1, retired: turn - 1, wire: 1}
		reclaimed := historyLookupCounts{retired: turn}
		if turn == 65 {
			fixture.provider(ack)
			if got := awaitTestValue(t, fixture.ctx, ackHandled); got != pending {
				t.Fatalf("turn %d ACK before write result: lookups %+v, want %+v", turn, got, pending)
			}
			heartbeat(p)
			fixture.noCreate()
			free()
			if got := awaitTestValue(t, fixture.ctx, writeHandled); got != reclaimed {
				t.Fatalf("turn %d write result after ACK: lookups %+v, want %+v", turn, got, reclaimed)
			}
		} else {
			if got := awaitTestValue(t, fixture.ctx, writeHandled); got != pending {
				t.Fatalf("turn %d write result before ACK: lookups %+v, want %+v", turn, got, pending)
			}
			if turn == 66 {
				heartbeat(p)
				fixture.noCreate()
			}
			fixture.provider(ack)
			if got := awaitTestValue(t, fixture.ctx, ackHandled); got != reclaimed {
				t.Fatalf("turn %d ACK after write result: lookups %+v, want %+v", turn, got, reclaimed)
			}
		}
		outputID := int(output.(float64))
		awaitCorrection(fixture, observations, func(o correctionObservation) bool {
			return o.output == outputID && o.resolved && o.confirmed && !o.confirmedLate
		})
		p.reply(startRequest)
		p.status(op, true, false)
	}

	// Turn 66's admission must also accept actual PCM and make exactly one
	// provider create. Every earlier successor already traversed this path.
	pcm := testPCM(19, 23)
	sendInputFrame(p, op, 67, 0, pcm)
	endInput(p, op, 137, 67, len(pcm)/2)
	fixture.create(pcm)
	p.reply(137)
	fixture.wsBarrier()
	heartbeat(p)
	fixture.noCreate()
}

func TestRealtimeInterruptionCannotRebindRetiredHistory(t *testing.T) {
	clock := newInterruptionClock()
	observations := make(chan correctionObservation, 12)
	fixture := newRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		clock.configure(cfg)
		cfg.observeCorrection = func(v correctionObservation) { observations <- v }
	})
	p := realPeer(t, fixture.ln)
	op := beginOperation(p)
	fixture.watch(fixture.peers)
	requestTurn(p, op, 4, 1, false)
	item := "history-reused-item"
	first := sendHistoryRetentionAnswer(fixture, p, op, 1, 5, item)
	stopAndStart(p, op, 6, 2, estimatedStop(first, 24))
	p.status(op, false, false)
	edit := assertEdit(fixture, "conversation.item.truncate", item, 1)
	original := editACK(edit, "original-history-ack")
	fixture.provider(original)
	awaitCorrection(fixture, observations, func(o correctionObservation) bool { return o.resolved && o.confirmed })
	p.reply(6)
	p.status(op, true, false)

	// A separate response claims the exact same wire key. The provider
	// ACK supplies no client action ID, even with a fresh provider event ID.
	second := sendHistoryRetentionAnswer(fixture, p, op, 2, 7, item)
	stopAndStart(p, op, 8, 3, estimatedStop(second, 24))
	p.status(op, false, false)
	fixture.provider(original)
	fixture.provider(editACK(edit, "new-event-old-history-key"))
	fixture.wsBarrier()
	heartbeat(p)
	fixture.noCreate()
	clock.expire(true)
	secondID := int(second.(float64))
	awaitCorrection(fixture, observations, func(o correctionObservation) bool {
		if o.output == secondID && (o.confirmed || o.confirmedLate) {
			t.Fatal("an ACK for a retired wire key affected the new output")
		}
		return o.output == secondID && o.resolved
	})
	assertSuccessor(fixture, p, op, 8, 3)
}

func TestRealtimeInterruptionRejectedHistoryIsNotReclaimed(t *testing.T) {
	clock := newInterruptionClock()
	observations := make(chan correctionObservation, 8)
	writes := make(chan historyLookupCounts, 1)
	receipts := make(chan historyLookupCounts, 2)
	var owner *voiceOperation
	fixture := newRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		clock.configure(cfg)
		cfg.observeCorrection = func(v correctionObservation) { observations <- v }
		cfg.afterInterruptionResult = func(result interruptionWriteResult, current bool) {
			if current && result.action.kind == providerTruncate {
				owner = result.op
				writes <- historyLookups(owner)
			}
		}
		cfg.afterProviderFact = func(fact providerFact) {
			if owner != nil && (fact.kind == factHistoryEdited || fact.kind == factHistoryRejected) {
				receipts <- historyLookups(owner)
			}
		}
	})
	p := realPeer(t, fixture.ln)
	op := beginOperation(p)
	fixture.watch(fixture.peers)
	startAnswer(fixture, p, op)
	output := sendAnswer(fixture, p, op, 48, true)
	stopAndStart(p, op, 6, 2, estimatedStop(output, 48))
	p.status(op, false, false)
	edit := assertEdit(fixture, "conversation.item.truncate", "assistant-r1", 2)
	pending := historyLookupCounts{active: 1, wire: 1}
	if got := awaitTestValue(t, fixture.ctx, writes); got != pending {
		t.Fatalf("write result retired an unacknowledged edit: %+v", got)
	}
	fixture.provider(object{"type": "error", "error": object{"event_id": edit["event_id"], "code": "correction_rejected"}})
	if got := awaitTestValue(t, fixture.ctx, receipts); got != pending {
		t.Fatalf("rejection retired its edit: %+v", got)
	}
	clock.expire(true)
	p.reply(6)
	p.status(op, true, false)
	fixture.provider(editACK(edit, "contradictory-success"))
	if got := awaitTestValue(t, fixture.ctx, receipts); got != pending {
		t.Fatalf("contradictory success retired a rejected edit: %+v", got)
	}
	heartbeat(p)
	fixture.noCreate()
	for len(observations) > 0 {
		if v := <-observations; v.confirmed || v.confirmedLate {
			t.Fatal("rejected edit was confirmed")
		}
	}
}

func TestRealtimeInterruptionKeepsUnacknowledgedHistoryBound(t *testing.T) {
	clock := newInterruptionClock()
	writes := make(chan historyLookupCounts, 1)
	timers := make(chan chan time.Time, 1)
	fixture := newRealtimeTransportFixture(t, nil, nil, func(cfg *serviceConfig) {
		cfg.correctionNow = clock.now
		cfg.correctionTimer = func(time.Duration) (<-chan time.Time, func()) {
			// Match the real timer's ownership. A queued notification from
			// an expired correction must never reach the next correction.
			tick := make(chan time.Time, 1)
			timers <- tick
			return tick, func() {}
		}
		cfg.afterInterruptionResult = func(result interruptionWriteResult, current bool) {
			if current && result.action.kind == providerTruncate {
				writes <- historyLookups(result.op)
			}
		}
	}, realtimeTestTransport{timeout: 10 * time.Second})
	expire := func() {
		tick := awaitTestValue(t, fixture.ctx, timers)
		clock.expire(false)
		tick <- clock.now()
	}
	p := realPeer(t, fixture.ln)
	p.c.SetDeadline(time.Now().Add(10 * time.Second))
	op := beginOperation(p)
	fixture.watch(fixture.peers)
	requestTurn(p, op, 4, 1, false)
	for turn := 1; turn <= maxHistoryEdits; turn++ {
		endRequest := 5 + 2*(turn-1)
		item := fmt.Sprintf("unacknowledged-item-%d", turn)
		output := sendHistoryRetentionAnswer(fixture, p, op, turn, endRequest, item)
		stopAndStart(p, op, endRequest+1, turn+1, estimatedStop(output, 24))
		p.status(op, false, false)
		assertEdit(fixture, "conversation.item.truncate", item, 1)
		if got := awaitTestValue(t, fixture.ctx, writes); got != (historyLookupCounts{active: turn, wire: turn}) {
			t.Fatalf("turn %d lost unacknowledged evidence: %+v", turn, got)
		}
		expire()
		p.reply(endRequest + 1)
		p.status(op, true, false)
	}
	turn := maxHistoryEdits + 1
	endRequest := 5 + 2*(turn-1)
	output := sendHistoryRetentionAnswer(fixture, p, op, turn, endRequest, "unacknowledged-cap")
	stopAndStart(p, op, endRequest+1, turn+1, estimatedStop(output, 24))
	p.status(op, false, false)
	fixture.wsBarrier()
	heartbeat(p)
	fixture.noCreate()
	expire()
	assertSuccessor(fixture, p, op, endRequest+1, turn+1)
}

type uncertainHistoryProvider struct{ *realtimeProvider }

func (p uncertainHistoryProvider) writeAction(ctx context.Context, action providerAction) error {
	err := p.realtimeProvider.writeAction(ctx, action)
	if err == nil && action.kind == providerTruncate {
		// The fake provider actually receives the edit over WebSocket.
		// Only the writer result delivered to the owner is uncertain.
		return errors.New("synthetic uncertain history write")
	}
	return err
}

func TestRealtimeInterruptionRejectsExpiredConflictingHistoryReceipt(t *testing.T) {
	clock := newInterruptionClock()
	observations := make(chan correctionObservation, 8)
	writes := make(chan interruptionWriteResult, 1)
	receipts := make(chan historyLookupCounts, 2)
	sampledBeforeCutoff := make(chan struct{})
	var sampleAfterACK atomic.Bool
	var owner *voiceOperation
	fixture := newRealtimeFixtureWithConfig(t, nil, nil, func(cfg *serviceConfig) {
		clock.configure(cfg)
		cfg.correctionNow = func() time.Time {
			now := clock.now()
			if sampleAfterACK.CompareAndSwap(true, false) {
				close(sampledBeforeCutoff)
			}
			return now
		}
		setup := cfg.setup
		cfg.setup = func(ctx context.Context, prompts object) (streamingProvider, error) {
			provider, err := setup(ctx, prompts)
			if err != nil {
				return nil, err
			}
			return uncertainHistoryProvider{provider.(*realtimeProvider)}, nil
		}
		cfg.observeCorrection = func(v correctionObservation) { observations <- v }
		cfg.afterInterruptionResult = func(result interruptionWriteResult, current bool) {
			if current && result.action.kind == providerTruncate {
				owner = result.op
				writes <- result
			}
		}
		cfg.afterProviderFact = func(fact providerFact) {
			if owner != nil && (fact.kind == factHistoryEdited || fact.kind == factHistoryRejected) {
				if fact.kind == factHistoryEdited {
					sampleAfterACK.Store(true)
				}
				state := &owner.interrupt
				edits := owner.provider.(uncertainHistoryProvider).edits.Load()
				receipts <- historyLookupCounts{active: len(state.history), retired: len(state.retiredHistory), wire: len(*edits)}
			}
		}
	})
	p := realPeer(t, fixture.ln)
	op := beginOperation(p)
	fixture.watch(fixture.peers)
	startAnswer(fixture, p, op)
	output := sendAnswer(fixture, p, op, 48, true)
	stopAndStart(p, op, 6, 2, estimatedStop(output, 48))
	p.status(op, false, false)
	edit := assertEdit(fixture, "conversation.item.truncate", "assistant-r1", 2)
	if write := awaitTestValue(t, fixture.ctx, writes); write.err == nil || !write.action.dispatch.started() {
		t.Fatal("expected an uncertain result for a dispatched edit")
	}
	pending := historyLookupCounts{active: 1, wire: 1}
	fixture.provider(editACK(edit, "before-cutoff-success"))
	if got := awaitTestValue(t, fixture.ctx, receipts); got != pending {
		t.Fatalf("ACK confirmed an uncertain write before cutoff: %+v", got)
	}
	waitSignal(t, fixture.ctx, sampledBeforeCutoff)
	fixture.noCreate()
	// The ACK's trailing owner check has captured the old time. The
	// rejection is the next event, without delivering the timer.
	clock.expire(false)
	fixture.provider(object{"type": "error", "error": object{"event_id": edit["event_id"], "code": "correction_rejected"}})
	if got := awaitTestValue(t, fixture.ctx, receipts); got != pending {
		t.Fatalf("rejection at cutoff confirmed or retired contradictory evidence: %+v", got)
	}
	awaitCorrection(fixture, observations, func(o correctionObservation) bool {
		if o.confirmed || o.confirmedLate {
			t.Fatal("rejected edit was confirmed")
		}
		return o.resolved
	})
	assertSuccessor(fixture, p, op, 6, 2)
}
