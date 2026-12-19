package voice

import (
	"context"
	"encoding/json"
	"net"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync/atomic"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
)

func fallonSource(t *testing.T) (*memory.Source, string) {
	t.Helper()
	src := stationFiles(t, "fallon", "ordinary")
	var card string
	for _, path := range []string{"common.md", "instructor.md", "lessons/intro/guidance.md", "assessment/rubric.md", "curriculum.md", "lessons/intro/material.md"} {
		from := filepath.Join("../../training/fallon", path)
		if path == "lessons/intro/material.md" {
			from = "../../../docs/specs/radio-training-fallon-departure.md"
		}
		data, err := os.ReadFile(from)
		if err != nil {
			t.Fatal(err)
		}
		if path == "lessons/intro/material.md" {
			card = string(data)
		}
		dest := filepath.Join(src.Root, path)
		if err := os.MkdirAll(filepath.Dir(dest), 0700); err != nil {
			t.Fatal(err)
		}
		memoryWrite(t, dest, string(data))
	}
	memoryGit(t, src.Root, "init", "-q", "-b", "main")
	memoryGit(t, src.Root, "add", ".")
	memoryGit(t, src.Root, "commit", "-qm", "lesson")
	grantInstructions(t, src, "training", fallonInstructions()...)
	return src, card
}

type lessonFrontendListener struct {
	net.Listener
	ctx context.Context
}

func (l lessonFrontendListener) Accept() (net.Conn, error) {
	c, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	return newSupervisedFrontendConn(l.ctx, c), nil
}

func TestTrainingProduct(t *testing.T) {
	t.Run("paired", func(t *testing.T) { exerciseTrainingProduct(t, false) })
	t.Run("standalone", func(t *testing.T) { exerciseTrainingProduct(t, true) })
}
func exerciseTrainingProduct(t *testing.T, standalone bool) {
	src, card := fallonSource(t)
	snap := fallonSnapshot("a", card)
	primary, _ := changeRepositories(t)
	r := memoryFixture(t, src, primary)
	var assessments, saves atomic.Int32
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		if standalone {
			return lessonFrontendListener{ln, t.Context()}
		}
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(cfg *serviceConfig) {
		cfg.fixtureMemory = r
		cfg.clientPolicy = true
		if standalone {
			cfg.requiredActivity = LegacyTrainingActivity
		}
		cfg.activitySpeech = activityOwnerFixtureConfig().activitySpeech
		cfg.memoryRequest = func(_ *memory.Job, _ context.Context, name, raw string) object {
			if name != "memory_change" || raw != recordFeedback {
				t.Error("unexpected record", name, raw)
			}
			saves.Add(1)
			return object{"status": "checkout_blocked"}
		}
		cfg.activityModel = func(_ context.Context, lane int, instructions, input string, _ object, _ func(string) bool) (object, error) {
			var data object
			if err := json.Unmarshal([]byte(input), &data); err != nil {
				t.Error(err)
			}
			if strings.Contains(instructions, separateTraining) {
				answer, request, _ := strings.Cut(data["utterance"].(string), " / ")
				res := object{"answer": answer, "request": request, "clarify": false, "coaching": answer == "review", "tool": "", "arguments": ""}
				if request != "" {
					res["tool"] = "memory_change"
					res["arguments"] = recordFeedback
				}
				return res, nil
			}
			if lane == 1 {
				assessments.Add(1)
				return object{"status": "correct", "item": "none"}, nil
			}
			switch data["stage"] {
			case "briefing":
				return object{"action": "brief", "line": "Call the tower."}, nil
			case "initial_call":
				if data["input"] != "call" {
					t.Error("mixed input", input)
				}
				return object{"action": "clear", "line": snap.Clearance}, nil
			case "readback":
				return object{"action": "finish", "line": snap.Completion}, nil
			case "complete":
				if data["answer"] != "readback" {
					t.Error("review", input)
				}
				return object{"line": "Reviewed."}, nil
			}
			t.Error("unknown role", input)
			return nil, nil
		}
	})
	p := attachOwnerFixture(t, f.ln, false)
	a := p
	if !standalone {
		a = attachOwnerFixture(t, f.ln, false)
	}
	a.answer(a.request("register", object{"activity_id": LegacyTrainingActivity, "driven": true, "instructions": "invalid owner", "capability_ids": []string{}, "publication_id": a.publication}), "unavailable")
	a.send(object{"type": activityRequest, "request_id": 20, "op": "start", "activity": LegacyTrainingActivity, "conversation_id": a.conversation, "activity_revision": "0"})
	if reply := a.until("activity_reply", nil); reply["result"] != "ok" {
		t.Fatal(reply)
	}
	if !standalone {
		p.until("activity_state", object{"activity_revision": "1"})
	}
	p.send(object{"type": "media_ready", "request_id": 100, "ready": true})
	p.until("reply", object{"request_id": float64(100), "result": "ok"})
	p.send(object{"type": "start", "request_id": 101})
	op := p.until("reply", object{"request_id": float64(101), "result": "ok"})["operation_id"]
	f.watch(f.peers)
	if !standalone {
		a.c.Close()
	}
	play := func() {
		p.untilWithout("output_audio", nil, "client_activity_fact")
		done := p.until("output_done", nil)
		p.send(object{"type": "playback", "operation_id": op, "output_id": done["output_id"], "state": "complete", "played_samples": done["final_samples"]})
	}
	for i, text := range []string{"brief", "call / save feedback", "readback", "review"} {
		id := i + 1
		p.send(object{"type": "utterance_start", "request_id": 102 + i*2, "operation_id": op, "utterance_id": id, "interruption": object{"kind": "none"}})
		p.until("reply", object{"request_id": float64(102 + i*2), "result": "ok"})
		pcm := testPCM(2400, 2)
		for start := 0; start < len(pcm); start += maxFrame * 2 {
			sendInputFrame(p.peer, op, id, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
			f.wsCommand("input_audio_buffer.append")
		}
		endInput(p.peer, op, 103+i*2, id, len(pcm)/2)
		f.wsCommand("input_audio_buffer.commit")
		item := "utterance" + strconv.Itoa(id)
		f.provider(f.committed(item))
		f.provider(pilotFinal(item, text))
		f.provider(pilotFinal(item, text))
		play()
		if i == 1 {
			play()
			if !standalone {
				if err := p.c.Close(); err != nil {
					t.Fatal(err)
				}
				p = attachOwnerFixture(t, f.ln, false)
				p.send(selectVoiceRequest(p.voiceState, 80))
				p.until(voiceSelectReply, object{"result": "ok"})
				p.send(object{"type": "media_ready", "request_id": 81, "ready": true})
				p.until("reply", object{"request_id": float64(81), "result": "ok"})
			}
		}
	}
	if assessments.Load() != 2 || saves.Load() != 1 {
		t.Fatal(assessments.Load(), saves.Load())
	}
	p.send(object{"type": activityRequest, "request_id": 120, "op": "end", "activity": LegacyTrainingActivity, "conversation_id": p.conversation, "activity_revision": "1"})
	if reply := p.until("activity_reply", nil); reply["result"] != "ok" {
		t.Fatal(reply)
	}
}
