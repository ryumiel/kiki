package voice

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

func TestTrainingMaterials(t *testing.T) {
	g := newGitRequests(t)
	ctx := g.context()
	src := &memory.Source{SourceRef: &sources.SourceRef{ID: "fallon", Activity: "training", Kind: "git", Root: t.TempDir(), Branch: "main"}}
	gitDirectory(t, src)
	root := src.Root
	pin := strings.Repeat("a", 40)
	name := memoryConfig(t, src)
	open := func() *memory.Registry { return g.openSources(name, map[string]string{src.ID: pin}) }
	s := &voiceService{ctx: ctx, memory: open()}
	s.shared.Open()

	// Use the shipped files as the Git responses. Keep the expected paths
	// independent of the declaration and require only one read of common.md.
	const material = "lessons/intro/material.md"
	const rubric = "assessment/rubric.md"
	paths := []string{"common.md", "instructor.md", "lessons/intro/guidance.md", rubric, "curriculum.md", material}
	docs := map[string]gitDocument{}
	for i, path := range paths {
		file := filepath.Join("../../training/fallon", path)
		if path == material {
			file = "../../../docs/specs/radio-training-fallon-departure.md"
		}
		data, err := os.ReadFile(file)
		if err != nil {
			t.Fatal(err)
		}
		docs[path] = gitDocument{path, strings.Repeat(string(rune('1'+i)), 40), string(data)}
	}
	expectLoad := func() {
		t.Helper()
		g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
		for _, path := range paths {
			doc, ok := docs[path]
			if !ok {
				g.Expect(root, 1, "", "ls-tree", "-z", pin, "--", path)
				return
			}
			g.document(root, pin, doc)
		}
	}
	refuse := func(reason error) {
		t.Helper()
		if l, err := s.startFallon(ctx); l != nil || !errors.Is(err, reason) {
			t.Fatalf("unexpected admission or reason %v", err)
		}
	}
	start := func() *trainingMaterials {
		t.Helper()
		expectLoad()
		l, err := s.startFallon(ctx)
		if err != nil {
			t.Fatal(err)
		}
		return l
	}
	refuse(errInstructionPermission)
	grantInstructions(t, src, "training", fallonInstructions()...)
	replace := func() {
		t.Helper()
		raw, err := json.Marshal(object{"sources": []*memory.Source{src}})
		if err != nil {
			t.Fatal(err)
		}
		g.Check()
		memoryWrite(t, name+".next", string(raw))
		if err := os.Rename(name+".next", name); err != nil {
			t.Fatal(err)
		}
	}
	install := func(afterAcceptance func()) {
		t.Helper()
		replace()
		if active := s.lessonMaterials; active != nil {
			// A request races the watcher. Neither old nor new grants may be assumed.
			if in, err := active.input("evaluator"); err == nil || in != (trainingInput{}) {
				t.Fatal("role input released before registry installation")
			}
			if active.ctx.Err() != nil {
				t.Error("lesson retired before checking the replacement registry")
			}
		}
		if !src.Disabled {
			g.Bind(root, src.Branch)
			if src.Branch != s.memory.Sources[0].Branch {
				g.Tip(root, src.Branch, pin, 1)
			}
		}
		next, err := reloadMemory(ctx, name, s.memory)
		if err != nil {
			t.Fatal(err)
		}
		if !next.IsCurrent() {
			t.Fatal("registry stale before service-loop acceptance")
		}
		if afterAcceptance != nil {
			afterAcceptance()
			if next.IsCurrent() {
				t.Fatal("replacement did not supersede accepted registry")
			}
		}
		s.installMemoryRegistry(next)
		g.Check()
	}
	reload := func() { install(nil) }
	reload()
	checkExcluded := func() {
		t.Helper()
		for _, ref := range fallonInstructions() {
			if !s.memory.Excluded(ref.Source, ref.Path) {
				t.Fatal("visible instruction", ref.Path)
			}
		}
	}
	checkExcluded()
	// Charge every assigned role, including both copies of common.md.
	total := len(docs["common.md"].text)
	for _, doc := range docs {
		total += len(doc.text)
	}
	s.memory.Limits.Output = total - 1
	expectLoad()
	if l, err := s.startFallon(ctx); l != nil || !errors.Is(err, errInstructionRead) {
		t.Error("admitted lesson above the combined byte limit")
	}
	s.memory.Limits.Output = total
	a := start()
	g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
	director, err := a.input("director")
	if err != nil || director.instructions != "" || !strings.Contains(director.curriculum, "Radio practice") || !strings.Contains(director.material, "Fallon departure lesson card") {
		t.Fatal("missing first lesson", err)
	}
	reload()
	g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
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
	// Even explicit grants for a different branch cannot transfer the old
	// lesson, whether that replacement remains current or is superseded.
	for _, branch := range []string{"second", "third"} {
		lesson := start()
		src.Branch = branch
		src.InstructionTargets = nil
		grantInstructions(t, src, "training", fallonInstructions()...)
		if branch == "second" {
			reload()
		} else {
			install(replace)
		}
		for _, ref := range fallonInstructions() {
			if !s.memory.PermitsInstruction("training", ref) {
				t.Fatal("replacement target lacks its own grant", ref)
			}
		}
		if !errors.Is(context.Cause(lesson.ctx), errInstructionPermission) || s.lessonMaterials != nil {
			t.Fatal("lesson survived a branch change", branch)
		}
	}
	// A process restart must restore the same private designations.
	s.memory = open()
	checkExcluded()
	a = start()
	publish := func(next string) {
		t.Helper()
		g.Check()
		pin = next
		if !s.memory.Sources[0].FixtureAdopt(pin) {
			t.Fatal("cannot publish revision")
		}
	}
	first := pin
	for i, path := range []string{material, "common.md", "instructor.md", "lessons/intro/guidance.md", rubric} {
		docs[path] = gitDocument{path, strings.Repeat(string(rune('a'+i)), 40), "# RevisionBravo " + path + "\n"}
	}
	publish(strings.Repeat("b", 40))
	second := pin
	// Supersede a granting registry between acceptance and rebinding.
	// Access stays fenced until the next installation, but A must survive.
	install(replace)
	if in, err := a.input("evaluator"); !errors.Is(err, errInstructionPermission) || in != (trainingInput{}) {
		t.Fatal("superseded installation released evaluator input", err)
	}
	if a.ctx.Err() != nil || s.lessonMaterials != a {
		t.Fatal("superseded installation retired lesson A", context.Cause(a.ctx))
	}
	reload()
	checkExcluded()
	// Enumerate every private path, but permit blob reads only for ordinary material.
	g.search(root, pin, true, gitDocument{path: rubric}, gitDocument{path: "common.md"}, docs["curriculum.md"], gitDocument{path: "instructor.md"}, gitDocument{path: "lessons/intro/guidance.md"}, docs[material])
	lookup := s.memory.Lookup("training")
	out := lookup.Read(ctx, memoryQuery("memory_search", "{\"query\":\"RevisionBravo\"}"))
	hits, _ := out["matches"].([]memory.Hit)
	if !lookup.VerifyReply(ctx, out, nil) || out["partial"] == true || len(hits) != 1 || hits[0].Path != material || hits[0].Version != pin {
		t.Fatal("ordinary lookup", out)
	}
	g.Check()
	check := func(l *trainingMaterials, rev, common, guide, brief, private, facts string) {
		t.Helper()
		g.Expect(root, 2, "commit\n", "cat-file", "-t", rev)
		instructor, err := l.input("instructor")
		if err != nil || strings.Count(instructor.instructions, common) != 1 || !strings.Contains(instructor.instructions, guide) || !strings.Contains(instructor.instructions, brief) || strings.Contains(instructor.instructions, private) || !strings.Contains(instructor.material, facts) {
			t.Fatal("retry", err)
		}
		evaluator, err := l.input("evaluator")
		if err != nil || strings.Count(evaluator.instructions, common) != 1 || !strings.Contains(evaluator.instructions, private) || strings.Contains(evaluator.instructions, guide) || strings.Contains(evaluator.instructions, brief) || evaluator.material != instructor.material {
			t.Fatal("delayed evaluation", err)
		}
	}
	check(a, first, "Radio practice roles", "Fallon coaching", "Flight Instructor", "Private attempt assessment", "Fallon departure lesson card")
	b := start()
	if a.ctx.Err() == nil {
		t.Fatal("old lesson active")
	}
	check(b, second, "common.md", "guidance.md", "instructor.md", "rubric.md", "RevisionBravo")
	delete(docs, rubric)
	publish(strings.Repeat("c", 40))
	expectLoad()
	refuse(errInstructionRead)
	check(b, second, "common.md", "guidance.md", "instructor.md", "rubric.md", "RevisionBravo")
	targets := src.InstructionTargets
	src.InstructionTargets = targets[:len(targets)-1]
	// A later grant cannot erase an already witnessed revocation.
	install(func() {
		src.InstructionTargets = targets
		replace()
	})
	checkExcluded()
	if !errors.Is(context.Cause(b.ctx), errInstructionPermission) {
		t.Fatal("rubric revocation did not cancel late assessment")
	}
	reload()
	if _, err := b.input("evaluator"); !errors.Is(err, errInstructionPermission) {
		t.Fatal("restoring the rubric revived the canceled lesson")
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
