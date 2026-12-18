package memory

import (
	"context"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"testing"
	"testing/fstest"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
	"github.com/ryumiel/kiki/kiki-rio/internal/testgit"
)

func memoryWrite(t *testing.T, path, text string) {
	t.Helper()
	if err := os.WriteFile(path, []byte(text), 0600); err != nil {
		t.Fatal(err)
	}
}

func memoryConfig(t *testing.T, sources ...*Source) string {
	t.Helper()
	name := filepath.Join(t.TempDir(), "sources.json")
	raw, err := json.Marshal(object{"sources": sources})
	if err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, name, string(raw))
	return name
}

func memoryFixture(t *testing.T, sources ...*Source) *Registry {
	t.Helper()
	r, err := loadMemory(t.Context(), memoryConfig(t, sources...))
	if err != nil {
		t.Fatal(err)
	}
	return r
}

// Bind only registration and directory identities for decisions that
// need no Git contents. Each caller supplies fresh, private roots.
func decisionRegistry(t *testing.T, entries ...*Source) *Registry {
	t.Helper()
	r, err := FixtureRegistry(memoryConfig(t, entries...), fixturePolicy)
	if err != nil {
		t.Fatal(err)
	}
	return r
}

// Each entry describes one pinned guide. Absence means that the version
// cannot be verified, including after a worker returns but before delivery.
type guideInput struct {
	revision, body string
	extra          map[string]string
}

type guideInputs map[*Source]guideInput

func (in guideInputs) Version(ctx context.Context, s *Source, rev string) (string, error) {
	g, ok := in[s]
	if !ok || ctx.Err() != nil || rev == "" || g.revision != rev {
		return "", errMemory
	}
	return g.revision, nil
}

func (in guideInputs) Paths(ctx context.Context, s *Source, rev string, limit int) ([]byte, error) {
	if _, err := in.Version(ctx, s, rev); err != nil {
		return nil, err
	}
	names := []string{"guide.md"}
	for path := range in[s].extra {
		names = append(names, path)
	}
	slices.Sort(names)
	paths := strings.Join(names, "\x00") + "\x00"
	if limit < len(paths) {
		return nil, errScanLimit
	}
	return []byte(paths), nil
}

func (in guideInputs) Document(ctx context.Context, s *Source, path, rev string, limit int) ([]byte, string, error) {
	if _, err := in.Version(ctx, s, rev); err != nil || !s.permits(path) {
		return nil, "", errMemory
	}
	g := in[s]
	body := g.body
	if path != "guide.md" {
		var ok bool
		if body, ok = g.extra[path]; !ok {
			return nil, "", errMemory
		}
	}
	if len(body) > limit {
		return nil, "", errScanLimit
	}
	return []byte(body), g.revision, nil
}

func guideLookup(t *testing.T, r *Registry, activity string, bodies ...string) (*Lookup, guideInputs) {
	t.Helper()
	if len(bodies) != len(r.Sources) {
		t.Fatal("one document per registration required")
	}
	pins := Snapshot{}
	inputs := guideInputs{}
	for i, s := range r.Sources {
		gen, ok := s.recoveryGeneration()
		if !ok {
			t.Fatal("missing generation", s.ID)
		}
		pin := Reference{source: s, branch: s.Branch, revision: "guide-" + s.ID, generation: gen}
		if s.Maintainable() {
			pin.repository = s.repositoryKey("")
		}
		pins[s] = pin
		inputs[s] = guideInput{revision: pin.revision, body: bodies[i]}
	}
	m := r.LookupAt(activity, pins)
	m.reader = inputs
	return m, inputs
}

func memoryGit(t *testing.T, root string, args ...string) string {
	t.Helper()
	return testgit.Run(t, root, args...)
}

func memoryStation(t *testing.T, id, text string) *Source {
	s := stationFiles(t, id, text)
	memoryGit(t, s.Root, "init", "-q", "-b", "main")
	memoryGit(t, s.Root, "add", "guide.md")
	memoryGit(t, s.Root, "commit", "-qm", "station")
	return s
}

