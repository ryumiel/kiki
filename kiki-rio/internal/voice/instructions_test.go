package voice

import (
	"context"
	"encoding/json"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

var guideRef = instructionRef{Source: "station", Path: "guide.md", Role: "assistant"}

func copyInstructionSource(src *memory.Source) memory.Source {
	clone, ref := *src, *src.SourceRef
	ref.InstructionTargets = slices.Clone(ref.InstructionTargets)
	clone.SourceRef = &ref
	return clone
}

func grantInstructions(t *testing.T, s *memory.Source, activity string, refs ...instructionRef) {
	s.Activity = activity
	s.AllowInstructions = true
	for _, ref := range refs {
		target, err := memory.FixtureInstructionTarget(s, ref)
		if err != nil {
			t.Fatal(err)
		}
		s.InstructionTargets = append(s.InstructionTargets, target)
	}
}

func instructionFixture(t *testing.T, activity string) {
	instructionConfig(t, memoryStation(t, guideRef.Source, "scope-marker"), activity)
}

// Observe pin checks at admission and provider writes, including re-binding
// after a live revocation. Each adapter owns its registry and command queue.
func instructionRegistry(t *testing.T, activity string, snapshots, deliveries int, revoke bool) *memory.Registry {
	t.Helper()
	g := newGitRequests(t)
	src := stationFiles(t, guideRef.Source, "scope-marker")
	gitDirectory(t, src)
	name := instructionConfig(t, src, activity)
	r := g.openSources(name, map[string]string{src.ID: noticePin})
	g.instructionGuide(src.Root, noticePin, "scope-marker")
	g.Expect(src.Root, snapshots+deliveries, "commit\n", "cat-file", "-t", noticePin)
	if revoke {
		g.Bind(src.Root, "main")
	}
	return r
}

func instructionConfig(t *testing.T, s *memory.Source, activity string) string {
	t.Helper()
	grantInstructions(t, s, activity, guideRef)
	cfg := object{"sources": []*memory.Source{s}}
	if activity == "" {
		// Repeat beyond the DCS wire limit. General must load the guide once.
		cfg["general_instructions"] = slices.Repeat([]instructionRef{guideRef}, 17)
	}
	data, err := json.Marshal(cfg)
	if err != nil {
		t.Fatal(err)
	}
	name := filepath.Join(t.TempDir(), "registry.json")
	memoryWrite(t, name, string(data))
	t.Setenv("KIKI_RIO_MEMORY_SOURCES", name)
	return name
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
		case "memory_change", "memory_observe":
			t.Fatal("unexpected mutation authority")
		}
	}
}

func TestInstructionsGeneral(t *testing.T) {
	testDefinitionRevisionAcrossRealtimeAdapters(t, "guided")
}

func TestInstructionsDCSReferenceLimit(t *testing.T) {
	ref := object{"source": guideRef.Source, "path": guideRef.Path, "role": guideRef.Role}
	for _, n := range []int{16, 17} {
		_, ok := decodeInstructionRefs(object{"activity_id": "dcs", "instruction_refs": slices.Repeat([]any{ref}, n)})
		if ok != (n == 16) {
			t.Fatalf("DCS accepted %d references: %t", n, ok)
		}
	}
}

