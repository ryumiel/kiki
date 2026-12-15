package voice

import (
	"context"
	"encoding/json"
	"net"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

var guideRef = instructionRef{"station", "guide.md", "assistant"}

func grantInstructions(t *testing.T, s *memorySource, activity string, refs ...instructionRef) {
	s.Activity = activity
	s.AllowInstructions = true
	bound := *s
	bound.configuredRoot = s.Root
	bound.common = filepath.Join(s.Root, ".git")
	bound.identity, _ = os.Stat(s.Root)
	bound.checkoutInfo, bound.commonInfo = checkoutIdentity(s.Root)
	for _, ref := range refs {
		target, err := bound.instructionTarget(ref)
		if err != nil {
			t.Fatal(err)
		}
		s.InstructionTargets = append(s.InstructionTargets, target)
	}
}

func instructionFixture(t *testing.T, activity string) {
	s := memoryStation(t, guideRef.Source, "scope-marker")
	grantInstructions(t, s, activity, guideRef)
	cfg := object{"sources": []*memorySource{s}}
	if activity == "" {
		cfg["general_instructions"] = []instructionRef{guideRef, guideRef}
	}
	data, err := json.Marshal(cfg)
	if err != nil {
		t.Fatal(err)
	}
	name := filepath.Join(t.TempDir(), "registry.json")
	memoryWrite(t, name, string(data))
	t.Setenv("KIKI_RIO_MEMORY_SOURCES", name)
}

func checkInstructionRequest(t *testing.T, request object, tool string) {
	t.Helper()
	text, _ := request["instructions"].(string)
	tools, _ := request["tools"].([]any)
	if strings.Count(text, "scope-marker") != 1 || !slices.ContainsFunc(tools, func(v any) bool { return v.(object)["name"] == tool }) {
		t.Fatal("guidance or original tool missing", request)
	}
	for _, v := range tools {
		switch v.(object)["name"] {
		case "memory_sync", "memory_change":
			t.Fatal("unexpected mutation authority")
		}
	}
}

func TestInstructionsGeneral(t *testing.T) {
	instructionFixture(t, "")
	testDefinitionRevisionAcrossRealtimeAdapters(t, "guided")
}
func TestInstructionsDCS(t *testing.T) {
	instructionFixture(t, "dcs")
	testSelectedActivityTool(t, "registered_mission_clock", "guided")
}

func revokeInstructionFile() error {
	name := os.Getenv("KIKI_RIO_MEMORY_SOURCES")
	raw, err := os.ReadFile(name)
	if err != nil {
		return err
	}
	return os.WriteFile(name, []byte(strings.Replace(string(raw), `"allow_instructions":true`, `"allow_instructions":false`, 1)), 0600)
}
func instructionWriteFence(t *testing.T, cfg *serviceConfig, dispatched chan bool) {
	observeDispatch(cfg, providerCreate, dispatched)
	cfg.beforeProviderWrite = func(_ context.Context, id providerActionID) bool {
		if id.kind == providerCreate {
			if err := revokeInstructionFile(); err != nil {
				t.Errorf("withdrawal failed: %v", err)
			}
		}
		return true
	}
}
func TestInstructionsRevokeDCS(t *testing.T) {
	instructionFixture(t, "dcs")
	testSelectedActivityTool(t, "registered_mission_clock", "revoke_guide")
}
func TestInstructionsRevokeGeneral(t *testing.T) {
	instructionFixture(t, "")
	dispatched := make(chan bool, 1)
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener { return &capabilityFixtureListener{Listener: ln} }, nil, func(c *serviceConfig) { instructionWriteFence(t, c, dispatched) })
	p, conversation := basePeer(t, f.ln)
	baseRequest(p, conversation, 2, "register", "ok", object{"definition": baseDefinitionFixture("", "")})
	p.send(object{"type": "media_ready", "request_id": 3, "ready": true})
	readBaseFixture(p, "reply")
	p.send(object{"type": "start", "request_id": 4})
	op := readBaseFixture(p, "reply")["operation_id"]
	f.watch(f.peers)
	p.send(object{"type": "utterance_start", "request_id": 5, "operation_id": op, "utterance_id": 1, "interruption": object{"kind": "none"}})
	readBaseFixture(p, "base_definition_admission")
	readBaseFixture(p, "reply")
	sendInputFrame(p, op, 1, 0, testPCM(4, 1))
	endInput(p, op, 6, 1, 4)
	f.wsCommand("input_audio_buffer.append")
	if f.wsCommand("session.update")["session"].(object)["instructions"] != "" {
		t.Fatal("guidance persisted in session")
	}
	f.wsCommand("input_audio_buffer.commit")
	f.provider(f.committed("guide-input"))
	if awaitTestValue(t, f.ctx, dispatched) {
		t.Fatal("sent revoked guide")
	}
	f.noCreate()
	fixtureReadUntil(p, "conversation_event", func(o object) bool { return o["conversation_id"] != conversation })
}

