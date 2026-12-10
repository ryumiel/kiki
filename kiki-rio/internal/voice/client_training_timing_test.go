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
	for _, mode := range []string{"onset", "complete-prefix", "partial", "synthesis", "failed-terminal", "failed-synthesis"} {
		t.Run("native/"+mode, func(t *testing.T) { testIncrementalTrainingTiming(t, mode) })
	}
}

func testIncrementalTrainingTiming(t *testing.T, mode string) {
	t.Helper()
	const briefing = "Synthetic training briefing"
	const prefix = "Gunfighter One One,"
	const argumentsPrefix = "{\"action\":\"clearance\",\"slow\":false,\"text\":\"" + prefix
	partial := make(chan struct{})
	primaryCanceled := make(chan struct{})
	directorDone := make(chan struct{})
	synthesis := make(chan struct{})
	synthesisDone := make(chan struct{})
	synthesisCanceled := make(chan struct{})
	synthesisSettled := make(chan struct{})
	advisoryStarted := make(chan struct{})
	advisoryDone := make(chan struct{})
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
			!write(object{"type": "response.output_item.added", "response_id": response,
				"item": object{"id": item, "type": "function_call", "name": tool}}) ||
			!write(object{"type": "response.function_call_arguments.delta", "response_id": response, "item_id": item,
				"delta": argumentsPrefix}) {
			return
		}
		close(partial)
		select {
		case <-directorDone:
		case <-ctx.Done():
			return
		}
		action := "clearance"
		if mode == "failed-terminal" {
			action = "clarify"
		}
		words := trainingLessonClearance
		if mode == "complete-prefix" {
			words = prefix
		}
		args, _ := json.Marshal(object{"action": action, "text": words, "slow": false})
		write(object{"type": "response.done", "response": object{"id": response, "status": "completed",
			"metadata": object{"request": request}, "output": []object{
				{"type": "function_call", "id": item, "name": tool, "arguments": string(args)},
			}}})
	}))
	defer server.Close()
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(cfg *serviceConfig) {
		cfg.activityModel = func(ctx context.Context, lane int, _, input string, _ object, emit func(string) bool) (object, error) {
			if lane == 1 {
				if emit != nil {
					return nil, errPrivateTextTask
				}
				close(advisoryStarted)
				select {
				case <-advisoryDone:
					return object{"advisory": "synthetic private result"}, nil
				case <-ctx.Done():
					return nil, ctx.Err()
				}
			}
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
			args, err := exchangeTextTask(fixtureCtx, conn, raw, "fixture-request", "activity_result", emit)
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
			if words == strings.TrimSpace(strings.TrimPrefix(trainingLessonClearance, prefix)) {
				return testPCM(48, 19), nil
			}
			if words != prefix {
				return nil, errTrainingVoice
			}
			defer close(synthesisSettled)
			close(synthesis)
			select {
			case <-synthesisDone:
				if mode == "failed-synthesis" {
					return nil, errTrainingVoice
				}
				return testPCM(48, 13), nil
			case <-ctx.Done():
				close(synthesisCanceled)
				// Model the platform synthesis completing after cancellation.
				select {
				case <-synthesisDone:
					return testPCM(48, 13), nil
				case <-time.After(4 * time.Second):
					return nil, ctx.Err()
				}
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
	task := object{"incarnation": media["incarnation"], "operation_id": op,
		"media_epoch": media["media_epoch"], "turn": turn["turn"], "lane": "advisory",
		"instructions": "Fixture advisory", "input": turn["text"], "schema": object{"type": "object", "properties": object{}}}
	advisory := p.request("model", task)
	awaitActivityTiming(t, f.ctx, advisoryStarted, "advisory dispatch")
	task["lane"], task["instructions"], task["public_output"] = "primary", "Fixture director", true
	model := p.request("model", task)
	awaitActivityTiming(t, f.ctx, partial, "Director partial")
	delta := p.untilWithout("client_activity_fact", object{"event": "model_delta", "request_id": float64(model)}, "output_audio", "output_done")
	if delta["delta"] != argumentsPrefix {
		t.Fatal(delta)
	}
	speechTask := ownerMediaTask(media, turn["turn"].(string), prefix)
	speechTask["model_request_id"] = model
	if mode == "failed-terminal" {
		close(directorDone)
		p.answer(model, "unavailable")
		p.answer(p.request("preview", speechTask), "stale")
		p.send(object{"type": "heartbeat"})
		p.untilWithout("heartbeat", nil, "output_audio", "output_done")
		select {
		case <-synthesis:
			t.Fatal("a preview entered synthesis after a contradictory terminal")
		default:
		}
		return
	}
	preview := p.request("preview", speechTask)
	p.answer(preview, "ok")
	awaitActivityTiming(t, f.ctx, synthesis, "synthesis dispatch")
	if mode == "failed-synthesis" {
		close(directorDone)
		result := p.answer(model, "executed")
		final := ownerMediaTask(media, turn["turn"].(string), result["output"].(object)["text"].(string))
		delete(final, "slow")
		final["preview_request_id"] = preview
		finalID := p.request("finalize", final)
		wait := p.request("preview", speechTask)
		p.answer(wait, "unavailable")
		close(synthesisDone)
		p.answer(finalID, "unavailable")
		p.untilWithout("activity_state", object{"unavailable_client_activity": "flight_training"}, "output_audio", "output_done")
		p.admission()
		return
	}
	var first object
	if mode != "synthesis" {
		close(synthesisDone)
		p.until("client_activity_fact", object{"event": "speech_admitted", "request_id": float64(preview)})
		first = p.untilWithout("output_audio", nil, "output_done")
		if first["start_sample"] != float64(0) {
			t.Fatal(first)
		}
		t.Log("first PCM reached the media peer while both Director completion and the private advisory were held")
	}
	if mode == "partial" || mode == "synthesis" {
		if first == nil {
			p.send(object{"type": "utterance_start", "request_id": 104, "operation_id": op,
				"utterance_id": 2, "interruption": object{"kind": "none"}})
		} else {
			stopAndStart(p.peer, op, 104, 2, estimatedStop(first["output_id"], 1))
			p.until("client_activity_fact", object{"event": "interrupted", "request_id": float64(preview), "samples": float64(1)})
		}
		p.untilWithout("reply", object{"request_id": float64(104), "result": "ok"}, "output_audio", "output_done")
		awaitActivityTiming(t, f.ctx, primaryCanceled, "cancellation of the Director lease")
		if mode == "synthesis" {
			awaitActivityTiming(t, f.ctx, synthesisCanceled, "cancellation of the synthesis lease")
			close(synthesisDone)
		}
		awaitActivityTiming(t, f.ctx, synthesisSettled, "settlement of retired synthesis")
		close(directorDone)
		p.answer(model, "stale")
		p.send(object{"type": "input_abort", "request_id": 105, "operation_id": op, "utterance_id": 2})
		p.untilWithout("reply", object{"request_id": float64(105), "result": "ok"}, "output_audio", "output_done")
		final := ownerMediaTask(media, turn["turn"].(string), trainingLessonClearance)
		delete(final, "slow")
		final["preview_request_id"] = preview
		p.answer(p.request("finalize", final), "stale")
		if first != nil {
			p.send(object{"type": "playback", "operation_id": op, "output_id": first["output_id"],
				"state": "complete", "played_samples": 48})
		}
		p.send(object{"type": "heartbeat"})
		p.untilWithout("heartbeat", nil, "output_audio", "output_done", "client_activity_fact")
		t.Logf("interruption at %s admitted the next capture and rejected late PCM, completion and playback credit", mode)
		return
	}
	close(directorDone)
	result := p.answer(model, "executed")
	words := result["output"].(object)["text"].(string)
	final := ownerMediaTask(media, turn["turn"].(string), words)
	delete(final, "slow")
	final["preview_request_id"] = preview
	complete := p.request("finalize", final)
	samples := float64(48)
	if mode != "complete-prefix" {
		tail := p.until("output_audio", nil)
		if tail["start_sample"] != samples {
			t.Fatal(tail)
		}
		samples *= 2
	}
	done := p.untilWithout("output_done", nil, "output_audio")
	output := p.answer(complete, "executed")["output"].(object)
	if done["final_samples"] != samples ||
		first["output_id"] != done["output_id"] || output["output_id"] != done["output_id"] {
		t.Fatal(first, done, output)
	}
	p.send(object{"type": "playback", "operation_id": op, "output_id": done["output_id"],
		"state": "complete", "played_samples": done["final_samples"]})
	p.until("client_activity_fact", object{"event": "played", "request_id": float64(preview)})
	close(advisoryDone)
	p.answer(advisory, "executed")
}

func awaitActivityTiming(t *testing.T, ctx context.Context, ready <-chan struct{}, event string) {
	t.Helper()
	select {
	case <-ready:
	case <-ctx.Done():
		t.Fatalf("timed out waiting for %s", event)
	}
}