func TestInstructionsDCS(t *testing.T) {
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
	testSelectedActivityTool(t, "registered_mission_clock", "revoke_guide")
}
func TestInstructionsRevokeGeneral(t *testing.T) {
	r := instructionRegistry(t, "", 2, 3, true)
	dispatched := make(chan bool, 1)
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener { return &capabilityFixtureListener{Listener: ln} }, nil, func(c *serviceConfig) { c.fixtureMemory = r; instructionWriteFence(t, c, dispatched) })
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
	t.Parallel()
	ctx := t.Context()
	src := stationFiles(t, "station", "private-phrase")
	alias := copyInstructionSource(src)
	alias.ID = "ordinary"
	r := decisionRegistry(t, src, &alias)
	grantInstructions(t, r.Sources[0], "", guideRef)
	lookup := func() *memory.Lookup {
		m, inputs := guideLookup(t, r, "", "private-phrase", "private-phrase")
		for source, g := range inputs {
			g.extra = map[string]string{"lesson.md": "lesson phrase"}
			inputs[source] = g
		}
		return m
	}
	m := lookup()
	turn := &memoryTurn{ctx: ctx, lookup: m, scope: &memoryScope{registry: r}}
	result := m.Read(ctx, memoryQuery("memory_search", `{"source":"station","query":"phrase"}`))
	if !turn.verifyReply(ctx, result) || len(m.Hits()) != 2 {
		t.Fatal(result)
	}
	r.DesignateFor("", "", []instructionRef{guideRef})
	if turn.scope.valid() {
		t.Fatal("restored a now-private hit")
	}
	if out := m.Read(ctx, memoryQuery("memory_read", `{"match":1}`)); out["text"] != nil || out["citation"] != nil {
		t.Fatal(out)
	}
	if turn.verifyReply(ctx, object{"citation": m.Hits()[0]}) {
		t.Fatal("reused prior citation")
	}
	check := func(n int) {
		t.Helper()
		q := lookup()
		out := q.Read(ctx, memoryQuery("memory_search", `{"query":"phrase"}`))
		hits, _ := out["matches"].([]memory.Hit)
		if !q.VerifyReply(ctx, out, nil) || out["partial"] == true || len(hits) != n {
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
	r.DesignateFor("", "", []instructionRef{guideRef})
	check(3)
	r.DesignateFor("", "", nil)
	check(4)
	r.DesignateFor("", "", []instructionRef{guideRef})
	if r.Sources[0].Excluded("guide.md") {
		t.Fatal("denied designation hid ordinary document")
	}
	if _, err := loadInstructions(r, ctx, "", []instructionRef{guideRef}); err == nil {
		t.Fatal("read permission alone granted use")
	}
}

func TestInstructionsRestart(t *testing.T) {
	t.Parallel()
	for _, activity := range []string{"", "dcs"} {
		t.Run("scope-"+activity, func(t *testing.T) {
			g := newGitRequests(t)
			ctx := g.context()
			src := stationFiles(t, "station", "secret-body-marker")
			gitDirectory(t, src)
			src.Activity = activity
			alias := copyInstructionSource(src)
			alias.ID = "ordinary"
			grantInstructions(t, src, activity, guideRef)
			refs := []instructionRef{guideRef}
			name := memoryConfig(t, src, &alias)
			restart := func(allow, selected bool) *memory.Registry {
				t.Helper()
				src.AllowInstructions = allow
				cfg := object{"sources": []*memory.Source{src, &alias}}
				if activity == "" && selected {
					cfg["general_instructions"] = refs
				}
				raw, err := json.Marshal(cfg)
				if err != nil {
					t.Fatal(err)
				}
				memoryWrite(t, name, string(raw))
				g.Bind(src.Root, "main")
				g.Bind(src.Root, "main")
				g.Tip(src.Root, "main", strings.Repeat("a", 40), 2)
				r, err := loadMemory(ctx, name)
				g.Check()
				if err != nil {
					t.Fatal(err)
				}
				if activity == "dcs" {
					var declared []instructionRef
					if selected {
						declared = refs
					}
					if err := r.DesignateFor("relay:owner", activity, declared); err != nil {
						t.Fatal(err)
					}
				}
				return r
			}
			check := func(r *memory.Registry, excluded bool) {
				t.Helper()
				if r.Sources[0].Excluded(guideRef.Path) != excluded || r.Sources[1].Excluded(guideRef.Path) {
					t.Fatal("wrong registration exclusion", excluded)
				}
				// Restart and authorization are real. Both registrations expose
				// the same input to the ordinary search exclusion policy.
				const body = "secret-body-marker"
				lookup, _ := guideLookup(t, r, activity, body, body)
				out := lookup.Read(ctx, memoryQuery("memory_search", `{"query":"marker"}`))
				hits, _ := out["matches"].([]memory.Hit)
				if excluded && (len(hits) != 1 || hits[0].Origin().ID != "ordinary") || !excluded && len(hits) != 2 {
					t.Fatal(out)
				}
			}
			check(restart(false, true), false)
			check(restart(true, true), true)
			src.InstructionTargets = nil
			noTarget := restart(true, true)
			check(noTarget, true)
			if _, err := loadInstructions(noTarget, ctx, activity, refs); err == nil {
				t.Fatal("removed target granted use")
			}
			revoked := restart(false, true)
			check(revoked, true)
			if _, err := loadInstructions(revoked, ctx, activity, refs); err == nil {
				t.Fatal("restored use permission")
			}
			check(restart(false, false), false)
			check(restart(false, true), false)
		})
	}
}

func TestInstructionsDesignationPublication(t *testing.T) {
	g := newGitRequests(t)
	src := stationFiles(t, "station", "never-copy-this-body")
	gitDirectory(t, src)
	grantInstructions(t, src, "dcs", guideRef)
	r := g.openSources(memoryConfig(t, src), map[string]string{src.ID: noticePin})
	refs := []instructionRef{guideRef}
	name := r.Path() + designationSuffix
	for _, owner := range []string{"relay:a", "relay:b"} {
		if err := r.DesignateFor(owner, "dcs", refs); err != nil {
			t.Fatal(err)
		}
	}
	data, err := os.ReadFile(name)
	if err != nil || strings.Contains(string(data), "never-copy-this-body") || strings.Contains(string(data), "allow_instructions") {
		t.Fatal("unexpected persisted content", err)
	}
	if err := r.DesignateFor("relay:a", "dcs", nil); err != nil || !r.Sources[0].Excluded("guide.md") {
		t.Fatal("removed shared exclusion", err)
	}
	if err := os.Mkdir(r.Path()+".lock", 0700); err != nil {
		t.Fatal(err)
	}
	if err := r.DesignateFor("relay:b", "dcs", nil); err == nil || !r.Sources[0].Excluded("guide.md") {
		t.Fatal("lost exclusion on failed publication")
	}
	if err := os.Remove(r.Path() + ".lock"); err != nil {
		t.Fatal(err)
	}
	if err := r.DesignateFor("relay:b", "dcs", nil); err != nil || r.Sources[0].Excluded("guide.md") {
		t.Fatal("last designation retained", err)
	}
	if _, err := os.Stat(name); !os.IsNotExist(err) {
		t.Fatal("retained obsolete file", err)
	}
	memoryWrite(t, name, "{")
	g.Bind(src.Root, "main")
	g.Tip(src.Root, "main", noticePin, 1)
	if _, err := loadMemory(g.context(), r.Path()); err == nil {
		t.Fatal("ignored malformed designation state")
	}
}

func TestInstructionsLesson(t *testing.T) {
	ctx := t.Context()
	g := newGitRequests(t)
	src := stationFiles(t, "station", "shared-A")
	gitDirectory(t, src)
	pin := strings.Repeat("a", 40)
	instructor, evaluator := guideRef, guideRef
	instructor.Role = "instructor"
	evaluator.Role = "evaluator"
	rubric := instructionRef{Source: "station", Path: "rubric.md", Role: "evaluator"}
	grantInstructions(t, src, "training", instructor, evaluator, rubric)
	r := g.openSources(memoryConfig(t, src), map[string]string{src.ID: pin})
	s := r.Sources[0]
	refs := []instructionRef{instructor, evaluator, rubric, instructor}
	r.DesignateFor("training", "training", refs)
	load := func(ok bool) *instructionSet {
		t.Helper()
		set, err := loadInstructions(r, ctx, "training", refs)
		if (err == nil) != ok || (set != nil) != ok {
			t.Fatal("partial start or incorrect refusal", err)
		}
		return set
	}
	advance := func(next string) {
		g.Check()
		pin = next
		if !s.FixtureAdopt(pin) {
			t.Fatal("cannot advance")
		}
	}
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), "# Station\n\n## Lobby\nshared-A\n"}
	g.Expect(s.Root, 1, "commit\n", "cat-file", "-t", pin)
	g.document(s.Root, pin, guide)
	g.Expect(s.Root, 1, "", "ls-tree", "-z", pin, "--", rubric.Path)
	load(false)
	memoryWrite(t, filepath.Join(s.Root, "rubric.md"), "private rubric")
	advance(strings.Repeat("b", 40))
	g.Expect(s.Root, 2, "commit\n", "cat-file", "-t", pin)
	g.document(s.Root, pin, guide)
	g.document(s.Root, pin, gitDocument{rubric.Path, strings.Repeat("2", 40), "private rubric"})
	type lessonInput struct {
		lesson, device string
		attempt        int
	}
	var previous lessonInput
	var active *instructionSet
	enter := func(input lessonInput) *instructionSet {
		t.Helper()
		if input.lesson != previous.lesson {
			active.retire()
			active = load(true)
		}
		previous = input
		if !active.verify(ctx) {
			t.Fatal("lost lesson", input)
		}
		return active
	}
	a := enter(lessonInput{"one", "desktop", 1})
	if strings.Contains(a.compose("instructor", ""), "private") || !strings.Contains(a.text["evaluator"], "private") || strings.Count(a.text["instructor"], "shared-A") != 1 {
		t.Fatal(a.text)
	}
	if err := os.Remove(filepath.Join(s.Root, "rubric.md")); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(s.Root, "guide.md"), "shared-B")
	lessonOne := pin
	advance(strings.Repeat("c", 40))
	g.Expect(s.Root, 1, "commit\n", "cat-file", "-t", pin)
	g.document(s.Root, pin, gitDocument{"guide.md", strings.Repeat("3", 40), "shared-B"})
	g.Expect(s.Root, 1, "", "ls-tree", "-z", pin, "--", rubric.Path)
	load(false)
	g.Expect(s.Root, 2, "commit\n", "cat-file", "-t", lessonOne)
	for _, input := range []lessonInput{{"one", "desktop", 2}, {"one", "headset", 2}} {
		set := enter(input)
		for _, role := range []string{"instructor", "evaluator"} {
			request := set.compose(role, "base")
			if set != a || strings.Count(request, "shared-A") != 1 || strings.Contains(request, "shared-B") || strings.Contains(request, "private rubric") != (role == "evaluator") {
				t.Fatal(input, role, request)
			}
		}
	}
	memoryWrite(t, filepath.Join(s.Root, "rubric.md"), "restored")
	memoryWrite(t, filepath.Join(s.Root, "guide.md"), "shared-C")
	advance(strings.Repeat("d", 40))
	guide = gitDocument{"guide.md", strings.Repeat("4", 40), "shared-C"}
	g.Expect(s.Root, 2, "commit\n", "cat-file", "-t", pin)
	g.document(s.Root, pin, guide)
	g.document(s.Root, pin, gitDocument{rubric.Path, strings.Repeat("5", 40), "restored"})
	if !strings.Contains(enter(lessonInput{"two", "headset", 1}).text["instructor"], "shared-C") || a.valid() {
		t.Fatal("did not load C")
	}
	g.Check()
	r.Limits.Output = 3
	g.Expect(s.Root, 1, "commit\n", "cat-file", "-t", pin)
	g.document(s.Root, pin, guide)
	load(false)
	r.DesignateFor("training", "training", []instructionRef{evaluator})
	if !s.Excluded("guide.md") || s.Excluded("rubric.md") {
		t.Fatal("role exclusion")
	}
	r.DesignateFor("training", "training", nil)
	if s.Excluded("guide.md") {
		t.Fatal("last role removed")
	}
}