// Copy only the initial Git files. Every caller gets a private checkout,
// object store and registration, even when subtests run concurrently.
func stationCopies(id, text string) func(*testing.T) *Source {
	var once sync.Once
	var files fstest.MapFS
	return func(t *testing.T) *Source {
		t.Helper()
		once.Do(func() {
			files = testgit.Snapshot(t, os.DirFS(memoryStation(t, id, text).Root))
		})
		if files == nil {
			return memoryStation(t, id, text)
		}
		root := t.TempDir()
		if err := os.CopyFS(root, files); err != nil {
			t.Fatal(err)
		}
		return &Source{SourceRef: &sources.SourceRef{ID: id, Root: root, Kind: "git", Branch: "main"}}
	}
}

func stationFiles(t *testing.T, id, text string) *Source {
	root := t.TempDir()
	memoryWrite(t, filepath.Join(root, "guide.md"), "# Station\n\n## Lobby\n"+text+"\n")
	return &Source{SourceRef: &sources.SourceRef{ID: id, Root: root, Kind: "git", Branch: "main"}}
}

func TestMemorySnapshots(t *testing.T) {
	parallelGitTest(t)
	blue := stationFiles(t, "blue", "blue bench")
	green := stationFiles(t, "green", "green clock")
	gitDirectory(t, blue)
	gitDirectory(t, green)
	b, v := strings.Repeat("a", 40), strings.Repeat("b", 40)
	bench := gitDocument{"guide.md", strings.Repeat("1", 40), "# Station\n\n## Lobby\nblue bench\n"}
	clock := gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\ngreen clock\n"}
	g := newGitRequests(t)
	r := g.openSources(memoryConfig(t, blue, green), map[string]string{"blue": b, "green": v})
	g.Expect(blue.Root, 3, "commit\n", "cat-file", "-t", b)
	g.Expect(green.Root, 2, "commit\n", "cat-file", "-t", v)
	for range 2 {
		// Direct lookup calls have no provider delivery check.
		g.enumerate(blue.Root, b, false, bench)
		g.enumerate(green.Root, v, false, clock)
		g.Repository(green.Root, 2)
		g.Expect(green.Root, 2, "commit\n", "cat-file", "-t", v)
		g.document(green.Root, v, clock)
	}
	r.Limits.Millis = 60000
	m := r.lookup("")
	ctx := t.Context()
	m.left.Calls = 3
	m.left.Output = 1024
	if out := m.Read(ctx, Query{Operation: ListSources}); len(out["sources"].([]object)) != 2 {
		t.Fatal(out)
	}
	memoryWrite(t, filepath.Join(green.Root, "guide.md"), "uncommitted")
	out := m.Read(ctx, Query{Operation: SearchDocuments, Text: "Lobby"})
	hits, _ := out["matches"].([]Hit)
	if len(hits) != 2 || hits[0].Title != "Station" || hits[1].Section != "Lobby" || hits[1].Source != "green" || hits[1].Path != "guide.md" || hits[0].Version != b || hits[1].Version != v || hits[0].Version == hits[1].Version {
		t.Fatal(out)
	}
	out = m.Read(ctx, Query{Operation: ReadMatch, Match: 2, First: 4, Last: 4})
	if out["text"] != "green clock" || m.Available() {
		t.Fatal(out)
	}
	m = r.lookup("")
	m.Read(ctx, Query{Operation: SearchDocuments, Source: "green", Text: "clock"})
	memoryWrite(t, filepath.Join(green.Root, "guide.md"), "changed again")
	if out = m.Read(ctx, Query{Operation: ReadMatch, Match: 1}); out["text"] != "green clock" {
		t.Fatal(out)
	}
	if err := os.RemoveAll(filepath.Join(green.Root, ".git")); err != nil {
		t.Fatal(err)
	}
	out = r.lookup("").Read(ctx, Query{Operation: SearchDocuments, Text: "bench"})
	hits, _ = out["matches"].([]Hit)
	if out["partial"] != true || len(hits) != 1 {
		t.Fatal(out)
	}
}

