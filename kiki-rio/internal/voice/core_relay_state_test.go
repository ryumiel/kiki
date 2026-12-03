package voice

import "testing"

func publishTestCore(t *testing.T, relay *coreRelayState, instance string, previous uint64) uint64 {
	t.Helper()
	publication, result := relay.publish(instance, previous)
	if result != coreRelayAccepted || publication == 0 {
		t.Fatalf("publish %q after %d returned (%d, %v)", instance, previous, publication, result)
	}
	return publication
}

func queueTestRelayCall(t *testing.T, relay *coreRelayState, publication uint64, writing bool) *coreRelayCall {
	t.Helper()
	call := relay.queue("conversation", publication)
	if call == nil || writing && !call.beginWrite() {
		t.Fatal("could not admit Core call")
	}
	return call
}

func TestCoreRelayWithdrawSettlesEveryRevision(t *testing.T) {
	accepted := make(map[coreRelayCallRef]bool)
	retired := make(map[coreRelayCallRef]coreRelaySettlement)
	relay := newCoreRelayState("attachment-provider", func(outcome coreRelaySettlement) {
		_, alreadyRetired := retired[outcome.ref]
		if accepted[outcome.ref] || alreadyRetired {
			t.Fatalf("duplicate outcome for %+v", outcome.ref)
		}
		retired[outcome.ref] = outcome
	})
	accept := func(ref coreRelayCallRef) bool {
		if !relay.acceptResult(ref) {
			return false
		}
		_, alreadyRetired := retired[ref]
		if accepted[ref] || alreadyRetired {
			t.Fatalf("duplicate accepted outcome for %+v", ref)
		}
		accepted[ref] = true
		return true
	}

	p1 := publishTestCore(t, relay, "original-core", 0)
	queuedP1 := queueTestRelayCall(t, relay, p1, false)
	confirmedP1 := queueTestRelayCall(t, relay, p1, true)
	delayedP1 := queueTestRelayCall(t, relay, p1, true)
	p2 := publishTestCore(t, relay, "original-core", p1)
	if outcome, ok := retired[queuedP1.ref]; !ok || outcome.unknown || queuedP1.beginWrite() {
		t.Fatal("P2 did not retire an unsent P1 call")
	}
	if !accept(confirmedP1.ref) {
		t.Fatal("a writing P1 call could not settle its original result after P2")
	}
	writingP2 := queueTestRelayCall(t, relay, p2, true)
	queuedP2 := queueTestRelayCall(t, relay, p2, false)
	if _, result := relay.publish("replacement-core", p2); result != coreRelayWithdrawRequired {
		t.Fatal("replacement was not gated on withdrawal")
	}
	if relay.withdraw(relay.provider, p1) != coreRelayStale || len(relay.pending) != 3 {
		t.Fatal("stale P1 withdrawal affected live calls")
	}
	if relay.withdraw(relay.provider, p2) != coreRelayAccepted || len(relay.pending) != 0 {
		t.Fatal("P2 receipt preceded settlement of an old call")
	}
	for _, call := range []*coreRelayCall{delayedP1, writingP2} {
		if outcome, ok := retired[call.ref]; !ok || !outcome.unknown {
			t.Fatalf("writing call %+v did not settle unknown", call.ref)
		}
	}
	if outcome, ok := retired[queuedP2.ref]; !ok || outcome.unknown || queuedP2.beginWrite() {
		t.Fatal("withdrawal did not reject a provably unsent P2 call")
	}
	if relay.queue("conversation", p2) != nil {
		t.Fatal("withdrawn publication still admitted calls")
	}
	p3 := publishTestCore(t, relay, "replacement-core", p2)
	newCall := queueTestRelayCall(t, relay, p3, true)
	if accept(delayedP1.ref) || accept(confirmedP1.ref) || !accept(newCall.ref) || accept(newCall.ref) {
		t.Fatal("late or duplicate result influenced a settled or replacement call")
	}
	if len(accepted) != 2 || len(retired) != 4 || newCall.beginWrite() {
		t.Fatal("retirement or result processing replayed a call")
	}
}

func TestCoreRelayResultRequiresOriginalAttachmentAndCall(t *testing.T) {
	log := func(coreRelaySettlement) {}
	original := newCoreRelayState("original-provider", log)
	replacement := newCoreRelayState("new-provider", log)
	p1 := publishTestCore(t, original, "core", 0)
	p2 := publishTestCore(t, replacement, "core", 0)
	oldCall := queueTestRelayCall(t, original, p1, true)
	currentCall := queueTestRelayCall(t, replacement, p2, false)
	if oldCall.ref.call != currentCall.ref.call || p1 != p2 {
		t.Fatal("fixture requires coincident per-attachment references")
	}
	if replacement.acceptResult(currentCall.ref) || !currentCall.beginWrite() {
		t.Fatal("result was accepted before its write")
	}
	wrongConversation := currentCall.ref
	wrongConversation.conversation = "previous-conversation"
	wrongPublication := currentCall.ref
	wrongPublication.publication++
	if replacement.acceptResult(oldCall.ref) || replacement.acceptResult(wrongConversation) || replacement.acceptResult(wrongPublication) {
		t.Fatal("result escaped its provider, conversation or publication")
	}
	if replacement.withdraw(original.provider, p2) != coreRelayUnavailable || !replacement.acceptResult(currentCall.ref) {
		t.Fatal("an unrelated attachment retired the current call")
	}
}

func TestCoreRelayRecordsBeforeAllowingReplacement(t *testing.T) {
	var relay *coreRelayState
	var publication uint64
	var recorded int
	relay = newCoreRelayState("provider", func(outcome coreRelaySettlement) {
		recorded++
		if _, result := relay.publish("replacement", publication); result == coreRelayAccepted {
			t.Fatal("replacement was admitted before its settlement completed")
		}
	})
	publication = publishTestCore(t, relay, "original", 0)
	queueTestRelayCall(t, relay, publication, true)
	if relay.withdraw(relay.provider, publication) != coreRelayAccepted || recorded != 1 {
		t.Fatal("withdrawal acknowledged before recording the call outcome")
	}
	publishTestCore(t, relay, "replacement", publication)
}

func TestCoreRelayDetachDuringSettlementFencesReceipt(t *testing.T) {
	var relay *coreRelayState
	var recorded int
	relay = newCoreRelayState("provider", func(outcome coreRelaySettlement) {
		recorded++
		relay.close()
	})
	p1 := publishTestCore(t, relay, "original", 0)
	call := queueTestRelayCall(t, relay, p1, true)
	queueTestRelayCall(t, relay, p1, false)
	if relay.withdraw(relay.provider, p1) != coreRelayUnavailable || recorded != 2 {
		t.Fatal("detach allowed a receipt or lost an outstanding call")
	}
	if _, result := relay.publish("replacement", p1); result != coreRelayUnavailable || relay.acceptResult(call.ref) {
		t.Fatal("a detached attachment regained relay authority")
	}
}