func TestInstructionsRejectPrimaryAlias(t *testing.T) {
	g := newGitRequests(t)
	src := stationFiles(t, "personal", "red bench")
	src.Kind = "primary"
	gitDirectory(t, src)
	alias := &memory.Source{SourceRef: &sources.SourceRef{ID: "station", Root: src.Root, Kind: "git", Branch: src.Branch}}
	grantInstructions(t, alias, "", guideRef)
	r := g.openSources(memoryConfig(t, src, alias), map[string]string{src.ID: noticePin, alias.ID: noticePin})
	r.DesignateFor("", "", []instructionRef{guideRef})
	if _, err := loadInstructions(r, t.Context(), "", []instructionRef{guideRef}); err == nil || r.Sources[1].Excluded(guideRef.Path) {
		t.Fatal("Primary alias accepted")
	}
	r.GeneralInstructions = []instructionRef{guideRef}
	if permitsVersion(r, &instructionSet{refs: []instructionRef{guideRef}}) {
		t.Fatal("observed Primary alias allowed")
	}
}

func TestInstructionsRegistrationAndRenewal(t *testing.T) {
	g := newGitRequests(t)
	ctx := t.Context()
	src := stationFiles(t, guideRef.Source, "revision-A")
	gitDirectory(t, src)
	g.Bind(src.Root, "main")
	name := memoryConfig(t, src)
	target := strings.TrimSpace(sourceCommandContext(t, g.context(), name, true, "", "instruction-target", src.ID, guideRef.Path, guideRef.Role))
	src.AllowInstructions = true
	src.InstructionTargets = []string{target}
	pin := strings.Repeat("a", 40)
	r := g.openSources(memoryConfig(t, src), map[string]string{src.ID: pin})
	g.instructionGuide(src.Root, pin, "revision-A")
	s := r.Sources[0]
	refs := []instructionRef{guideRef}
	r.GeneralInstructions = refs
	service := &voiceService{ctx: ctx, memory: r}
	if !service.ensureGeneralInstructions() {
		t.Fatal("host registration rejected")
	}
	original := service.guidance
	cancelled, cancel := context.WithCancel(ctx)
	cancel()
	// CommandContext refuses to start when cancellation precedes verification.
	g.Expect(src.Root, 1, "", "cat-file", "-t", pin).StartErr = context.Canceled
	if original.verify(cancelled) || !original.valid() {
		t.Error("request cancellation retired an authorized conversation")
	}
	a := original.pins[s].Revision()
	for _, change := range []string{"unrelated", "revision-B"} {
		path := "guide.md"
		if change == "unrelated" {
			path = "lesson.md"
		}
		memoryWrite(t, filepath.Join(s.Root, path), change)
		g.Check()
		g.instructionGuide(src.Root, pin, "revision-A")
		pending, err := loadInstructions(r, ctx, "", refs)
		if err != nil || !strings.Contains(pending.text["assistant"], "revision-A") {
			t.Fatal("external edit became visible", err)
		}
		pin = strings.Repeat("c", 40)
		if change == "revision-B" {
			pin = strings.Repeat("d", 40)
		}
		if !s.FixtureAdopt(pin) {
			t.Fatal("sync")
		}
		if !service.ensureGeneralInstructions() || service.guidance != original || original.pins[s].Revision() != a {
			t.Fatal("device handoff replaced scope")
		}
	}
	if !strings.Contains(original.compose("assistant", "policy"), "revision-A") {
		t.Fatal("lost original guide")
	}
	g.Check()
	g.Expect(src.Root, 1, "commit\n", "cat-file", "-t", pin)
	g.document(src.Root, pin, gitDocument{"guide.md", strings.Repeat("2", 40), "revision-B"})
	service.transitionConversation(renewConversation)
	if original.valid() || !service.ensureGeneralInstructions() || !strings.Contains(service.guidance.text["assistant"], "revision-B") {
		t.Fatal("wrong conversation boundary")
	}
	for _, change := range []func(*memory.Source){
		func(s *memory.Source) { s.Disabled = true },
		func(s *memory.Source) { s.AllowInstructions = false },
		func(s *memory.Source) { s.Branch = "other" },
		func(s *memory.Source) { s.Activity = "other" },
		func(s *memory.Source) { s.Kind = "primary" },
	} {
		changed := copyInstructionSource(s)
		change(&changed)
		r.Sources[0] = &changed
		if _, err := loadInstructions(r, ctx, "", refs); err == nil {
			t.Fatal("changed target authorized")
		}
		r.Sources[0] = s
	}
	if set, err := loadInstructions(r, ctx, "", nil); set != nil || err != nil {
		t.Fatal("unselected guide")
	}
	if set, err := loadInstructions(r, ctx, "", append(refs, instructionRef{Source: s.ID, Path: "lesson.md", Role: "assistant"})); set != nil || err == nil {
		t.Fatal("loaded unapproved sibling")
	}
}

