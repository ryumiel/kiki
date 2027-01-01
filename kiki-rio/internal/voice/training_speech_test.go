package voice

import (
	"context"
	"maps"
	"strings"
	"testing"
)

// Supply a final line on the same admission as a lesson turn.
func (f *lessonFixture) speakLine(line trainingLine) {
	f.nextToken++
	g := f.reserveGeneration(f.nextToken, f.current)
	l := f.lessonMaterials
	reply := &activityReply{ctx: l.ctx, guidance: &l.guidance, generation: g, request: f.activeRequest}
	f.activeRequest.activityReply = reply
	f.activeRequest.exercise = l
	f.speakTrainingLine(reply, line)
}

func TestTrainingLineDelivery(t *testing.T) {
	for _, tc := range []struct {
		role, text string
		instructor bool
	}{
		{"instructor", strings.Repeat("가", 1600), true},
		{"tower", "Fallon Ground, taxi via Alpha.", false},
		{"tower", "Departure, radar contact.", false},
	} {
		t.Run(tc.role, func(t *testing.T) {
			f := newLessonFixture(t)
			f.current.activityFeatures = []string{clientActivityModelAudioFeature}
			var transcripts []object
			f.current.send = func(m object) error {
				if event, ok := m["event"].(object); ok && event["type"] == "transcript" {
					transcripts = append(transcripts, event)
				}
				return nil
			}
			speak := f.config.activitySpeech
			f.config.activitySpeech = func(ctx context.Context, text string, slow bool) ([]byte, error) {
				if instructorVoice(ctx) != tc.instructor || text != tc.text || slow {
					t.Errorf("unexpected synthesis: instructor=%v text=%q slow=%v", instructorVoice(ctx), text, slow)
				}
				return speak(ctx, text, slow)
			}
			f.speakLine(trainingLine{SpeakerRole: tc.role, Line: tc.text})
			f.audio()
			f.heard()
			want := object{"type": "transcript", "operation_id": f.current.id(), "speaker": "rio",
				"speaker_role": tc.role, "text": tc.text, "final": true}
			if len(f.spoken) != 1 || len(transcripts) != 1 || !maps.Equal(transcripts[0], want) {
				t.Fatalf("speech calls=%d transcripts=%v", len(f.spoken), transcripts)
			}
		})
	}
}

func TestConfiguredSpeechAndTranscript(t *testing.T) {
	mapped := conversationOutput{map[string]string{"coach": "instructor", "dispatch": "tower"}, "dispatch"}
	for _, tc := range []struct {
		role       string
		output     conversationOutput
		instructor bool
	}{
		{"", conversationOutput{}, false},
		{"coach", mapped, true},
		{"dispatch", mapped, false},
	} {
		t.Run("role="+tc.role, func(t *testing.T) {
			f := newLessonFixture(t)
			f.lessonMaterials.output = tc.output
			f.current.activityFeatures = []string{clientActivityModelAudioFeature}
			var transcript object
			f.current.send = func(m object) error {
				if e, ok := m["event"].(object); ok && e["type"] == "transcript" {
					transcript = e
				}
				return nil
			}
			speak := f.config.activitySpeech
			f.config.activitySpeech = func(ctx context.Context, text string, slow bool) ([]byte, error) {
				if instructorVoice(ctx) != tc.instructor {
					t.Error("role did not select the configured voice")
				}
				return speak(ctx, text, slow)
			}
			result := object{"line": "Check filter."}
			if tc.role != "" {
				result["speaker_role"] = tc.role
			}
			f.turn("Amber?", result)
			f.audio()
			f.heard()
			role, present := transcript["speaker_role"]
			if len(f.spoken) != 1 || f.spoken[0] != "Check filter." || transcript["text"] != f.spoken[0] ||
				present != (tc.role != "") || present && role != tc.role {
				t.Fatal("public line or role changed", transcript)
			}
		})
	}
}

func TestConfiguredVoiceUnavailable(t *testing.T) {
	f := newLessonFixture(t)
	f.lessonMaterials.output.Voices["instructor"] = ""
	f.speakLine(trainingLine{"instructor", "No fallback."})
	f.workers.Wait()
	if len(f.spoken) != 0 || f.generation != nil || f.current.output != 0 {
		t.Fatal("missing configured voice fell back to default")
	}
}

func TestTrainingLineRejectedBeforeSynthesis(t *testing.T) {
	for name, line := range map[string]trainingLine{
		"unknown": {"ground", "Taxi."},
		"missing": {"", "Taxi."},
		"empty":   {"tower", ""},
		"blank":   {"instructor", "\t\u2003"},
		"utf8":    {"tower", "Taxi.\xff"},
		"long":    {"instructor", strings.Repeat("가", 1601)},
	} {
		t.Run(name, func(t *testing.T) {
			f := newLessonFixture(t)
			f.speakLine(line)
			f.workers.Wait()
			if len(f.spoken) != 0 || f.generation != nil || f.current.output != 0 || len(f.shared.Snapshot()) != 0 {
				t.Fatal("invalid line reached synthesis or delivery")
			}
		})
	}
}

func TestTrainingLineVoiceFailure(t *testing.T) {
	for _, role := range []string{"instructor", "tower"} {
		t.Run(role, func(t *testing.T) {
			f := newLessonFixture(t)
			calls := 0
			f.config.activitySpeech = func(ctx context.Context, text string, slow bool) ([]byte, error) {
				calls++
				if instructorVoice(ctx) != (role == "instructor") {
					t.Error("substituted voice")
				}
				return nil, errTrainingVoice
			}
			var failed bool
			f.current.send = func(m object) error {
				if m["type"] == "status" && m["reason"] == "activity_playback_unavailable" {
					failed = true
				}
				return nil
			}
			f.speakLine(trainingLine{SpeakerRole: role, Line: "Say again."})
			f.event()
			f.workers.Wait()
			if !failed || calls != 1 || f.generation != nil || f.current.output != 0 || len(f.shared.Snapshot()) != 0 {
				t.Fatalf("failed=%v calls=%d output=%d", failed, calls, f.current.output)
			}
		})
	}
}
