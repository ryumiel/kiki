package voice

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
)

// Script the replies. The assertions concern the provider's actual inputs,
// independent of how a live instructor phrases a correction.
func TestTrainingClearanceHistory(t *testing.T) {
	const readback = "Runway 31 Right, cleared for takeoff, heading 040, Departure 360.2, Gunfighter One One."
	const ready = "Fallon Tower, Gunfighter One One, holding short of Runway 31 Left, ready for takeoff."
	f := newLessonFixture(t)
	f.endFallonActivity()
	docs := append(lessonDocuments(t), gitDocument{path: "activity.yaml"})
	for i := range docs {
		root := os.Getenv("KIKI_TEST_FALLON_PACKAGE")
		if root == "" {
			if docs[i].path != "activity.yaml" {
				continue
			}
			root = "../../training/fallon"
		}
		data, err := os.ReadFile(filepath.Join(root, docs[i].path))
		if err != nil {
			t.Fatal(err)
		}
		docs[i].text = string(data)
	}
	f.memory = memoryFixture(t, lessonSource(t, docs))
	f.config.conversationLoader = func(ctx context.Context, r *memory.Registry) (*conversationBundle, error) {
		return readActivityBundle(ctx, r, definitionBinding{"training", "fallon", "activity.yaml", fallonInstructions()})
	}
	agent := &primaryScript{setupFixture: newSetupFixture(t, setupFixtureOptions{})}
	f.config.trainingSession = func(l *trainingMaterials) trainingSession {
		return l.newPrimary(agent.setup.openTrainingPrimary)
	}
	start := func() *trainingMaterials {
		t.Helper()
		l, err := f.startFallon(f.ctx)
		if err != nil || !f.beginFallonActivity() {
			t.Fatal("could not start exercise", err)
		}
		return l
	}
	turn := func(input, role, line string, first bool) {
		t.Helper()
		f.turn(input, nil)
		if first {
			agent.connect()
		}
		agent.message("user", input)
		request := agent.wsCommand("response.create")["response"].(object)
		instructions := request["instructions"].(string)
		if _, explicit := request["input"]; explicit || request["conversation"] != "none" ||
			strings.Contains(instructions, noRadioHistory) || strings.Contains(instructions, legacyCoaching) ||
			!strings.Contains(instructions, "Only a controller transmission") ||
			!strings.Contains(instructions, "Fallon departure lesson card") ||
			!strings.Contains(instructions, "before Tower has issued a clearance") {
			t.Fatal("wrong exercise context or missing lesson guidance")
		}
		resp := object{"id": "response", "metadata": request["metadata"]}
		agent.provider(object{"type": "response.created", "response": resp})
		args, _ := json.Marshal(lessonResult(role, line))
		agent.sendResult(resp, primaryCall("final_line", string(args)))
		f.event()
		f.audio()
		f.heard()
		agent.assistant(role, line)
	}
	defer f.endFallonActivity()
	first := start()
	turn("Ground?", "tower", "Hold position.", true)
	turn("Demonstrate the clearance.", "instructor", sampleClearance, false)
	turn(readback, "instructor", "The lesson uses 31 Left.", false)
	turn(ready, "tower", sampleClearance, false)
	turn(readback, "instructor", "Tower assigned 31 Left.", false)
	if agent.upgradeCount.Load() != 1 {
		t.Fatal("lost the issued clearance across roles")
	}
	f.endFallonActivity()
	next := start()
	if first.ctx.Err() == nil || first.snapshot.Revision != next.snapshot.Revision {
		t.Fatal("expected a retired exercise and the same lesson revision")
	}
	turn(readback, "instructor", "Check the lesson runway side.", true)
	if agent.upgradeCount.Load() != 2 {
		t.Fatal("expected a fresh provider conversation")
	}
}

func TestSingleVoiceGuideHistory(t *testing.T) {
	f := newLessonFixture(t)
	f.endFallonActivity()
	src := stationFiles(t, "equipment", "ordinary")
	memoryGit(t, src.Root, "init", "-q", "-b", "main")
	refs := []instructionRef{{Source: src.ID, Path: "explain.md", Role: "assistant"}}
	commitLesson(t, src, []gitDocument{
		{path: "activity.yaml", text: "instructions:\n  - path: explain.md\n    role: assistant\nreferences: [panel.md]\n"},
		{path: "explain.md", text: "Explain panel indicators."},
		{path: "panel.md", text: "Amber means check filter. Green means normal."},
	})
	grantInstructions(t, src, "training", refs...)
	policy := instructionPolicy
	policy.StaticDesignations = map[string][]instructionRef{"training": refs}
	reg, err := memory.Open(t.Context(), memoryConfig(t, src), policy)
	if err != nil {
		t.Fatal(err)
	}
	f.memory = reg
	f.config.conversationLoader = func(ctx context.Context, r *memory.Registry) (*conversationBundle, error) {
		return readActivityBundle(ctx, r, definitionBinding{"training", src.ID, "activity.yaml", refs})
	}
	agent := &primaryScript{setupFixture: newSetupFixture(t, setupFixtureOptions{})}
	f.config.trainingSession = func(l *trainingMaterials) trainingSession { return l.newPrimary(agent.setup.openTrainingPrimary) }
	speak := f.config.activitySpeech
	f.config.activitySpeech = func(ctx context.Context, text string, slow bool) ([]byte, error) {
		if instructorVoice(ctx) {
			t.Error("expected default voice")
		}
		return speak(ctx, text, slow)
	}
	if _, err := f.startOwnedConversation(f.ctx); err != nil || !f.beginFallonActivity() {
		t.Fatal("guide start", err)
	}
	defer f.endOwnedConversation()
	for i, step := range []struct{ question, answer string }{{"What does amber mean?", "Check the filter."}, {"And green?", "Normal."}} {
		f.turn(step.question, nil)
		if i == 0 {
			agent.connect()
		}
		agent.message("user", step.question)
		req := agent.wsCommand("response.create")["response"].(object)
		prompt := req["instructions"].(string)
		guidance, data, ok := strings.Cut(prompt, "\nReference data (JSON):\n")
		if !ok || !strings.Contains(guidance, "Explain panel indicators.") || strings.Contains(guidance, "check filter") ||
			data != `[{"path":"panel.md","text":"Amber means check filter. Green means normal."}]` ||
			req["input"] != nil || req["conversation"] != "none" {
			t.Fatal("wrong guide input", req)
		}
		for _, bad := range []string{"radio", "tower", "instructor", "curriculum", "material", "readback"} {
			if strings.Contains(strings.ToLower(prompt), bad) {
				t.Fatal("lesson prompt leaked", bad)
			}
		}
		params := req["tools"].([]any)[0].(object)["parameters"].(object)
		if len(params["properties"].(object)) != 1 || params["required"].([]any)[0] != "line" {
			t.Fatal(params)
		}
		resp := object{"id": "response", "metadata": req["metadata"]}
		agent.provider(object{"type": "response.created", "response": resp})
		args, _ := json.Marshal(object{"line": step.answer})
		agent.sendResult(resp, primaryCall("final_line", string(args)))
		f.event()
		f.audio()
		f.heard()
		agent.message("assistant", step.answer)
		if f.spoken[i] != step.answer || agent.upgradeCount.Load() != 1 {
			t.Fatal("lost public speech or provider session")
		}
	}
}