func TestInstructionsWithdrawal(t *testing.T) {
	ctx := t.Context()
	g := newGitRequests(t)
	src := stationFiles(t, guideRef.Source, "guide")
	gitDirectory(t, src)
	grantInstructions(t, src, "dcs", guideRef)
	r := g.openSources(memoryConfig(t, src), map[string]string{src.ID: noticePin})
	g.instructionGuide(src.Root, noticePin, "guide")
	refs := []instructionRef{guideRef}
	r.DesignateFor("dcs", "dcs", refs)
	set, err := loadInstructions(r, ctx, "dcs", refs)
	if err != nil {
		t.Fatal(err)
	}
	service := &voiceService{ctx: ctx, memory: r, guidance: set}
	service.activities.selection.Start("dcs", activityCoreBinding{logicalID: "test", enrollment: make(chan struct{})})
	service.shared.Open()
	service.transitionConversation(renewConversation)
	if service.guidance != set || service.activities.selection.ID != "dcs" || !set.valid() {
		t.Fatal("DCS renewed with conversation")
	}
	opCtx, cancel := context.WithCancel(ctx)
	defer cancel()
	timer := time.NewTimer(time.Hour)
	defer timer.Stop()
	op := &voiceOperation{ctx: opCtx, cancel: cancel, realTimers: map[string]*time.Timer{"independent": timer}}
	service.operation = op
	r.Sources[0].AllowInstructions = false
	service.refreshInstructions()
	if service.operation != op || opCtx.Err() != nil || !timer.Stop() {
		t.Error("guidance withdrawal stopped voice or elapsed timer")
	}
	ended := service.activities.selection.Revision
	service.refreshInstructions()
	if service.guidance != nil || set.valid() || service.activities.selection.ID != "" || service.activities.selection.Revision != ended || !r.Sources[0].Excluded("guide.md") {
		t.Fatal("withdrawal did not end exactly once")
	}
	r.Sources[0].AllowInstructions = true
	if set.valid() {
		t.Fatal("restored a retired scope")
	}
}