func TestMemoryBoundsAndRetirement(t *testing.T) {
	parallelGitTest(t)
	s := stationFiles(t, "blue", "blue bench")
	gitDirectory(t, s)
	g := newGitRequests(t)
	pin := strings.Repeat("a", 40)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), "# Station\n\n## Lobby\nblue bench\n"}
	r := g.openSources(memoryConfig(t, s), map[string]string{s.ID: pin})
	g.search(s.Root, pin, false, guide)
	g.Repository(s.Root, 2)
	g.Expect(s.Root, 2, "commit\n", "cat-file", "-t", pin)
	g.document(s.Root, pin, guide)
	ctx := t.Context()
	for _, limit := range []int{6, 3} {
		m, _ := guideLookup(t, r, "", "# Station\n\n## Lobby\nblue bench\n")
		if limit == 3 {
			m.left.Calls = 3
		}
		for i := 0; i < limit; i++ {
			if !m.Available() {
				t.Fatal(i)
			}
			if i == 0 {
				m.Read(ctx, Query{Operation: SearchDocuments})
			} else if m.Read(ctx, Query{Operation: ListSources})["sources"] == nil {
				t.Fatal(i)
			}
		}
		if m.Available() || m.Read(ctx, Query{Operation: ListSources})["sources"] != nil {
			t.Fatal("excess call")
		}
	}
	m, _ := guideLookup(t, r, "", "# Station\n\n## Lobby\nblue bench\n")
	m.left.Hits = 1
	if out := m.Read(ctx, Query{Operation: SearchDocuments, Text: "o"}); out["partial"] != true || len(m.hits) != 1 {
		t.Fatal(out)
	}
	m = r.lookup("")
	m.Read(ctx, Query{Operation: SearchDocuments, Text: "bench"})
	if len(m.hits) != 1 || m.hits[0].Version != pin {
		t.Fatal(m.hits)
	}
	if out := m.Read(ctx, Query{Operation: ReadMatch, Match: 1, Last: 5}); out["text"] != nil {
		t.Fatal(out)
	}
	memoryWrite(t, filepath.Join(s.Root, "guide.md"), "replaced")
	if out := m.Read(ctx, Query{Operation: ReadMatch, Match: 1}); out["text"] == nil {
		t.Fatal(out)
	}
	for _, path := range []string{"../guide.md", "/guide.md", "C:/guide.md", "test/../guide.md", ".git/guide.md"} {
		if _, _, err := r.Sources[0].workingDocument(ctx, path, 128); err == nil {
			t.Fatal(path)
		}
	}
	if err := os.Symlink(filepath.Join(s.Root, "guide.md"), filepath.Join(s.Root, "alias.md")); err == nil {
		if _, _, err := r.Sources[0].workingDocument(ctx, "alias.md", 128); err == nil {
			t.Fatal("link")
		}
	}
	outside := stationFiles(t, "outside", "hidden")
	if err := os.Link(filepath.Join(outside.Root, "guide.md"), filepath.Join(s.Root, "hard.md")); err == nil {
		if _, _, err := r.Sources[0].workingDocument(ctx, "hard.md", 128); err == nil {
			t.Fatal("hard link")
		}
	}
	memoryWrite(t, r.Path(), "{}")
	if out := m.Read(ctx, Query{Operation: ListSources}); out["sources"] != nil {
		t.Fatal(out)
	}
}