func TestInstructionsLookup(t *testing.T) {
	ctx := t.Context()
	src := memoryStation(t, "station", "private-phrase")
	memoryWrite(t, filepath.Join(src.Root, "lesson.md"), "lesson phrase")
	memoryGit(t, src.Root, "add", "lesson.md")
	memoryGit(t, src.Root, "commit", "-qm", "lesson")
	alias := *src
	alias.ID = "ordinary"
	grantInstructions(t, src, "", guideRef)
	r := memoryFixture(t, src, &alias)
	r.Limits.Millis = 60000
	m := r.lookup("")
	m.scope = &memoryScope{registry: r}
	result := m.call(ctx, "memory_search", `{"source":"station","query":"phrase"}`)
	if !m.verifyReply(ctx, result) || len(m.hits) != 2 {
		t.Fatal(result)
	}
	r.designate("", []instructionRef{guideRef})
	if m.scope.valid() {
		t.Fatal("restored a now-private hit")
	}
	if out := m.call(ctx, "memory_read", `{"match":1}`); out["text"] != nil || out["citation"] != nil {
		t.Fatal(out)
	}
	if m.verifyReply(ctx, object{"citation": m.hits[0]}) {
		t.Fatal("reused prior citation")
	}
	check := func(n int) {
		t.Helper()
		out := r.lookup("").call(ctx, "memory_search", `{"query":"phrase"}`)
		hits, _ := out["matches"].([]memoryHit)
		if len(hits) != n {
			t.Fatal(out)
		}
		for _, h := range hits {
			if n == 3 && h.Source == "station" && h.Path == "guide.md" {
				t.Fatal(h)
			}
		}
	}
	check(3)
	r.Sources[0].AllowInstructions = false
	r.designate("", []instructionRef{guideRef})
	check(3)
	r.designate("", nil)
	check(4)
	r.designate("", []instructionRef{guideRef})
	if r.Sources[0].excluded("guide.md") {
		t.Fatal("denied designation hid ordinary document")
	}
	if _, err := r.loadInstructions(ctx, "", []instructionRef{guideRef}); err == nil {
		t.Fatal("read permission alone granted use")
	}
}

func TestInstructionsLesson(t *testing.T) {
	ctx := t.Context()
	src := memoryStation(t, "station", "shared-A")
	instructor, evaluator := guideRef, guideRef
	instructor.Role = "instructor"
	evaluator.Role = "evaluator"
	rubric := instructionRef{"station", "rubric.md", "evaluator"}
	grantInstructions(t, src, "training", instructor, evaluator, rubric)
	r := memoryFixture(t, src)
	s := r.Sources[0]
	refs := []instructionRef{instructor, evaluator, rubric, instructor}
	r.designate("training", refs)
	load := func(ok bool) *instructionSet {
		t.Helper()
		set, err := r.loadInstructions(ctx, "training", refs)
		if (err == nil) != ok || (set != nil) != ok {
			t.Fatal("partial start or incorrect refusal", err)
		}
		return set
	}
	advance := func() {
		memoryGit(t, s.Root, "add", "-A")
		memoryGit(t, s.Root, "commit", "-qm", "revision")
		if !s.adopt(memoryGit(t, s.Root, "rev-parse", "HEAD")) {
			t.Fatal("cannot advance")
		}
	}
	load(false)
	memoryWrite(t, filepath.Join(s.Root, "rubric.md"), "private rubric")
	advance()
	a := load(true)
	if strings.Contains(a.compose("instructor", ""), "private") || !strings.Contains(a.text["evaluator"], "private") || strings.Count(a.text["instructor"], "shared-A") != 1 {
		t.Fatal(a.text)
	}
	if err := os.Remove(filepath.Join(s.Root, "rubric.md")); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(s.Root, "guide.md"), "shared-B")
	advance()
	load(false)
	if !a.verify(ctx) || !strings.Contains(a.compose("instructor", ""), "shared-A") {
		t.Fatal("lost authorized A")
	}
	memoryWrite(t, filepath.Join(s.Root, "rubric.md"), "restored")
	memoryWrite(t, filepath.Join(s.Root, "guide.md"), "shared-C")
	advance()
	if !strings.Contains(load(true).text["instructor"], "shared-C") {
		t.Fatal("did not load C")
	}
	r.Limits.Output = 3
	load(false)
	r.designate("training", []instructionRef{evaluator})
	if !s.excluded("guide.md") || s.excluded("rubric.md") {
		t.Fatal("role exclusion")
	}
	r.designate("training", nil)
	if s.excluded("guide.md") {
		t.Fatal("last role removed")
	}
}

func TestInstructionsRejectPrimaryAlias(t *testing.T) {
	src := primaryFixture(t)
	alias := &memorySource{ID: "station", Root: src.Root, Kind: "git", Branch: src.Branch}
	grantInstructions(t, alias, "", guideRef)
	r := memoryFixture(t, src, alias)
	r.designate("", []instructionRef{guideRef})
	if _, err := r.loadInstructions(t.Context(), "", []instructionRef{guideRef}); err == nil || r.Sources[1].excluded(guideRef.Path) {
		t.Fatal("Primary alias accepted")
	}
}