type withdrawnPairing struct {
	net.Conn
	protectedAttachment
	checks int
}

func (c *withdrawnPairing) PairingRevoked() bool { c.checks++; return c.checks > 1 }

func TestInstructionsLostRelay(t *testing.T) {
	ch := make(chan struct{})
	conn := &withdrawnPairing{}
	state := newCoreRelayState("owner", nil)
	state.publish("source", 0)
	relay := &attachedCoreRelay{state: state, binding: activityCoreBinding{ch, "owner"}, definition: activityDefinition{id: "dcs", refs: []instructionRef{guideRef}}}
	peer := &voiceAttachment{conn: conn, attachment: &attachment{hello: true}, capabilityEnrollment: capabilityEnrollment{revoked: ch}, coreRelay: relay}
	s := &voiceService{ctx: t.Context(), peers: map[*voiceAttachment]struct{}{peer: {}}}
	if status := s.applyActivity(peer, object{"op": "start", "activity": "dcs"}); status != "unavailable" || s.activities.selection.ID != "" || s.activities.selection.Revision != 0 || conn.checks < 2 {
		t.Fatal(status, conn.checks, s.activities.selection)
	}
}

func TestInstructionsUnrelatedReload(t *testing.T) {
	g := newGitRequests(t)
	src := stationFiles(t, "station", "old")
	gitDirectory(t, src)
	grantInstructions(t, src, "dcs", guideRef)
	r := g.openSources(memoryConfig(t, src), map[string]string{src.ID: noticePin})
	g.instructionGuide(src.Root, noticePin, "old")
	old, err := loadInstructions(r, t.Context(), "dcs", []instructionRef{guideRef})
	if err != nil {
		t.Fatal(err)
	}
	s := &voiceService{ctx: t.Context(), memory: r, guidance: old}
	s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "owner"})
	raw, err := json.Marshal(object{"sources": []*memory.Source{src}, "revision": "unrelated"})
	if err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, r.Path(), string(raw))
	if s.beginProviderWrite(providerAction{providerActionID: providerActionID{kind: providerCreate}}) {
		t.Fatal("stale write allowed")
	}
	g.Bind(src.Root, "main")
	next, err := reloadMemory(g.context(), r.Path(), r)
	if err != nil {
		t.Fatal(err)
	}
	scope := &memoryScope{activity: "dcs", guidance: old, registry: r}
	timer := time.NewTimer(time.Hour)
	defer timer.Stop()
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	op := &voiceOperation{ctx: ctx, cancel: cancel, memoryContext: scope, realTimers: map[string]*time.Timer{"elapsed": timer}}
	s.operation, s.memoryScope = op, scope
	s.installMemoryRegistry(next)
	if s.operation != op || !timer.Stop() || !scope.expired.Load() {
		t.Fatal("reload stopped voice or reused stale delivery")
	}
	if s.activities.selection.ID != "dcs" || s.guidance == nil || !s.guidance.valid() || s.guidance.pins[next.Sources[0]].Revision() != old.pins[r.Sources[0]].Revision() {
		t.Fatal("unrelated change ended activity")
	}
}