func TestMemoryPrimary(t *testing.T) {
	parallelGitTest(t)
	g := newGitRequests(t)
	p := stationFiles(t, "primary", "reserved")
	p.Kind = "primary"
	p.Branch = "main"
	gitDirectory(t, p)
	pin := strings.Repeat("a", 40)
	pins := map[string]string{p.ID: pin, "alias": pin, "nested": strings.Repeat("b", 40)}
	primary := g.openSources(memoryConfig(t, p), pins)
	g.Expect(p.Root, 1, "commit\n", "cat-file", "-t", pin)
	if primary.lookup("") == nil {
		t.Fatal("missing primary")
	}
	linked := filepath.Join(t.TempDir(), "linked")
	if err := os.Mkdir(linked, 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(linked, ".git"), "gitdir: "+filepath.ToSlash(filepath.Join(p.Root, ".git", "worktrees", "linked"))+"\n")
	nested := filepath.Join(p.Root, "notes")
	if err := os.Mkdir(nested, 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(nested, "draft.md"), "local note")
	for _, other := range []*Source{{SourceRef: &sources.SourceRef{Kind: "primary", Branch: "main", Root: linked, ID: "two"}}, {SourceRef: &sources.SourceRef{Kind: "git", Branch: "main", Root: nested, ID: p.ID}}} {
		if _, err := loadMemory(g.context(), memoryConfig(t, p, other)); err == nil {
			t.Fatal("ambiguous registration")
		}
	}
	gitDirectory(t, &Source{SourceRef: &sources.SourceRef{Root: nested}})
	for _, other := range []*Source{{SourceRef: &sources.SourceRef{Kind: "git", Branch: "main", Root: nested, ID: "nested"}}, {SourceRef: &sources.SourceRef{Kind: "git", Branch: "main", Root: p.Root, ID: "alias"}}} {
		for _, disabled := range []bool{false, true} {
			p.Disabled = disabled
			for _, sources := range [][]*Source{{p, other}, {other, p}} {
				var r *Registry
				if sources[0] == p || disabled && other.ID == "nested" {
					r = g.openSources(memoryConfig(t, sources...), pins)
				} else {
					// The reverse-order warning depends on binding, not on
					// loading a commit for each branch.
					r = memoryBindings(commandRegistration(t, memoryConfig(t, sources...)))
					for _, src := range sources {
						if !src.Disabled {
							g.Bind(src.Root, src.Branch)
						}
					}
					if err := r.bindSources(g.context(), false); err != nil {
						t.Fatal(err)
					}
				}
				if len(r.Overlaps) != 1 || r.Overlaps[0] != [2]string{sources[0].ID, sources[1].ID} {
					t.Fatalf("unexpected warning pairs %v", r.Overlaps)
				}
				if disabled && other.ID == "nested" {
					g.search(nested, pins["nested"], true, gitDocument{"draft.md", strings.Repeat("3", 40), "local note"})
					turn := primarySearch(t, r, "local note", 1)
					if turn.lookup.hits[0].Source != "nested" {
						t.Fatal("wrong registration")
					}
				}
			}
		}
	}
}

func TestMemoryPrimaryObjectStore(t *testing.T) {
	g := newGitRequests(t)
	p := stationFiles(t, "primary", "reserved")
	p.Kind = "primary"
	secondary := stationFiles(t, "secondary", "reserved")
	gitDirectory(t, p)
	gitDirectory(t, secondary)
	common := filepath.Join(secondary.Root, ".git")
	info := filepath.Join(common, "objects", "info")
	if err := os.MkdirAll(info, 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(info, "alternates"), filepath.ToSlash(filepath.Join(p.Root, ".git", "objects"))+"\n")
	g.Bind(p.Root, "main")
	g.Expect(secondary.Root, 1, common+"\n"+common+"\n", "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir")
	if _, err := loadMemory(g.context(), memoryConfig(t, p, secondary)); err == nil {
		t.Fatal("shared Primary object store admitted")
	}
}

func TestMemoryVerificationBudget(t *testing.T) {
	ref := maintenancePin(t)
	s := ref.source
	m := s.registry.LookupAt("", Snapshot{s: ref})
	hit := Hit{Match: 1, source: s, Generation: s.generation, Version: ref.revision, Path: "guide.md"}
	m.hits = []Hit{hit}
	out := object{"matches": []Hit{hit}}
	m.timeLeft = 0
	if !m.VerifyReply(t.Context(), out, nil) || out["partial"] != true || out["matches"] != nil {
		t.Fatal("verification spent beyond scan budget")
	}
}