func TestInstructionsRegistrationAndRenewal(t *testing.T) {
	ctx := t.Context()
	src := memoryStation(t, guideRef.Source, "revision-A")
	name := memoryConfig(t, src)
	target := strings.TrimSpace(sourceCommand(t, name, true, "", "instruction-target", src.ID, guideRef.Path, guideRef.Role))
	src.AllowInstructions = true
	src.InstructionTargets = []string{target}
	r := memoryFixture(t, src)
	s := r.Sources[0]
	refs := []instructionRef{guideRef}
	r.GeneralInstructions = refs
	service := &voiceService{ctx: ctx, memory: r}
	if !service.ensureGeneralInstructions() {
		t.Fatal("host registration rejected")
	}
	original := service.guidance
	a := original.pins[s].revision
	for _, change := range []string{"unrelated", "revision-B"} {
		path := "guide.md"
		if change == "unrelated" {
			path = "lesson.md"
		}
		memoryWrite(t, filepath.Join(s.Root, path), change)
		memoryGit(t, s.Root, "add", path)
		memoryGit(t, s.Root, "commit", "-qm", change)
		pending, err := r.loadInstructions(ctx, "", refs)
		if err != nil || !strings.Contains(pending.text["assistant"], "revision-A") {
			t.Fatal("external edit became visible", err)
		}
		if !s.adopt(memoryGit(t, s.Root, "rev-parse", "HEAD")) {
			t.Fatal("sync")
		}
		if !service.ensureGeneralInstructions() || service.guidance != original || original.pins[s].revision != a {
			t.Fatal("device handoff replaced scope")
		}
	}
	if !strings.Contains(original.compose("assistant", "policy"), "revision-A") {
		t.Fatal("lost original guide")
	}
	service.restartConversation()
	if original.valid() || !service.ensureGeneralInstructions() || !strings.Contains(service.guidance.text["assistant"], "revision-B") {
		t.Fatal("wrong conversation boundary")
	}
	for _, change := range []func(*memorySource){
		func(s *memorySource) { s.Disabled = true },
		func(s *memorySource) { s.AllowInstructions = false },
		func(s *memorySource) { s.Branch = "other" },
		func(s *memorySource) { s.Activity = "other" },
		func(s *memorySource) { s.Kind = "primary" },
	} {
		changed := *s
		change(&changed)
		r.Sources[0] = &changed
		if _, err := r.loadInstructions(ctx, "", refs); err == nil {
			t.Fatal("changed target authorized")
		}
		r.Sources[0] = s
	}
	if set, err := r.loadInstructions(ctx, "", nil); set != nil || err != nil {
		t.Fatal("unselected guide")
	}
	if set, err := r.loadInstructions(ctx, "", append(refs, instructionRef{s.ID, "lesson.md", "assistant"})); set != nil || err == nil {
		t.Fatal("loaded unapproved sibling")
	}
}

func TestInstructionsWithdrawal(t *testing.T) {
	ctx := t.Context()
	src := memoryStation(t, guideRef.Source, "guide")
	grantInstructions(t, src, "dcs", guideRef)
	r := memoryFixture(t, src)
	refs := []instructionRef{guideRef}
	r.designate("dcs", refs)
	set, err := r.loadInstructions(ctx, "dcs", refs)
	if err != nil {
		t.Fatal(err)
	}
	service := &voiceService{ctx: ctx, memory: r, guidance: set}
	service.activities.selection.start("dcs", activityCoreBinding{logicalID: "test", enrollment: make(chan struct{})})
	service.shared.id = "one"
	service.restartConversation()
	if service.guidance != set || service.activities.selection.id != "dcs" || !set.valid() {
		t.Fatal("DCS renewed with conversation")
	}
	r.Sources[0].AllowInstructions = false
	service.refreshInstructions()
	ended := service.activities.selectionRevision
	service.refreshInstructions()
	if service.guidance != nil || set.valid() || service.activities.selection.id != "" || service.activities.selectionRevision != ended || !r.Sources[0].excluded("guide.md") {
		t.Fatal("withdrawal did not end exactly once")
	}
	r.Sources[0].AllowInstructions = true
	if set.valid() {
		t.Fatal("restored a retired scope")
	}
}

func TestInstructionsRoleRequests(t *testing.T) {
	set := &instructionSet{text: map[string]string{"assistant": "\nshared guide", "evaluator": "\nprivate criterion"}}
	turn := &dcsTurn{guidance: set, catalog: &publicationTurn{registered: true, definitionRevision: "fixture", instructions: "base", tools: []object{{"name": "existing"}}}}
	turn.relayTools = turn.catalog.tools
	for _, follow := range []bool{false, true} {
		create := realtimeCreate{route: turn, dcsFirst: !follow, followup: follow}
		a := providerAction{route: turn}
		for range 2 {
			d := create.definition(a)
			if d.Instructions != "base\nshared guide" || !follow && len(d.Tools) != 1 {
				t.Fatal(d)
			}
		}
	}
	if set.compose("evaluator", "grade") != "grade\nprivate criterion" {
		t.Fatal("role leakage")
	}
	set.retire()
	if (providerAction{route: turn}).memoryValid() {
		t.Fatal("late role result accepted")
	}
}