func TestInstructionsWithdrawalDuringPublicationFailure(t *testing.T) {
	g := newGitRequests(t)
	src := stationFiles(t, "station", "guide")
	gitDirectory(t, src)
	grantInstructions(t, src, "dcs", guideRef)
	other := copyInstructionSource(src)
	other.ID = "second"
	otherRef := instructionRef{Source: "second", Path: "guide.md", Role: "assistant"}
	grantInstructions(t, &other, "dcs", otherRef)
	r := g.openSources(memoryConfig(t, src, &other), map[string]string{src.ID: noticePin, other.ID: noticePin})
	g.instructionGuide(src.Root, noticePin, "guide")
	set, err := loadInstructions(r, t.Context(), "dcs", []instructionRef{guideRef})
	if err != nil {
		t.Fatal(err)
	}
	state := newCoreRelayState("fixture", nil)
	state.publish("instance", 0)
	ch := make(chan struct{})
	relay := &attachedCoreRelay{state: state, binding: activityCoreBinding{ch, "second"}, definition: activityDefinition{id: "dcs", refs: []instructionRef{otherRef}}}
	peer := &voiceAttachment{attachment: &attachment{hello: true, send: func(object) error { return nil }}, capabilityEnrollment: capabilityEnrollment{revoked: ch}, coreRelay: relay}
	s := &voiceService{ctx: t.Context(), memory: r, guidance: set, peers: map[*voiceAttachment]struct{}{peer: {}}}
	s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "owner"})
	if err := os.Mkdir(r.Path()+".lock", 0700); err != nil {
		t.Fatal(err)
	}
	r.Sources[0].AllowInstructions = false
	s.refreshInstructions()
	if r.IsCurrent() || s.guidance != nil || s.activities.selection.ID != "" || !set.retired.Load() {
		t.Fatal("publication failure masked withdrawal")
	}
	if err := os.Remove(r.Path() + ".lock"); err != nil {
		t.Fatal(err)
	}
	g.Bind(src.Root, "main")
	g.Bind(other.Root, "main")
	s.memory, err = reloadMemory(g.context(), r.Path(), r)
	if err != nil {
		t.Fatal(err)
	}
	s.refreshInstructions()
	if s.guidance != nil || s.activities.selection.ID != "" {
		t.Fatal("regrant resumed withdrawn activity")
	}
}

func TestInstructionsGeneralRoundTrip(t *testing.T) {
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	g := newGitRequests(t)
	src := stationFiles(t, "station", "first-version")
	gitDirectory(t, src)
	grantInstructions(t, src, "", guideRef)
	r := g.openSources(memoryConfig(t, src), map[string]string{src.ID: noticePin})
	g.instructionGuide(src.Root, noticePin, "first-version")
	r.GeneralInstructions = []instructionRef{guideRef}
	timer := time.NewTimer(time.Hour)
	defer timer.Stop()
	op := &voiceOperation{ctx: ctx, cancel: cancel, realTimers: map[string]*time.Timer{"elapsed": timer}}
	s := &voiceService{ctx: ctx, memory: r, operation: op}
	if !s.ensureGeneralInstructions() {
		t.Fatal("initial admission")
	}
	a := s.guidance
	memoryWrite(t, filepath.Join(src.Root, "guide.md"), "next-version")
	next := strings.Repeat("d", 40)
	if !r.Sources[0].FixtureAdopt(next) {
		t.Fatal("sync")
	}
	s.shared.Open()
	s.config.mode = "general"
	scope := &memoryScope{registry: r, guidance: a}
	s.recordExchange(object{"type": "transcript", "final": true, "speaker": "pilot", "text": "question"}, nil, 1)
	s.recordExchange(object{"type": "transcript", "final": true, "speaker": "rio", "text": "answer"}, s.completedMemory(scope), 1)
	p := &voiceAttachment{attachment: &attachment{shared: true}, epoch: &deliveryEpoch{}}
	s.current = p
	s.generation = &generation{origin: p, epoch: p.epoch, token: 1, stop: func() {}}
	s.replaceInstructions(&instructionSet{activity: "dcs"})
	s.providerWriteFailed(providerWriteFailure{id: providerActionID{kind: providerCreate, turn: 1}, unsent: true, expiredAdmission: a})
	if s.generation != nil || !s.guidance.valid() {
		t.Fatal("stale write settled wrong generation")
	}
	if a.valid() || s.operation != op || !timer.Stop() {
		t.Error("outgoing send or timer")
	}
	s.replaceInstructions(nil)
	if !s.ensureGeneralInstructions() || !strings.Contains(s.guidance.compose("assistant", ""), "first-version") {
		t.Fatal("reloaded before new conversation")
	}
	g.Expect(src.Root, 1, "commit\n", "cat-file", "-t", next)
	restored := s.workingHistory(&voiceOperation{origin: p, sharedID: s.shared.ID()})
	if !strings.Contains(restored.text, "answer") || !strings.Contains(restored.text, "question") || a.valid() {
		t.Fatal("history or delayed write", restored.text)
	}
}

