package voice

import (
	"context"
	"encoding/json"
	"slices"
	"strings"
	"testing"
)

// The lifetime fixtures also exercise replacement before selection commits.
func (s *voiceService) startFallon(ctx context.Context) (*trainingMaterials, error) {
	return s.startOwnedConversation(ctx)
}

func (s *voiceService) beginFallonActivity() bool {
	return s.bindOwnedConversation(s.lessonMaterials)
}

func (s *voiceService) endFallonActivity() { s.endOwnedConversation() }

func radioFixtureOutput() conversationOutput {
	return conversationOutput{Voices: map[string]string{"instructor": "instructor", "tower": "tower"}, Announcement: "instructor"}
}

func taxiDocuments(t *testing.T) []gitDocument {
	def := lessonDocuments(t)[6]
	def.text = strings.Replace(def.text, "lessons/intro/material.md", "surface.md", 1)
	return []gitDocument{
		{path: "common.md", text: "Practice taxi instructions with Ground and the instructor."},
		{path: "instructor.md", text: "Explain that hold short means stop before the runway holding position marking."},
		{path: "lessons/intro/guidance.md", text: "If the learner says Bravo, say “Check the taxiway. Ground assigned Alpha.”"},
		{path: "assessment/rubric.md", text: "For “Taxi via Alpha” alone, ask “Where must you stop?”"},
		{path: "curriculum.md", text: "Surface movement: taxi routes and runway holding positions."},
		{path: "surface.md", text: "Ground: Taxi via Alpha, hold short of runway 27."},
		def,
	}
}

func TestTrainingLessonFixtures(t *testing.T) {
	departure, taxi := lessonDocuments(t), taxiDocuments(t)
	src := lessonSource(t, departure)
	s := &voiceService{ctx: t.Context(), memory: memoryFixture(t, src)}
	s.shared.Open()
	s.activities.selection.Start(ReservedTrainingActivity, activityCoreBinding{})
	defer s.endFallonActivity()

	start := func() *trainingMaterials {
		t.Helper()
		l, err := s.startFallon(t.Context())
		if err != nil {
			t.Fatal(err)
		}
		if !s.beginFallonActivity() {
			t.Fatal("could not start exercise")
		}
		return l
	}
	check := func(l *trainingMaterials, revision string, docs, other []gitDocument) {
		t.Helper()
		if l.snapshot.Revision != revision {
			t.Fatalf("lesson revision %s, want %s", l.snapshot.Revision, revision)
		}
		in, err := l.input()
		if err != nil {
			t.Fatal(err)
		}
		var references []activityReference
		if json.Unmarshal([]byte(in.referenceData), &references) != nil || len(references) != 2 {
			t.Fatal("wrong reference list")
		}
		for _, doc := range docs {
			var instruction bool
			switch doc.path {
			case "common.md", "instructor.md", "lessons/intro/guidance.md", "assessment/rubric.md":
				instruction = true
			case "activity.yaml":
				continue
			case "curriculum.md", "lessons/intro/material.md", "surface.md":
				if !slices.Contains(references, activityReference{doc.path, doc.text}) {
					t.Error("wrong reference", doc.path)
				}
			default:
				t.Fatalf("unexpected lesson path %s", doc.path)
			}
			if s.memory.Excluded("fallon", doc.path) != instruction || strings.Contains(in.instructions, doc.text) != instruction {
				t.Errorf("%s: expected instruction=%t", doc.path, instruction)
			}
		}
		for _, doc := range other {
			if strings.Contains(in.instructions, doc.text) {
				t.Errorf("instructions include %s from the other revision", doc.path)
			}
		}
	}

	first := memoryGit(t, src.Root, "rev-parse", "HEAD")
	active := start()
	check(active, first, departure, taxi)
	commitLesson(t, src, taxi)
	second := memoryGit(t, src.Root, "rev-parse", "HEAD")
	if !s.memory.Sources[0].FixtureAdopt(second) {
		t.Fatal("could not publish taxi revision")
	}
	check(active, first, departure, taxi)
	s.endFallonActivity()
	check(start(), second, taxi, departure)
}