func TestMemoryQueuedPartial(t *testing.T) {
	t.Parallel()
	blue := stationFiles(t, "blue", "blue bench")
	green := stationFiles(t, "green", "green bench")
	r := decisionRegistry(t, blue, green)
	m, inputs := guideLookup(t, r, "", "blue bench", "green bench")
	result := m.Read(t.Context(), Query{Operation: SearchDocuments, Text: "bench"})
	delete(inputs, m.sources[0])
	if !m.VerifyReply(t.Context(), result, nil) || result["partial"] != true {
		t.Fatal(result)
	}
	hits := result["matches"].([]Hit)
	if len(hits) != 1 || hits[0].Source != "green" {
		t.Fatal(hits)
	}
	if read := m.Read(t.Context(), Query{Operation: ReadMatch, Match: hits[0].Match}); read["citation"] == nil {
		t.Fatal(read)
	}
}

func TestMemoryLocalCloneObjects(t *testing.T) {
	// A local clone can hard-link immutable Git objects without borrowing
	// another checkout's refs or redirecting repository access.
	root := gitCheckoutPath(t, t.TempDir())
	pack := filepath.Join(root, "pack")
	if err := os.Mkdir(pack, 0700); err != nil {
		t.Fatal(err)
	}
	original := filepath.Join(t.TempDir(), "original.pack")
	memoryWrite(t, original, "pack")
	if err := os.Link(original, filepath.Join(pack, "local.pack")); err != nil {
		t.Fatal(err)
	}
	if !memoryObjectStore(t.Context(), root) {
		t.Fatal("rejected a local clone with hard-linked objects")
	}
}

func TestMemoryLinkedObject(t *testing.T) {
	g := newGitRequests(t)
	source := stationFiles(t, "blue", "blue bench")
	gitDirectory(t, source)
	registered := g.openSources(memoryConfig(t, source), map[string]string{source.ID: strings.Repeat("a", 40)}).Sources[0]
	// A redirected pack directory can route future writes outside the store.
	dir := filepath.Join(source.Root, ".git")
	if err := os.Symlink(t.TempDir(), filepath.Join(dir, "objects", "pack")); err != nil {
		t.Skipf("directory links unavailable: %v", err)
	}
	g.Expect(source.Root, 2, dir+"\n"+dir+"\n", "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir")
	if _, err := registered.revision(t.Context()); err == nil {
		t.Fatal("accepted linked object after registration")
	}
	if _, err := loadMemory(g.context(), memoryConfig(t, source)); err == nil {
		t.Fatal("accepted linked object on registration")
	}
}

func TestMemoryVerifiedPrefix(t *testing.T) {
	t.Parallel()
	first := stationFiles(t, "blue", "blue bench")
	r := decisionRegistry(t, first, stationFiles(t, "green", "green bench"))
	lookup, inputs := guideLookup(t, r, "", "blue bench", "green bench")
	out := lookup.Read(t.Context(), Query{Operation: SearchDocuments, Text: "bench"})
	delete(inputs, lookup.sources[1])
	ok := lookup.VerifyReply(t.Context(), out, nil)
	hits, _ := out["matches"].([]Hit)
	if !ok || out["partial"] != true || len(hits) != 1 || hits[0].Source != "blue" {
		t.Fatal(out)
	}
}

func TestMemoryAmbiguousGrant(t *testing.T) {
	source := stationFiles(t, "blue", "blue bench")
	name := memoryConfig(t, source)
	memoryWrite(t, name, fmt.Sprintf(`{"sources":[{"id":"blue","root":%q,"kind":"git","branch":"main","activity":"tour","Activity":""}]}`, source.Root))
	if _, err := readRegistrations(name); err == nil {
		t.Fatal("ambiguous Activity became General")
	}
}

