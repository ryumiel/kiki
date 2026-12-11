package voice

import (
	"context"
	"net"
	"testing"
	"time"
)

type fixtureActivityAudio struct {
	dispatch chan string
	terminal chan struct{}
	edit     chan int
	editAck  chan struct{}
}

func (s *fixtureActivityAudio) generate(ctx context.Context, stop <-chan struct{}, _, input string, emit func(providerFact) bool) (providerFact, error) {
	part := assistantPart{item: "provider-item"}
	s.dispatch <- input
	emit(providerFact{kind: factCreated, response: "provider-response"})
	emit(providerFact{kind: factPCM, response: "provider-response", part: part, pcm: testPCM(48, 5)})
	select {
	case <-stop:
		return providerFact{kind: factTerminal, response: "provider-response", part: part, cancelled: true}, nil
	case <-ctx.Done():
		return providerFact{}, ctx.Err()
	case <-s.terminal:
	}
	emit(providerFact{kind: factPartDone, response: "provider-response", part: part})
	return providerFact{kind: factTerminal, response: "provider-response", part: part, text: "Generated garden radio coaching"}, nil
}

func (s *fixtureActivityAudio) settle(ctx context.Context, _ providerFact, samples int) error {
	s.edit <- samples
	select {
	case <-s.editAck:
		return nil
	case <-ctx.Done():
		return ctx.Err()
	}
}

func (*fixtureActivityAudio) close() {}

func TestActivityModelAudioWireFencesHistoryAndCreditsExactPlayback(t *testing.T) {
	backend := &fixtureActivityAudio{
		dispatch: make(chan string, 4), terminal: make(chan struct{}, 1),
		edit: make(chan int, 4), editAck: make(chan struct{}, 1),
	}
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(cfg *serviceConfig) {
		owner := activityOwnerFixtureConfig()
		cfg.activityModel, cfg.activitySpeech = owner.activityModel, owner.activitySpeech
		cfg.activityAudio = func(context.Context) (activityAudioSession, error) { return backend, nil }
	})
	p := attachActivityFixture(t, f.ln, false, true, clientActivityModelAudioFeature)
	reg := p.answer(p.request("register", object{"publication_id": p.publication, "driven": true,
		"instructions": "Fictional radio lesson", "capability_ids": []string{}, "output_profiles": []object{
			{"id": "coach", "kind": "model_audio", "role": "garden_coach"},
			{"id": "desk", "kind": "role_voice", "role": "garden_desk"},
		}}), "ok")
	selected := p.answer(p.request("select", object{"activity_revision": reg["activity_revision"]}), "ok")
	p.answer(p.request("start", object{"activity_revision": selected["activity_revision"]}), "ok")
	p.startVoice()
	f.watch(f.peers)
	media := p.until("client_activity_fact", object{"event": "media"})
	op := media["operation_id"]
	request := func(turn any, input string) int {
		return p.request("model_audio", object{
			"incarnation": media["incarnation"], "operation_id": op, "media_epoch": media["media_epoch"], "turn": turn,
			"output_profile_id": "coach", "instructions": "Coach the fictional radio lesson", "input": input,
		})
	}
	request("0", "first fictional briefing")
	audio := p.until("output_audio", nil)
	if got := <-backend.dispatch; got != "first fictional briefing" {
		t.Fatal("first request was routed to the wrong executor")
	}
	p.send(object{"type": "heartbeat"})
	p.untilWithout("heartbeat", nil, "output_done", "client_activity_fact", "client_activity_reply")

	stopAndStart(p.peer, op, 104, 1, estimatedStop(audio["output_id"], 1))
	p.until("reply", object{"request_id": float64(104), "result": "ok"})
	select {
	case position := <-backend.edit:
		if position != 1 {
			t.Fatalf("unexpected interruption position: %d", position)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("model history was not settled")
	}

	pcm := testPCM(2400, 9)
	for start := 0; start < len(pcm); start += maxFrame * 2 {
		sendInputFrame(p.peer, op, 1, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
	}
	endInput(p.peer, op, 105, 1, len(pcm)/2)
	f.commit(pcm)
	f.provider(f.committed("garden-pilot"))
	f.provider(pilotFinal("garden-pilot", "Help with the fictional lesson"))
	media = p.until("client_activity_fact", object{"event": "turn"})
	second := request(media["turn"], "current fictional help")
	p.until("client_activity_fact", object{"event": "speech_admitted", "request_id": float64(second)})
	select {
	case <-backend.dispatch:
		t.Fatal("successor dispatched before the previous provider settled history")
	default:
	}
	p.send(object{"type": "heartbeat"})
	p.untilWithout("heartbeat", nil, "output_audio", "output_done")
	backend.editAck <- struct{}{}
	backend.terminal <- struct{}{}
	done := p.until("output_done", nil)
	reply := p.answer(second, "executed")["output"].(object)
	if reply["transcript"] != "Generated garden radio coaching" || reply["output_id"] != done["output_id"] {
		t.Fatal("terminal did not bind generated transcript to delivery")
	}
	p.send(object{"type": "playback", "operation_id": op, "output_id": done["output_id"], "state": "complete", "played_samples": done["final_samples"]})
	p.until("client_activity_fact", object{"event": "played", "request_id": float64(second)})
	if m := p.until("conversation_event", nil)["event"].(object); m["speaker"] != "rio" || m["speaker_role"] != "garden_coach" {
		t.Fatalf("invalid actor/display-role association: %v", m)
	}
}