func TestInstructionsSupervisedOwner(t *testing.T) {
	g := newGitRequests(t)
	src := stationFiles(t, "station", "guide")
	gitDirectory(t, src)
	grantInstructions(t, src, "dcs", guideRef)
	pins := map[string]string{src.ID: noticePin}
	r := g.openSources(memoryConfig(t, src), pins)
	for _, refs := range [][]instructionRef{{guideRef}, nil} {
		conn := newSupervisedRelayConn(t.Context(), nil)
		id, _, revoked, _, _ := conn.ClaimCoreRelay()
		state := newCoreRelayState("fixture", nil)
		state.publish("instance", 0)
		relay := &attachedCoreRelay{state: state, binding: activityCoreBinding{revoked, id}, definition: activityDefinition{id: "dcs", refs: refs}}
		p := &voiceAttachment{conn: conn, attachment: &attachment{hello: true}, capabilityEnrollment: capabilityEnrollment{revoked: revoked}, coreRelay: relay}
		s := &voiceService{memory: r, peers: map[*voiceAttachment]struct{}{p: {}}}
		s.refreshInstructions()
		r = g.openSources(r.Path(), pins)
		if r.Sources[0].Excluded("guide.md") != (len(refs) > 0) {
			t.Fatal("wrong exclusion after supervised restart")
		}
	}
}

func TestInstructionsEmptyAdmission(t *testing.T) {
	s := &voiceService{ctx: t.Context()}
	if pins := s.memory.Snapshot(t.Context(), ""); len(pins) != 0 {
		t.Fatal("unconfigured Memory returned sources")
	}
	if !s.ensureGeneralInstructions() {
		t.Fatal("empty admission rejected")
	}
	s.memory = &memory.Registry{Registry: &sources.Registry{GeneralInstructions: []instructionRef{guideRef}}}
	s.refreshInstructions()
	if !s.ensureGeneralInstructions() || s.guidance != nil {
		t.Fatal("reloaded during conversation")
	}
	s.transitionConversation(renewConversation)
	if s.ensureGeneralInstructions() {
		t.Fatal("new conversation skipped required reference")
	}
}

// MarshalJSON runs after admission, inside the intervening tool-result write.
type revokeDuringReply struct{ set *instructionSet }

func (r revokeDuringReply) MarshalJSON() ([]byte, error) {
	r.set.retire()
	return []byte("true"), nil
}

type guideResultRoute struct{ genericInteractionRoute }

func (guideResultRoute) resultScope(calls.Call) turnResultScope               { return scopedActionResult }
func (guideResultRoute) canContinue(object, uint8) bool                       { return false }
func (guideResultRoute) prepareResult(_ calls.Call, o object) (object, error) { return o, nil }
func (guideResultRoute) claimResult() bool                                    { return true }
func (guideResultRoute) discardResultHistory(calls.Call) bool                 { return true }

func TestInstructionsResultAndSessionRetirement(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	client, remote := instructionSocket(t, ctx)
	p := &realtimeProvider{conn: client, grok: true}
	r := decisionRegistry(t, stationFiles(t, "station", "guide"))
	set := &instructionSet{activity: "dcs", text: map[string]string{"assistant": "outgoing-guide"}}
	scope := &memoryScope{registry: r, guidance: set}
	action := providerAction{providerActionID: providerActionID{kind: providerCreate, turn: 1}, dispatch: &providerDispatch{},
		route: guideResultRoute{genericInteractionRoute{ctx: ctx, revision: "registered"}}, tool: &calls.Call{}, toolResult: object{"value": revokeDuringReply{set}},
		memory: &memoryTurn{ctx: ctx, scope: scope, lookup: memory.FixtureLookup(r, 0)}}
	if err := p.writeAction(ctx, action); err != errTurnRetired {
		t.Fatal(err)
	}
	op := &voiceOperation{provider: p, writes: make(chan providerAction, 1)}
	s := &voiceService{ctx: ctx, operation: op, guidance: set}
	s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "owner"})
	s.withdrawInstructions()
	if s.operation != op || len(op.writes) != 1 {
		t.Error("missing session reset")
		client.CloseNow()
	} else if err := p.writeAction(ctx, <-op.writes); err != nil {
		t.Fatal(err)
	}
	for _, want := range []string{"outgoing-guide", ""} {
		_, data, err := remote.Read(ctx)
		var frame object
		if err != nil || json.Unmarshal(data, &frame) != nil || frame["type"] != "session.update" {
			t.Fatal(err, string(data))
		}
		text := frame["session"].(object)["instructions"].(string)
		if want == "" && text != "" || !strings.Contains(text, want) {
			t.Fatal(text)
		}
	}
}

