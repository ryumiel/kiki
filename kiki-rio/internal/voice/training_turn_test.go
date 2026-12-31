package voice

import (
	"context"
	"encoding/json"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

// Unit and Memory tests control the decision separately from provider framing.
// TestTrainingProduct exercises the real Training socket.
type fixtureSession struct{ model clientActivityModel }

func (f fixtureSession) decide(ctx context.Context, in trainingInput, d interaction.Definition, text string) (*primaryDecision, error) {
	input, _ := json.Marshal(object{"utterance": text, "tools": d.Tools})
	r, err := f.model(ctx, 0, d.Instructions+in.instructions+in.curriculum+in.material, string(input), nil, nil)
	reply, _ := ctx.Value(activitySourceKey{}).(*activityReply)
	return &primaryDecision{result: r, reply: reply}, err
}

func (fixtureSession) published(*primaryDecision, *generation, string) bool { return true }

// Model a Primary decision made with the previous public announcement
// in context, while keeping the Memory continuation itself isolated.
type historyFixtureSession struct {
	fixtureSession
	primary trainingPrimary
}

func (f *historyFixtureSession) published(_ *primaryDecision, g *generation, _ string) bool {
	f.primary.retainSources(g.memoryContext)
	return true
}

func (f *historyFixtureSession) decide(ctx context.Context, in trainingInput, d interaction.Definition, text string) (*primaryDecision, error) {
	result, err := f.fixtureSession.decide(ctx, in, d, text)
	result.history = f.primary.history
	return result, err
}

func installFixtureSession(cfg *serviceConfig) {
	model := cfg.activityModel
	cfg.trainingSession = func(*trainingMaterials) trainingSession { return fixtureSession{model} }
}

func lessonResult(role, line string) object { return object{"speaker_role": role, "line": line} }

func TestTrainingMemoryBoundaries(t *testing.T) {
	for name, result := range map[string]object{
		"mixed":     {"speaker_role": "tower", "line": "Roger.", "tool": "memory_change", "arguments": recordFeedback},
		"unoffered": {"tool": "memory_change", "arguments": recordFeedback},
		"review":    {"tool": "training_review", "arguments": "{}"},
		"unknown":   {"speaker_role": "pilot", "line": "Roger."},
		"empty":     {"speaker_role": "tower", "line": ""},
		"nul":       {"speaker_role": "tower", "line": "bad\x00line"},
	} {
		t.Run(name, func(t *testing.T) {
			f := newLessonFixture(t)
			f.turn("Should I save that or repeat?", result)
			f.event()
			f.workers.Wait()
			if len(f.publicInput) != 1 || len(f.spoken) != 0 || f.generation != nil || f.current.output != 0 {
				t.Fatal("invalid result accepted")
			}
		})
	}
}
