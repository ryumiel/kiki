package voice

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

func TestTrainingMaterials(t *testing.T) {
	ctx := t.Context()
	root := t.TempDir()
	if err := os.CopyFS(root, os.DirFS("../../training/fallon")); err != nil {
		t.Fatal(err)
	}
	card, err := os.ReadFile("../../../docs/specs/radio-training-fallon-departure.md")
	if err != nil {
		t.Fatal(err)
	}
	const material = "lessons/intro/material.md"
	const rubric = "assessment/rubric.md"
	memoryWrite(t, filepath.Join(root, material), string(card))
	memoryGit(t, root, "init", "-qb", "main")
	memoryGit(t, root, "-c", "core.autocrlf=false", "add", ".")
	memoryGit(t, root, "commit", "-qm", "first installation")
	src := &memorySource{SourceRef: &sources.SourceRef{ID: "fallon", Activity: "training", Kind: "git", Root: root, Branch: "main"}}
	s := &voiceService{ctx: ctx, memory: memoryFixture(t, src)}
	s.shared.Open()
	refuse := func(reason error) {
		t.Helper()
		if l, err := s.startFallon(ctx); l != nil || !errors.Is(err, reason) {
			t.Fatalf("unexpected admission or reason %v", err)
		}
	}
	start := func() *trainingMaterials {
		t.Helper()
		l, err := s.startFallon(ctx)
		if err != nil {
			t.Fatal(err)
		}
		return l
	}
	refuse(errInstructionPermission)
	grantInstructions(t, src, "training", fallonInstructions()...)
	reload := func() {
		t.Helper()
		raw, err := json.Marshal(object{"sources": []*memorySource{src}})
		if err != nil {
			t.Fatal(err)
		}
		name := s.memory.Path()
		memoryWrite(t, name+".next", string(raw))
		if err := os.Rename(name+".next", name); err != nil {
			t.Fatal(err)
		}
		if active := s.lessonMaterials; active != nil {
			// A request races the watcher. Neither old nor new grants may be assumed.
			if in, err := active.input("evaluator"); err == nil || in != (trainingInput{}) {
				t.Fatal("role input released before registry installation")
			}
			if active.ctx.Err() != nil {
				t.Error("lesson retired before checking the replacement registry")
			}
		}
		next, err := reloadMemory(ctx, name, s.memory)
		if err != nil {
			t.Fatal(err)
		}
		s.installMemoryRegistry(next)
	}
	reload()
	checkExcluded := func() {
		t.Helper()
		for _, ref := range fallonInstructions() {
			if !s.memory.Sources[0].excluded(ref.Path) {
				t.Fatal("visible instruction", ref.Path)
			}
		}
	}
	checkExcluded()
	// Charge every assigned role, including both copies of common.md.
	paths := []string{"curriculum.md", material}
	for _, ref := range fallonInstructions() {
		paths = append(paths, ref.Path)
	}
	total := 0
	for _, path := range paths {
		fi, err := os.Stat(filepath.Join(root, path))
		if err != nil {
			t.Fatal(err)
		}
		total += int(fi.Size())
	}
	s.memory.Limits.Output = total - 1
	if l, err := s.startFallon(ctx); l != nil || !errors.Is(err, errInstructionRead) {
		t.Error("admitted lesson above the combined byte limit")
	}
	s.memory.Limits.Output = total
	a := start()
	director, err := a.input("director")
	if err != nil || director.instructions != "" || !strings.Contains(director.curriculum, "Radio practice") || !strings.Contains(director.material, "Fallon departure lesson card") {
		t.Fatal("missing first lesson", err)
	}
	reload()
	if _, err := a.input("instructor"); err != nil {
		t.Fatal("unchanged grants lost the lesson", err)
	}
	src.Disabled = true
	reload()
	if !errors.Is(context.Cause(a.ctx), errInstructionPermission) {
		t.Fatal("disabled source did not cancel pending work")
	}
	refuse(errInstructionPermission)
	src.Disabled = false
	reload()
	if _, err := a.input("instructor"); err == nil {
		t.Fatal("restoring access revived the old lesson")
	}
	// A process restart must restore the same private designations.
	s.memory, err = loadMemory(ctx, s.memory.Path())
	if err != nil {
		t.Fatal(err)
	}
	checkExcluded()
	a = start()
	// Exercise the same baseline publication boundary as TestInstructionsLesson.
	publish := func() {
		t.Helper()
		memoryGit(t, root, "commit", "-qam", "lesson update")
		if !s.memory.Sources[0].adopt(memoryGit(t, root, "rev-parse", "HEAD")) {
			t.Fatal("cannot publish revision")
		}
	}
	for _, path := range []string{material, "common.md", "lessons/intro/guidance.md", rubric} {
		memoryWrite(t, filepath.Join(root, path), "# RevisionBravo "+path+"\n")
	}
	publish()
	reload()
	checkExcluded()
	out := s.memory.lookup("training").call(ctx, "memory_search", `{"query":"RevisionBravo"}`)
	hits, _ := out["matches"].([]memoryHit)
	if len(hits) != 1 || hits[0].Path != material {
		t.Fatal("ordinary lookup", out)
	}
	check := func(l *trainingMaterials, common, guide, private, facts string) {
		t.Helper()
		instructor, err := l.input("instructor")
		if err != nil || strings.Count(instructor.instructions, common) != 1 || !strings.Contains(instructor.instructions, guide) || strings.Contains(instructor.instructions, private) || !strings.Contains(instructor.material, facts) {
			t.Fatal("retry", err)
		}
		evaluator, err := l.input("evaluator")
		if err != nil || strings.Count(evaluator.instructions, common) != 1 || !strings.Contains(evaluator.instructions, private) || strings.Contains(evaluator.instructions, guide) || evaluator.material != instructor.material {
			t.Fatal("delayed evaluation", err)
		}
	}
	check(a, "Radio practice roles", "Fallon coaching", "Private attempt assessment", "Fallon departure lesson card")
	b := start()
	if a.ctx.Err() == nil {
		t.Fatal("old lesson active")
	}
	check(b, "common.md", "guidance.md", "rubric.md", "RevisionBravo")
	if err := os.Remove(filepath.Join(root, rubric)); err != nil {
		t.Fatal(err)
	}
	publish()
	refuse(errInstructionRead)
	check(b, "common.md", "guidance.md", "rubric.md", "RevisionBravo")
	src.InstructionTargets = src.InstructionTargets[:len(src.InstructionTargets)-1]
	reload()
	checkExcluded()
	if !errors.Is(context.Cause(b.ctx), errInstructionPermission) {
		t.Fatal("rubric revocation did not cancel late assessment")
	}
	src.AllowInstructions = false
	reload()
	checkExcluded()
	if _, err := b.input("evaluator"); !errors.Is(err, errInstructionPermission) {
		t.Fatal("late assessment allowed after withdrawal")
	}
	refuse(errInstructionPermission)
	if len(s.shared.Snapshot()) != 0 {
		t.Fatal("lesson inputs entered shared history")
	}
}
