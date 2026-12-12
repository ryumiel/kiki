package voice

import "testing"

func TestResponseCompletionAndPlaybackDrain(t *testing.T) {
	part := assistantPart{item: "reply"}
	for _, terminalFirst := range []bool{true, false} {
		var progress responseProgress
		delivery := &deliveryState{sent: 48, activityOutput: &clientActivityOutput{}}
		if !progress.acceptPCM(part) {
			t.Fatal("first audio rejected")
		}
		if terminalFirst {
			progress.finish(part, "answer")
		} else {
			progress.finishPart(part)
		}
		if progress.takeCompletion() {
			t.Fatal("completion before both events")
		}
		if terminalFirst {
			progress.finishPart(part)
		} else {
			progress.finish(part, "answer")
		}
		if !progress.takeCompletion() || progress.takeCompletion() || progress.acceptPCM(part) {
			t.Fatal("response did not complete exactly once")
		}
		if !delivery.validDrain(48) || !delivery.deferDrain() || delivery.validDrain(49) {
			t.Fatal("early drain lost its writer fence or sample bound")
		}
		delivery.complete.Store(true)
		if delivery.deferDrain() || !delivery.validFinal(48) || delivery.validFinal(49) {
			t.Fatal("writer completion did not settle the matching drain")
		}
	}
}

func TestRecoveredStopUsesConfirmedSamplesOnce(t *testing.T) {
	epoch := &deliveryEpoch{}
	part := assistantPart{item: "spoken"}
	d := &deliveryState{part: part, sent: 48, inFlightEnd: 96}
	report := stopReport{samples: 72}
	if _, _, ok := d.interruptAt(epoch, 24, stopReport{samples: 100}); ok || epoch.revoked.Load() {
		t.Fatal("invalid stop revoked playback")
	}
	if published, pending, ok := d.interruptAt(epoch, 24, report); !published || !pending || !ok || !epoch.revoked.Load() {
		t.Fatal("accepted stop did not fence the in-flight frame")
	}
	r := dcsOutputRetirement{delivery: d, recoverAudio: true, history: &dcsOutputHistory{part: part, items: []string{part.item}},
		correction: &outputCorrection{delivery: d, report: report}}
	if stop, ok := r.takeRecoveredStop(); !ok || stop.samples != 48 {
		t.Fatalf("recovered stop %+v, ok %v", stop, ok)
	}
	if _, ok := r.takeRecoveredStop(); ok {
		t.Fatal("duplicate recovered stop")
	}
}

func TestDrainedReadEvidenceCannotWithdrawNextResponse(t *testing.T) {
	relay := &attachedCoreRelay{}
	peer := &voiceAttachment{attachment: &attachment{}, epoch: &deliveryEpoch{}}
	peer.delivery = &deliveryState{mediaEpoch: peer.epoch, coreRelaySpeech: coreRelayReadSpeech{relay: relay}, relayProofs: &relayProofNode{}}
	service := &voiceService{current: peer, operation: &voiceOperation{}, generation: &generation{origin: peer, epoch: peer.epoch},
		config: serviceConfig{afterDCSRetirement: func() { t.Fatal("drained read withdrew the next response") }}}
	service.retireInvalidCoreRelayReadSpeech(relay)
}
