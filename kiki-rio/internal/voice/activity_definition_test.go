package voice

import (
	"strings"
	"testing"
)

const guideDefinition = `# YAMLonlyMarker
instructions:
  - {path: common.md, role: instructor}
references: [guide/lamps.md]
`

func TestActivityDefinition(t *testing.T) {
	ctx := t.Context()
	binding := definitionBinding{"training", "fallon", "guide/activity.yaml", fallonInstructions()}
	src := lessonSource(t, []gitDocument{
		{path: binding.path, text: guideDefinition},
		{path: "common.md", text: "privateMarker"},
		{path: "instructor.md", text: "omittedMarker"},
		{path: "guide/lamps.md", text: "amberMarker"},
	})
	r := memoryFixture(t, src)
	r.Limits.Millis = 60000
	s := r.Sources[0]
	pin := r.Snapshot(ctx, binding.scope)[s]
	data, err := pin.ActivityDefinition(ctx, binding.path, r.Limits.Output)
	if err != nil {
		t.Fatal(err)
	}
	if _, _, err := pin.Document(ctx, binding.path, r.Limits.Output); err == nil {
		t.Fatal("YAML passed the Markdown reader")
	}
	if _, err := pin.ActivityDefinition(ctx, "common.md", r.Limits.Output); err == nil {
		t.Fatal("definition reader accepted a different filename")
	}
	checkedSearch(t, r.Lookup(binding.scope), "YAMLonlyMarker", 0)
	checkedSearch(t, r.Lookup(binding.scope), "privateMarker", 0)
	checkedSearch(t, r.Lookup(binding.scope), "amberMarker", 1)

	// Advance both the checkout and registered baseline after reading YAML.
	commitLesson(t, src, []gitDocument{
		{path: binding.path, text: guideDefinition + "voices: {coach: instructor, radio: tower}\nannouncement_role: coach\n"},
		{path: "common.md", text: "next instruction"},
		{path: "guide/lamps.md", text: "green"},
	})
	if !s.FixtureAdopt(strings.TrimSpace(memoryGit(t, src.Root, "rev-parse", "HEAD"))) {
		t.Fatal("advance baseline")
	}
	first, err := resolveActivity(ctx, r, binding, pin, data)
	if err != nil || first.revision != pin.Revision() || first.output.Voices != nil ||
		first.guidance.compose("instructor", "") != "\n\nprivateMarker" ||
		len(first.references) != 1 || first.references[0] != (activityReference{"guide/lamps.md", "amberMarker"}) {
		t.Fatal("mixed revisions or roles", err)
	}
	next, err := readActivityBundle(ctx, r, binding)
	if err != nil || next.revision == first.revision || next.references[0].Text != "green" ||
		next.output.Voices["radio"] != "tower" || next.output.Announcement != "coach" {
		t.Fatal("new definition", err)
	}
	checkedSearch(t, r.Lookup(binding.scope), "omittedMarker", 0)
	for name, bad := range map[string]string{
		"empty announcement": guideDefinition + "announcement_role: \"\"\n",
		"blank announcement": guideDefinition + "announcement_role: '  '\n",
		"null voice key":     guideDefinition + "voices: {coach: instructor, null: unsupported}\nannouncement_role: coach\n",
		"null voice map":     guideDefinition + "voices: null\n",
		"null field":         guideDefinition + "null: activate\n",
		"duplicate field":    guideDefinition + "references: [guide/lamps.md]\n",
		"blank instruction":  strings.Replace(guideDefinition, "references:", "  -\nreferences:", 1),
		"null reference":     strings.Replace(guideDefinition, "lamps.md]", "lamps.md, null]", 1),
		"syntax":             "instructions: [",
		"tool":               guideDefinition + "tools: [activate]\n",
		"activity":           guideDefinition + "activity: another\n",
		"extra document":     guideDefinition + "---\n" + guideDefinition,
		"unsupported":        guideDefinition + "voices: {coach: missing}\nannouncement_role: coach\n",
		"announcement":       guideDefinition + "voices: {coach: instructor}\nannouncement_role: other\n",
		"missing":            strings.ReplaceAll(guideDefinition, "lamps.md", "missing.md"),
		"role":               strings.ReplaceAll(guideDefinition, "instructor}", "assistant}"),
		"escape":             strings.ReplaceAll(guideDefinition, "guide/", "../"),
	} {
		t.Run(name, func(t *testing.T) {
			if bundle, err := resolveActivity(ctx, r, binding, pin, []byte(bad)); err == nil || bundle != nil {
				t.Fatal("admitted incomplete bundle")
			}
		})
	}
	omitted := strings.ReplaceAll(guideDefinition, "guide/lamps.md", "instructor.md")
	if bundle, err := resolveActivity(ctx, r, binding, pin, []byte(omitted)); err != errInstructionPermission || bundle != nil {
		t.Fatal("omitted instruction admitted as reference or wrong rejection", err)
	}
	r.Limits.Output = len(data) - 1
	if bundle, err := readActivityBundle(ctx, r, binding); err == nil || bundle != nil {
		t.Fatal("exceeded definition budget")
	}
	r.Limits.Output = len(data) + len("privateMarker") + len("amberMarker") - 1
	if bundle, err := resolveActivity(ctx, r, binding, pin, data); err == nil || bundle != nil {
		t.Fatal("exceeded combined result budget")
	}
}