func TestMemoryProposalScope(t *testing.T) {
	t.Parallel()
	blue := stationFiles(t, "blue", "blue bench")
	green := stationFiles(t, "green", "green clock")
	r := decisionRegistry(t, blue, green)
	m, _ := guideLookup(t, r, "", "blue bench", "green clock")
	ctx := t.Context()
	text, ok := m.resolveSearch(Query{Operation: SearchDocuments, Source: "green", Text: "LoBBy"})
	if !ok || text != "lobby" || len(m.visited) != 0 {
		t.Fatal("search should resolve without source access")
	}
	m, inputs := guideLookup(t, r, "", "# Station\n\n## Lobby\nblue bench\n", "# Station\n\n## Lobby\ngreen clock\n")
	result := m.Read(ctx, Query{Operation: SearchDocuments, Text: "Lobby"})
	original := inputs[m.sources[0]]
	delete(inputs, m.sources[0])
	if !m.VerifyReply(ctx, result, nil) {
		t.Fatal("unexpected withdrawal")
	}
	hits := result["matches"].([]Hit)
	if len(hits) != 1 || hits[0].Match != 2 {
		t.Fatal(result)
	}
	hit, ok := m.resolveHit(Query{Operation: ReadMatch, Match: 2})
	if !ok || hit.Source != "green" || hit != hits[0] {
		t.Fatal("read lost the verified target or range")
	}
	// An omitted match stays unavailable even if the file reverts.
	inputs[m.sources[0]] = original
	if out := m.Read(ctx, Query{Operation: ReadMatch, Match: 1}); out["error"] != "invalid" {
		t.Errorf("unavailable match accepted: %v", out)
	}
	if out := m.Read(ctx, Query{Operation: ReadMatch, Match: 2, First: 4, Last: 4}); out["text"] != "green clock" {
		t.Fatal(out)
	}
}

func TestMemoryStaleMatchRequiresNewSearch(t *testing.T) {
	for _, stage := range []string{"worker", "writer"} {
		t.Run(stage, func(t *testing.T) {
			g := newGitRequests(t)
			source := stationFiles(t, "green", "green clock")
			gitDirectory(t, source)
			root, oid := source.Root, strings.Repeat("a", 40)
			guide := gitDocument{"guide.md", strings.Repeat("1", 40), "# Station\n\n## Lobby\ngreen clock\n"}
			r := g.openSources(memoryConfig(t, source), map[string]string{source.ID: oid})
			g.Expect(root, 1, "commit\n", "cat-file", "-t", oid)
			m := r.lookup("")
			ctx := t.Context()
			unavailable := func() {
				g.Repository(root, 1)
				g.Expect(root, 1, "", "cat-file", "-t", oid).Result.ExitCode = 128
			}
			readable := func() {
				g.Repository(root, 2)
				g.Expect(root, 2, "commit\n", "cat-file", "-t", oid)
				g.document(root, oid, guide)
			}
			search := func() {
				t.Helper()
				g.enumerate(root, oid, true, guide)
				reply := m.Read(ctx, Query{Operation: SearchDocuments, Text: "clock"})
				if !m.VerifyReply(ctx, reply, nil) || len(reply["matches"].([]Hit)) != 1 {
					t.Fatal(reply)
				}
			}
			search()
			if stage == "worker" {
				unavailable()
			} else {
				readable()
			}
			out := m.Read(ctx, Query{Operation: ReadMatch, Match: 1})
			if stage == "writer" {
				unavailable()
				if !m.VerifyReply(ctx, out, nil) {
					t.Fatal("unexpected withdrawal")
				}
			}
			if out["error"] != "stale" {
				t.Fatal(out)
			}
			g.Check()
			if stale := m.Read(ctx, Query{Operation: ReadMatch, Match: 1}); stale["text"] != nil {
				t.Fatal("reused stale match")
			}
			search()
			readable()
			if current := m.Read(ctx, Query{Operation: ReadMatch, Match: 2}); current["text"] != "green clock" {
				t.Fatal(current)
			}
		})
	}
}

