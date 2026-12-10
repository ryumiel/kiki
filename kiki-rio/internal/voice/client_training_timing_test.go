package voice

import (
	"context"
	"encoding/json"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
)

// The hosted and staged paths use the same accepted initial-call fixture.
// Channel gates measure causal order without treating scheduler time as
// provider latency or making a physical playback claim.
func TestTrainingOwnerTimingComparison(t *testing.T) {
	t.Run("hosted/onset", func(t *testing.T) {
		testTrainingStreamPreview(t, true, false, false, false, false, false)
		t.Log("hosted: prefix PCM reached the media peer while Director completion was held")
	})
	t.Run("hosted/interruption", func(t *testing.T) {
		testTrainingStreamPreview(t, true, false, false, true, false, false)
		t.Log("hosted: interruption admitted the next input while Director completion was held; releasing the old terminal yielded no further synthesis, PCM, completion or playback credit")
	})
	t.Run("native/onset", func(t *testing.T) { testStagedTrainingTiming(t, false) })
	t.Run("native/interruption", func(t *testing.T) { testStagedTrainingTiming(t, true) })
}

func testStagedTrainingTiming(t *testing.T, interrupt bool) {
	t.Helper()
	const briefing = "Synthetic training briefing"
	partial := make(chan struct{})
	primaryCanceled := make(chan struct{})
	directorDone := make(chan struct{})
	synthesis := make(chan struct{})
	synthesisDone := make(chan struct{})
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		conn, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer conn.CloseNow()
		ctx, cancel := context.WithTimeout(t.Context(), 4*time.Second)
		defer cancel()
		if _, _, err := conn.Read(ctx); err != nil {
			return
		}
		const request, response, item, tool = "fixture-request", "fixture-response", "fixture-item", "activity_result"
		write := func(m object) bool {
			frame, err := json.Marshal(m)
			return err == nil && conn.Write(ctx, websocket.MessageText, frame) == nil
		}
		if !write(object{"type": "response.created", "response": object{"id": response, "metadata": object{"request": request}}}) ||
			!write(object{"type": "response.function_call_arguments.delta", "response_id": response, "item_id": item,
				"delta": "{\"action\":\"clearance\",\"text\":\"Gunfighter One One,"}) {
			return
		}
		close(partial)
		select {
		case <-directorDone:
		case <-ctx.Done():
			return
		}
		args, _ := json.Marshal(object{"action": "clearance", "text": trainingLessonClearance, "slow": false})
		write(object{"type": "response.done", "response": object{"id": response, "status": "completed",
			"metadata": object{"request": request}, "output": []object{
				{"type": "function_call", "id": item, "name": tool, "arguments": string(args)},
			}}})
	}))
	defer server.Close()
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(cfg *serviceConfig) {
		cfg.activityModel = func(ctx context.Context, _ int, _, input string, _ object) (object, error) {
			if input != trainingLessonInitial {
				return nil, errPrivateTextTask
			}
			conn, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http"), nil)
			if err != nil {
				return nil, err
			}
			defer conn.CloseNow()
			raw, err := privateTextTaskRequest("fixture-request", "activity_result", input)
			if err != nil {
				return nil, err
			}
			// Keep the fixture transport alive after lease cancellation to deliver
			// a terminal result that crossed cancellation at the provider.
			stopNotice := context.AfterFunc(ctx, func() { close(primaryCanceled) })
			defer stopNotice()
			fixtureCtx, cancel := context.WithTimeout(context.WithoutCancel(ctx), 4*time.Second)
			defer cancel()
			args, err := exchangePrivateTextTask(fixtureCtx, conn, raw, "fixture-request", "activity_result")
			if err != nil {
				return nil, err
			}
			var output object
			err = json.Unmarshal([]byte(args), &output)
			return output, err
		}
		cfg.activitySpeech = func(ctx context.Context, words string, _ bool) ([]byte, error) {
			if words == briefing {
				return testPCM(48, 7), nil
			}
			if words != trainingLessonClearance {
				return nil, errTrainingVoice
			}
			close(synthesis)
			select {
			case <-synthesisDone:
				return testPCM(48, 13), nil
			case <-ctx.Done():
				return nil, ctx.Err()
			}
		}
	})
	p := attachOwnerFixture(t, f.ln, false)
	p.admission()
	p.startVoice()
	f.watch(f.peers)
	media := p.until("client_activity_fact", object{"event": "media"})
	op := media["operation_id"]
	brief := p.request("speak", ownerMediaTask(media, "0", briefing))
	p.until("client_activity_fact", object{"event": "speech_admitted", "request_id": float64(brief)})
	briefDone := p.until("output_done", nil)
	p.answer(brief, "executed")
	p.send(object{"type": "playback", "operation_id": op, "output_id": briefDone["output_id"],
		"state": "complete", "played_samples": briefDone["final_samples"]})
	p.until("client_activity_fact", object{"event": "played", "request_id": float64(brief)})
	p.send(object{"type": "utterance_start", "request_id": 102, "operation_id": op, "utterance_id": 1,
		"interruption": object{"kind": "none"}})
	p.until("reply", object{"request_id": float64(102), "result": "ok"})
	pcm := testPCM(2400, 13)
	for start := 0; start < len(pcm); start += maxFrame * 2 {
		sendInputFrame(p.peer, op, 1, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
	}
	endInput(p.peer, op, 103, 1, len(pcm)/2)
	f.commit(pcm)
	f.provider(f.committed("pilot-1"))
	f.provider(pilotFinal("pilot-1", trainingLessonInitial))
	turn := p.until("client_activity_fact", object{"event": "turn", "text": trainingLessonInitial})
	model := p.request("model", object{"incarnation": media["incarnation"], "operation_id": op,
		"media_epoch": media["media_epoch"], "turn": turn["turn"], "lane": "primary",
		"instructions": "Fixture director", "input": turn["text"], "schema": object{"type": "object", "properties": object{}}})
	select {
	case <-partial:
	case <-f.ctx.Done():
		t.Fatal("Director did not publish the partial result")
	}
	p.send(object{"type": "heartbeat"})
	p.untilWithout("heartbeat", nil, "client_activity_reply", "output_audio", "output_done")
	if interrupt {
		// Staged output has no audible prefix to stop. Starting the next
		// capture at the same gate must admit the learner and block old speech.
		p.send(object{"type": "utterance_start", "request_id": 104, "operation_id": op,
			"utterance_id": 2, "interruption": object{"kind": "none"}})
		p.until("reply", object{"request_id": float64(104), "result": "ok"})
		p.send(object{"type": "input_abort", "request_id": 105, "operation_id": op, "utterance_id": 2})
		p.until("reply", object{"request_id": float64(105), "result": "ok"})
		select {
		case <-primaryCanceled:
		case <-f.ctx.Done():
			t.Fatal("next capture did not cancel the old primary lease")
		}
		close(directorDone)
		p.answer(model, "stale")
		old := p.request("speak", ownerMediaTask(media, turn["turn"].(string), trainingLessonClearance))
		p.answer(old, "stale")
		p.send(object{"type": "heartbeat"})
		p.untilWithout("heartbeat", nil, "output_audio", "output_done")
		select {
		case <-synthesis:
			t.Fatal("late speech entered synthesis after interruption")
		default:
		}
		t.Log("native: capture canceled the old primary lease while Director completion was held; aborting capture still left late terminal and Speak stale")
		return
	}
	close(directorDone)
	result := p.answer(model, "executed")
	words := result["output"].(object)["text"].(string)
	speech := p.request("speak", ownerMediaTask(media, turn["turn"].(string), words))
	select {
	case <-synthesis:
	case <-f.ctx.Done():
		t.Fatal("speech did not begin")
	}
	p.send(object{"type": "heartbeat"})
	p.untilWithout("heartbeat", nil, "client_activity_reply", "output_audio", "output_done")
	close(synthesisDone)
	p.until("output_audio", nil)
	p.until("output_done", nil)
	p.answer(speech, "executed")
	t.Log("native: no playable output before Director completion or while synthesis was held; first PCM followed both releases")
}