func TestInstructionsRevisionLostDuringCleanup(t *testing.T) {
	for _, kind := range []string{"response", "clock", "rio"} {
		t.Run(kind, func(t *testing.T) { checkRevisionLostDuringCleanup(t, kind) })
	}
}

func checkRevisionLostDuringCleanup(t *testing.T, kind string) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	g := newGitRequests(t)
	src := stationFiles(t, "station", "old-guide")
	gitDirectory(t, src)
	grantInstructions(t, src, "", guideRef)
	r := g.openSources(memoryConfig(t, src), map[string]string{src.ID: noticePin})
	g.instructionGuide(src.Root, noticePin, "old-guide")
	g.Expect(src.Root, 1, "commit\n", "cat-file", "-t", noticePin)
	set, err := loadInstructions(r, ctx, "", []instructionRef{guideRef})
	if err != nil {
		t.Fatal(err)
	}
	client, remote := instructionSocket(t, ctx)
	p := &realtimeProvider{conn: client, memoryOutputs: []string{"old-output"}}
	p.memoryHistoryPending.Store(true)
	scope := &memoryScope{registry: r, guidance: set}
	a := providerAction{providerActionID: providerActionID{kind: providerCreate, turn: 1}, dispatch: &providerDispatch{}, memory: &memoryTurn{ctx: ctx, scope: scope, lookup: memory.FixtureLookup(r, 0)}}
	reply := &realtimeToolReply{callID: "test", output: object{"result": "ok"}}
	switch kind {
	case "clock":
		a.clockResult = reply
	case "rio":
		a.rioResult = reply
		a.memorySequence = 2
	}
	done := make(chan error, 1)
	go func() { done <- p.writeAction(ctx, a) }()
	_, data, err := remote.Read(ctx)
	if err != nil || !strings.Contains(string(data), "conversation.item.delete") {
		t.Fatal(err, string(data))
	}
	g.Check()
	g.Expect(src.Root, 1, "", "cat-file", "-t", noticePin).Result.ExitCode = 128
	p.dcsEditing.Load().ack <- struct{}{}
	want := error(context.Canceled)
	if kind != "response" {
		want = errTurnRetired
	}
	if err := awaitTestValue(t, ctx, done); err != want || set.valid() {
		t.Fatal("sent unavailable guide", err)
	}
	client.CloseNow()
	if _, data, err := remote.Read(ctx); err == nil {
		t.Fatal("unexpected output", string(data))
	}
}

func instructionSocket(t *testing.T, ctx context.Context) (*websocket.Conn, *websocket.Conn) {
	t.Helper()
	accepted := make(chan *websocket.Conn, 1)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			t.Error(err)
			return
		}
		accepted <- ws
	}))
	defer server.Close()
	client, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http"), nil)
	if err != nil {
		t.Fatal(err)
	}
	remote := <-accepted
	t.Cleanup(func() { client.CloseNow(); remote.CloseNow() })
	return client, remote
}
func TestInstructionsGrokContinuation(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	client, remote := instructionSocket(t, ctx)
	p := &realtimeProvider{grok: true, conn: client}
	reg := decisionRegistry(t, stationFiles(t, "station", "guide"))
	set := &instructionSet{text: map[string]string{"assistant": "only-before-revocation"}}
	scope := &memoryScope{guidance: set, registry: reg}
	action := providerAction{providerActionID: providerActionID{kind: providerCreate, turn: 1}, dispatch: &providerDispatch{},
		memory:        &memoryTurn{ctx: ctx, scope: scope, lookup: memory.FixtureLookup(reg, time.Second)},
		memoryEnabled: true, memorySequence: 2, rioResult: &realtimeToolReply{callID: "lookup", output: object{"partial": revokeDuringReply{set}}}}
	err := p.writeAction(ctx, action)
	client.CloseNow()
	var frames []string
	for {
		_, data, readErr := remote.Read(ctx)
		if readErr != nil {
			break
		}
		var frame object
		if json.Unmarshal(data, &frame) != nil {
			t.Fatal("invalid frame")
		}
		frames = append(frames, frame["type"].(string))
	}
	if err != errTurnRetired || !slices.Equal(frames, []string{"session.update"}) {
		t.Fatal(err, frames)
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