func TestMemoryExactSecondaryBranch(t *testing.T) {
	g := newGitRequests(t)
	src := stationFiles(t, "notes", "red bench")
	src.Branch = "Notes"
	gitDirectory(t, src)
	pin := strings.Repeat("a", 40)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	name := memoryConfig(t)
	raw, err := json.Marshal(src)
	if err != nil {
		t.Fatal(err)
	}
	g.Bind(src.Root, src.Branch)
	g.Tip(src.Root, src.Branch, pin, 1)
	sourceCommandContext(t, g.context(), name, true, "", "add", string(raw))
	r := g.openSources(name, map[string]string{src.ID: pin})
	g.search(src.Root, pin, true, guide)
	primarySearch(t, r, "bench", 1)
	// No branch resolution is permitted on the live lookup. At restart
	// observe both failure to find the name and a case-folded loose ref.
	g.search(src.Root, pin, true, guide)
	primarySearch(t, r, "bench", 1)
	for _, folded := range []bool{false, true} {
		mismatch := func() {
			g.Bind(src.Root, src.Branch)
			listing := ""
			if folded {
				listing = "refs/heads/notes " + pin + "\n"
			}
			g.Branch(src.Root, src.Branch, listing)
			req := g.Expect(src.Root, 1, "", "show-ref", "--exists", "refs/heads/Notes")
			if !folded {
				req.Result.ExitCode = 2
			}
		}
		mismatch()
		fresh, err := loadMemory(g.context(), name)
		if err != nil || fresh.Sources[0].baseline.Load() != nil {
			t.Fatal("restart adopted notes instead of Notes", err)
		}
		mismatch()
		sourceCommandContext(t, g.context(), memoryConfig(t), false, "", "add", string(raw))
		g.Check()
	}
	sourceCommandContext(t, g.context(), name, true, "", "disable", src.ID)
	g.Bind(src.Root, src.Branch)
	g.Branch(src.Root, src.Branch, "")
	g.Expect(src.Root, 1, "", "show-ref", "--exists", "refs/heads/Notes")
	sourceCommandContext(t, g.context(), name, false, "", "enable", src.ID)
}

func TestMemoryRegistrationRoots(t *testing.T) {
	t.Parallel()
	for _, kind := range []string{"primary", "git"} {
		t.Run(kind, func(t *testing.T) {
			g := newGitRequests(t)
			src := stationFiles(t, "notes", "base")
			gitDirectory(t, src)
			base := strings.Repeat("a", 40)
			src.Kind = kind
			name := memoryConfig(t)
			nested := filepath.Join(src.Root, "content")
			if err := os.Mkdir(nested, 0700); err != nil {
				t.Fatal(err)
			}
			memoryWrite(t, filepath.Join(nested, "guide.md"), "nested guide")
			empty := t.TempDir()
			common := filepath.Join(src.Root, ".git")
			// Both Manage and startup must reject a nested working directory
			// whose discovered top-level differs from the registration.
			g.Expect(nested, 2, common+"\n"+common+"\n", "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir")
			g.Expect(nested, 2, src.Root+"\n", "rev-parse", "--show-toplevel")
			g.Expect(gitCheckoutPath(t, empty), 2, "", "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir").Result.ExitCode = 128
			for _, bad := range []object{
				{"root": nested}, {"root": empty}, {"root": filepath.Join(src.Root, "guide.md")}, {"kind": "directory"}, {"prefix": ""}, {"prefix": "content"}, {"branch": ""}, {"branch": "bad..ref"},
			} {
				candidate := object{"root": src.Root, "id": src.ID, "kind": kind, "branch": "main"}
				for k, v := range bad {
					candidate[k] = v
				}
				raw, _ := json.Marshal(candidate)
				sourceCommandContext(t, g.context(), name, false, "", "add", string(raw))
				config := memoryConfig(t)
				memoryWrite(t, config, `{"sources":[`+string(raw)+`]}`)
				if _, err := loadMemory(g.context(), config); err == nil {
					t.Fatal("accepted", bad)
				}
			}
			g.Check()
			g.Bind(src.Root, "main")
			g.Tip(src.Root, "main", base, 1)
			raw, _ := json.Marshal(src)
			sourceCommandContext(t, g.context(), name, true, "", "add", string(raw))
			r := g.openSources(name, map[string]string{src.ID: base})
			g.search(src.Root, base, true, gitDocument{"content/guide.md", strings.Repeat("1", 40), "nested guide"}, gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\nbase\n"})
			turn := primarySearch(t, r, "nested guide", 1)
			if turn.lookup.hits[0].Path != "content/guide.md" {
				t.Fatal(turn.lookup.hits)
			}
		})
	}
}
