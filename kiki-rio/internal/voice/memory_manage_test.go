package voice

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"testing/synctest"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

func sourceCommand(t *testing.T, name string, ok bool, input string, args ...string) string {
	t.Helper()
	return sourceCommandContext(t, t.Context(), name, ok, input, args...)
}

func sourceCommandContext(t *testing.T, ctx context.Context, name string, ok bool, input string, args ...string) string {
	t.Helper()
	var out bytes.Buffer
	err := sources.Manage(ctx, name, args, strings.NewReader(input), &out, SourceStorage{})
	if (err == nil) != ok {
		t.Fatalf("%v: %v", args, err)
	}
	return out.String()
}

// A command's revision token comes from registration bytes. The command
// itself still binds and verifies the selected checkout through SourceStorage.
func commandRegistration(t *testing.T, name string) *sources.Registry {
	t.Helper()
	r, err := sources.Read(name)
	if err != nil {
		t.Fatal(err)
	}
	return r
}

func sourceSnapshot(t *testing.T, name string) *memoryRegistry {
	t.Helper()
	r, err := loadMemory(t.Context(), name)
	if err != nil {
		t.Fatal(err)
	}
	return r
}

func TestMemorySourceManagement(t *testing.T) {
	g := newGitRequests(t)
	a, b := stationFiles(t, "a", "first"), stationFiles(t, "b", "second")
	gitDirectory(t, a)
	gitDirectory(t, b)
	pins := map[string]string{"a": strings.Repeat("a", 40), "b": strings.Repeat("b", 40)}
	first := gitDocument{"guide.md", strings.Repeat("1", 40), "# Station\n\n## Lobby\nfirst\n"}
	second := gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\nsecond\n"}
	name := memoryConfig(t)
	add := func(src *memorySource, ok bool) {
		if ok {
			g.bind(src.Root, "main")
			g.tip(src.Root, "main", pins[src.ID], 1)
		}
		data, _ := json.Marshal(src)
		sourceCommandContext(t, g.context(), name, ok, "", "add", string(data))
	}
	add(a, true)
	add(b, true)
	old := g.openSources(name, pins)
	add(a, false)
	add(&memorySource{SourceRef: &sources.SourceRef{Root: a.Root, ID: "bad", Permission: "maybe", Kind: "git", Branch: "main"}}, false)
	if !old.current() {
		t.Fatal("failed update replaced registration")
	}
	var listing sources.Registry
	if err := json.Unmarshal([]byte(sourceCommandContext(t, g.context(), name, true, "", "list")), &listing); err != nil || len(listing.Sources) != 2 || listing.Sources[0].Permission != "read_only" {
		t.Fatal("list defaults")
	}
	g.search(a.Root, pins["a"], false, first)
	g.search(b.Root, pins["b"], false, second)
	g.repository(a.Root, 2)
	g.expect(a.Root, 2, "commit\n", "cat-file", "-t", pins["a"])
	g.document(a.Root, pins["a"], first)
	m := old.lookup("")
	reply := m.call(t.Context(), "memory_search", `{"query":"Lobby"}`)
	if len(reply["matches"].([]memoryHit)) != 2 || m.call(t.Context(), "memory_read", `{"match":1}`)["text"] == nil {
		t.Fatal("general lookup")
	}
	scope := &memoryScope{registry: old}
	sourceCommandContext(t, g.context(), name, true, "", "disable", "a")
	if scope.valid() || m.verifyReply(t.Context(), reply) || m.call(t.Context(), "memory_read", `{"match":1}`)["text"] != nil {
		t.Fatal("stale lookup")
	}
	r := g.openSources(name, pins)
	g.expect(b.Root, 1, "commit\n", "cat-file", "-t", pins["b"])
	if got := r.lookup("").sources; len(got) != 1 || got[0].ID != "b" {
		t.Fatal("disabled source visible or unrelated source lost")
	}
	sourceCommandContext(t, g.context(), name, true, "", "permission", "a", "read_write")
	disabled := commandRegistration(t, name).Sources[0]
	if !disabled.Disabled || disabled.Writable(false) {
		t.Fatal("permission enabled a disabled source")
	}
	memoryWrite(t, filepath.Join(a.Root, "guide.md"), "replacement")
	pins["a"] = strings.Repeat("c", 40)
	g.bind(a.Root, "main")
	g.tip(a.Root, "main", pins["a"], 1)
	sourceCommandContext(t, g.context(), name, true, "", "enable", "a")
	r = g.openSources(name, pins)
	g.search(a.Root, pins["a"], true, gitDocument{"guide.md", strings.Repeat("3", 40), "replacement"})
	g.search(b.Root, pins["b"], false, second)
	enabled := r.lookup("")
	found := enabled.call(t.Context(), "memory_search", `{"query":"replacement"}`)
	if !r.Sources[0].writable(false) || !enabled.verifyReply(t.Context(), found) || len(enabled.hits) != 1 || enabled.hits[0].source != r.Sources[0] {
		t.Fatal("re-enable")
	}
	g.expect(a.Root, 1, "commit\n", "cat-file", "-t", pins["a"])
	g.search(b.Root, pins["b"], false, second)
	m = r.lookup("")
	reply = m.call(t.Context(), "memory_search", `{"source":"b","query":"second"}`)
	if len(m.hits) != 1 || m.hits[0].source != r.Sources[1] {
		t.Fatal(reply)
	}
	sourceCommandContext(t, g.context(), name, true, "", "remove", "b")
	add(b, true)
	if m.verifyReply(t.Context(), reply) || (&memoryScope{registry: r}).valid() || g.openSources(name, pins).Sources[1].generation == r.Sources[1].generation {
		t.Fatal("reused ID")
	}
	if body, err := os.ReadFile(filepath.Join(b.Root, "guide.md")); err != nil || string(body) != second.text {
		t.Fatal("registration touched repository")
	}
}

// Only supply the Git observations. Registration, access checks, working
// file reads, protection checks and replacement use the actual filesystem.
func (g *gitRequests) openSources(name string, pins map[string]string) *memoryRegistry {
	g.t.Helper()
	for _, src := range commandRegistration(g.t, name).Sources {
		if !src.Disabled {
			oid, ok := pins[src.ID]
			if !ok {
				g.t.Fatal("unexpected active registration", src.ID)
			}
			root := gitCheckoutPath(g.t, src.Root)
			g.bind(root, src.Branch)
			g.tip(root, src.Branch, oid, 1)
		}
	}
	r, err := loadMemory(g.context(), name)
	if err != nil {
		g.t.Fatal(err)
	}
	g.check()
	return r
}

func (g *gitRequests) editChecks(root, pin string, n int) {
	g.bind(root, "main")
	g.workingChecks(root, pin, n)
}

func (g *gitRequests) workingChecks(root, pin string, n int) {
	if n != 0 {
		g.repository(root, n)
		g.tip(root, "main", pin, n)
		g.expect(root, n, "refs/heads/main\n", "symbolic-ref", "--quiet", "--no-recurse", "HEAD")
	}
}

func TestMemoryExplicitChanges(t *testing.T) {
	g := newGitRequests(t)
	a, b := stationFiles(t, "a", "first"), stationFiles(t, "b", "second")
	gitDirectory(t, a)
	gitDirectory(t, b)
	pin := strings.Repeat("b", 40)
	a.Permission = "read_write"
	name := memoryConfig(t, a, b)
	g.bind(b.Root, "main")
	sourceCommandContext(t, g.context(), name, false, "text", "create", "b", commandRegistration(t, name).Revision, "new.md", "new")
	sourceCommandContext(t, g.context(), name, true, "", "permission", "b", "read_write")
	r := g.openSources(name, map[string]string{a.ID: strings.Repeat("a", 40), b.ID: pin})
	for _, src := range r.Sources {
		if !src.writable(false) || src.writable(true) {
			t.Fatal("secondary policy")
		}
	}
	change := func(checks int, ok bool, op, path, old, text string) {
		expected := fmt.Sprintf("%x", sha256.Sum256([]byte(old)))
		if op == "create" {
			expected = "new"
		}
		g.editChecks(b.Root, pin, checks)
		sourceCommandContext(t, g.context(), name, ok, text, op, "b", r.Revision, path, expected)
		g.check()
	}
	change(0, false, "create", "../bad.md", "", "attempt")
	change(4, true, "create", "new.md", "", "first")
	change(1, false, "create", "new.md", "", "retry")
	change(1, false, "edit", "new.md", "wrong", "lost")
	change(4, true, "edit", "new.md", "first", "next")
	change(1, false, "edit", "new.md", "first", "retry")
	change(3, true, "delete", "new.md", "next", "")
	change(1, false, "delete", "new.md", "next", "")
	if _, err := os.Stat(filepath.Join(b.Root, "new.md")); !os.IsNotExist(err) {
		t.Fatal("delete")
	}
	change(4, true, "create", "keep.md", "", "keep")
	sourceCommandContext(t, g.context(), name, true, "", "remove", "b")
	if data, err := os.ReadFile(filepath.Join(b.Root, "keep.md")); err != nil || string(data) != "keep" {
		t.Fatal("remove deleted content")
	}
}

type beforeRead func()

func (f beforeRead) Read([]byte) (int, error) { f(); return 0, io.EOF }

// Supply the two on-disk pointers that checkoutIdentity actually reads.
// LinkedRepository separately verifies discovery by Git itself.
func linkedPointer(t *testing.T, root, common string) {
	t.Helper()
	admin := filepath.Join(common, "worktrees", "other")
	if err := os.MkdirAll(admin, 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(admin, "commondir"), "../..\n")
	memoryWrite(t, filepath.Join(root, ".git"), "gitdir: "+filepath.ToSlash(admin)+"\n")
	dir, store := checkoutIdentity(root)
	want, err := os.Stat(common)
	if err != nil || dir == nil || store == nil || os.SameFile(dir, store) || !os.SameFile(store, want) {
		t.Fatal("invalid worktree pointers", err)
	}
}

func TestMemoryPendingIndependentEdit(t *testing.T) {
	t.Parallel()
	for _, kind := range []string{"symlink", "worktree"} {
		for _, first := range []bool{false, true} {
			t.Run(fmt.Sprintf("%s/primaryFirst=%t", kind, first), func(t *testing.T) {
				g := newGitRequests(t)
				a := stationFiles(t, "notes", "original")
				gitDirectory(t, a)
				a.Kind, a.Permission = "git", "read_write"
				head := strings.Repeat("a", 40)
				g.editChecks(a.Root, head, 2)
				p := &memorySource{SourceRef: &sources.SourceRef{ID: "away", Kind: "primary", Branch: "main", Root: filepath.Join(t.TempDir(), "away"), Disabled: true}}
				entries := []*memorySource{a, p}
				if first {
					entries[0], entries[1] = p, a
				}
				name := memoryConfig(t, entries...)
				rev := commandRegistration(t, name).Revision
				path := filepath.Join(a.Root, "guide.md")
				before, err := os.ReadFile(path)
				if err != nil {
					t.Fatal(err)
				}
				args := []string{"edit", a.ID, rev, "guide.md", fmt.Sprintf("%x", sha256.Sum256(before))}
				changed := false
				in := beforeRead(func() {
					if kind == "symlink" {
						if err := os.Symlink(a.Root, p.Root); err != nil {
							t.Skipf("directory symlink unavailable: %v", err)
						}
					} else {
						if err := os.Mkdir(p.Root, 0700); err != nil {
							t.Fatal(err)
						}
						linkedPointer(t, p.Root, filepath.Join(a.Root, ".git"))
					}
					g.workingChecks(a.Root, head, 2)
					changed = true
				})
				if err := sources.Manage(g.context(), name, args, io.MultiReader(in, strings.NewReader("allowed")), io.Discard, SourceStorage{}); err != nil || !changed {
					t.Fatalf("independent edit blocked: %v", err)
				}
				g.editChecks(a.Root, head, 1)
				sourceCommandContext(t, g.context(), name, false, "stale retry", args...)
				if after, err := os.ReadFile(path); err != nil || string(after) != "allowed" {
					t.Fatal("unexpected working file or HEAD")
				}
				r := g.openSources(name, map[string]string{a.ID: head})
				g.expect(a.Root, 1, "commit\n", "cat-file", "-t", head)
				if got := r.lookup("").sources; len(got) != 1 || got[0].ID != a.ID {
					t.Fatal("returning disabled path changed eligibility")
				}
			})
		}
	}
}

func TestMemoryPendingPolicy(t *testing.T) {
	g := newGitRequests(t)
	for _, args := range [][]string{{"disable", "a"}, {"permission", "a", "read_only"}, {"remove", "a"}} {
		a := stationFiles(t, "a", "first")
		gitDirectory(t, a)
		g.editChecks(a.Root, strings.Repeat("a", 40), 2)
		a.Permission = "read_write"
		name := memoryConfig(t, a)
		pending := commandRegistration(t, name)
		in := beforeRead(func() { sourceCommandContext(t, g.context(), name, true, "", args...) })
		if err := sources.Manage(g.context(), name, []string{"create", "a", pending.Revision, "new.md", "new"}, in, io.Discard, SourceStorage{}); err == nil {
			t.Fatal("stale create")
		}
		if _, err := os.Stat(filepath.Join(a.Root, "new.md")); !os.IsNotExist(err) {
			t.Fatal("created file")
		}
		if err := pending.Commit(t.Context(), func() error { t.Fatal("stale commit"); return nil }); err == nil {
			t.Fatal("stale policy")
		}
		sourceCommandContext(t, g.context(), name, false, "retry", "create", "a", pending.Revision, "new.md", "new")
	}
}

func TestMemoryMovedWorktreeEdit(t *testing.T) {
	g := newGitRequests(t)
	pin := strings.Repeat("a", 40)
	root := t.TempDir()
	linked, moved := filepath.Join(root, "linked"), filepath.Join(root, "moved")
	a := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: linked, Permission: "read_write"}}
	gitDirectory(t, a)
	linked = a.Root
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), "# Station\n\n## Lobby\noriginal\n"}
	memoryWrite(t, filepath.Join(linked, guide.path), guide.text)
	name := memoryConfig(t, a)
	r := g.openSources(name, map[string]string{a.ID: pin})
	g.search(linked, pin, false, guide)
	m := r.lookup("")
	reply := m.call(t.Context(), "memory_search", `{"query":"original"}`)
	if len(reply["matches"].([]memoryHit)) != 1 {
		t.Fatal("missing original result")
	}
	if err := os.Rename(linked, moved); err != nil {
		t.Fatal(err)
	}
	if m.call(t.Context(), "memory_read", `{"match":1}`)["text"] != nil {
		t.Fatal("stale worktree result")
	}
	sourceCommandContext(t, g.context(), name, false, "stale", "create", a.ID, r.Revision, "new.md", "new")
	if _, err := os.Stat(filepath.Join(moved, "new.md")); !os.IsNotExist(err) {
		t.Fatal("followed moved worktree")
	}
	sourceCommandContext(t, g.context(), name, true, "", "remove", a.ID)
	g.check()
	a.Root = moved
	checkout := gitCheckoutPath(t, moved)
	g.bind(checkout, "main")
	g.tip(checkout, "main", pin, 1)
	data, _ := json.Marshal(a)
	sourceCommandContext(t, g.context(), name, true, "", "add", string(data))
	g.editChecks(checkout, pin, 4)
	sourceCommandContext(t, g.context(), name, true, "fresh", "create", a.ID, commandRegistration(t, name).Revision, "new.md", "new")
	if data, err := os.ReadFile(filepath.Join(moved, "new.md")); err != nil || string(data) != "fresh" {
		t.Fatal("lost fresh write", err)
	}
}

func TestMemorySelectedAliasMoved(t *testing.T) {
	g := newGitRequests(t)
	pin := strings.Repeat("a", 40)
	a, b := stationFiles(t, "notes", "previous"), stationFiles(t, "other", "replacement")
	gitDirectory(t, a)
	gitDirectory(t, b)
	link := filepath.Join(t.TempDir(), "current")
	if err := os.Symlink(a.Root, link); err != nil {
		t.Skipf("directory symlink unavailable: %v", err)
	}
	name := memoryConfig(t, &memorySource{SourceRef: &sources.SourceRef{ID: a.ID, Kind: "git", Branch: "main", Root: link, Permission: "read_write"}})
	g.bind(a.Root, "main")
	g.tip(a.Root, "main", pin, 1)
	r, err := loadMemory(g.context(), name)
	if err != nil {
		t.Fatal(err)
	}
	g.search(a.Root, pin, false, gitDocument{"guide.md", strings.Repeat("1", 40), "# Station\n\n## Lobby\nprevious\n"})
	m := r.lookup("")
	reply := m.call(t.Context(), "memory_search", `{"query":"previous"}`)
	if len(reply["matches"].([]memoryHit)) != 1 {
		t.Fatal("missing original result")
	}
	moved := false
	in := beforeRead(func() {
		if err := os.Remove(link); err != nil {
			t.Fatal(err)
		}
		if err := os.Symlink(b.Root, link); err != nil {
			t.Fatal(err)
		}
		moved = true
	})
	args := []string{"create", a.ID, r.Revision, "new.md", "new"}
	g.editChecks(a.Root, pin, 2)
	if err := sources.Manage(g.context(), name, args, in, io.Discard, SourceStorage{}); err == nil || !moved {
		t.Fatal("expected a stale write after the selected alias moved")
	}
	if m.call(t.Context(), "memory_read", `{"match":1}`)["text"] != nil {
		t.Fatal("served old alias result")
	}
	for _, src := range []*memorySource{a, b} {
		if _, err := os.Stat(filepath.Join(src.Root, "new.md")); !os.IsNotExist(err) {
			t.Fatal("wrote through a stale alias")
		}
	}
}

func TestMemoryRegistryReload(t *testing.T) {
	g := newGitRequests(t)
	a, b := stationFiles(t, "a", "first"), stationFiles(t, "b", "second")
	a.Activity = "tour"
	gitDirectory(t, a)
	gitDirectory(t, b)
	pins := map[string]string{"a": strings.Repeat("a", 40), "b": strings.Repeat("b", 40)}
	name := memoryConfig(t, a, b)
	r := g.openSources(name, pins)
	g.expect(a.Root, 1, "commit\n", "cat-file", "-t", pins[a.ID])
	g.expect(b.Root, 4, "commit\n", "cat-file", "-t", pins[b.ID])
	ctx, cancel := context.WithCancel(g.context())
	s := &voiceService{config: serviceConfig{mode: "general"}, ctx: ctx, events: make(chan any), memory: r}
	ticks := make(chan time.Time)
	done := make(chan struct{})
	go func() { defer close(done); s.watchMemoryTicks(r, ticks) }()
	defer func() { cancel(); <-done }()
	for _, id := range []string{"", "tour", "other", ""} {
		s.activities.selection.ID = id
		turn := s.admitMemory(&inputLease{})
		if id == "other" && turn != nil || id == "tour" && (turn == nil || turn.lookup.sources[0].ID != "a") || id == "" && (turn == nil || turn.lookup.sources[0].ID != "b") {
			t.Fatal("scope widened", id)
		}
		s.expireMemoryActivity()
	}
	if !r.current() {
		t.Fatal("activity mutated registration")
	}
	g.check()
	g.bind(b.Root, "main")
	g.expect(b.Root, 2, "commit\n", "cat-file", "-t", pins[b.ID])
	sourceCommandContext(t, g.context(), name, true, "", "disable", "a")
	ticks <- time.Time{}
	event := <-s.events
	current := event.(*memoryRegistry)
	if !current.current() || current.lookup("tour") != nil || current.lookup("") == nil {
		t.Fatal("reload")
	}

}
func TestMemoryPrimaryPolicy(t *testing.T) {
	g := newGitRequests(t)
	pin := strings.Repeat("a", 40)
	a := stationFiles(t, "p", "primary")
	gitDirectory(t, a)
	a.Kind = "primary"
	a.Permission = "read_write"
	a.Branch = ""
	if _, err := loadMemory(g.context(), memoryConfig(t, a)); err == nil {
		t.Fatal("implicit HEAD")
	}
	a.Branch = "main"
	name := memoryConfig(t, a)
	for _, args := range [][]string{{"disable", "p"}, {"permission", "p", "read_only"}} {
		r := g.openSources(name, map[string]string{a.ID: pin})
		if !r.Sources[0].writable(true) {
			t.Fatal("missing Primary eligibility")
		}
		g.bind(a.Root, "main")
		sourceCommandContext(t, g.context(), name, false, "attempt", "create", "p", r.Revision, "new.md", "new")
		sourceCommandContext(t, g.context(), name, true, "", args...)
		if r.Sources[0].writable(true) || g.openSources(name, map[string]string{a.ID: pin}).Sources[0].writable(true) {
			t.Fatal("stale Primary authority")
		}
		if err := r.Commit(t.Context(), func() error { t.Fatal("pending Primary publication"); return nil }); err == nil {
			t.Fatal("revoked Primary")
		}
		g.bind(a.Root, "main")
		g.tip(a.Root, "main", pin, 1)
		sourceCommandContext(t, g.context(), name, true, "", "enable", "p")
	}
}
func TestMemoryGitWorkingChange(t *testing.T) {
	g := newGitRequests(t)
	a := stationFiles(t, "guide", "initial")
	gitDirectory(t, a)
	a.Permission = "read_write"
	name := memoryConfig(t, a)
	g.editChecks(a.Root, strings.Repeat("a", 40), 4)
	sourceCommandContext(t, g.context(), name, true, "more", "create", "guide", commandRegistration(t, name).Revision, "next.md", "new")
	g.check()
	// No staging or publication command is allowed. Compare the whole worktree
	// as well, so stray files and changes to the existing guide are visible.
	files, err := os.ReadDir(a.Root)
	if err != nil || len(files) != 3 || files[0].Name() != ".git" {
		t.Fatal(files, err)
	}
	for path, want := range map[string]string{"guide.md": "# Station\n\n## Lobby\ninitial\n", "next.md": "more"} {
		if raw, err := os.ReadFile(filepath.Join(a.Root, path)); err != nil || string(raw) != want {
			t.Fatal(path, string(raw), err)
		}
	}
}

func TestMemoryOfflineRecovery(t *testing.T) {
	g := newGitRequests(t)
	pin := strings.Repeat("a", 40)
	a, b := stationFiles(t, "a", "first"), stationFiles(t, "b", "second")
	gitDirectory(t, a)
	gitDirectory(t, b)
	name := memoryConfig(t, a, b)
	if err := os.Rename(a.Root, filepath.Join(t.TempDir(), "offline")); err != nil {
		t.Fatal(err)
	}
	var listing sources.Registry
	if err := json.Unmarshal([]byte(sourceCommandContext(t, g.context(), name, true, "", "list")), &listing); err != nil || len(listing.Sources) != 2 {
		t.Fatal("missing registration")
	}
	sourceCommandContext(t, g.context(), name, true, "", "disable", "a")
	r := g.openSources(name, map[string]string{b.ID: pin})
	g.expect(b.Root, 2, "commit\n", "cat-file", "-t", pin)
	if !r.Sources[0].Disabled || len(r.lookup("").sources) != 1 || r.lookup("").sources[0].ID != "b" {
		t.Fatal("offline registration affected other source")
	}
	nested := filepath.Join(a.Root, "new")
	if err := os.MkdirAll(nested, 0700); err != nil {
		t.Fatal(err)
	}
	data, _ := json.Marshal(memorySource{SourceRef: &sources.SourceRef{ID: "nested", Root: nested, Kind: "git", Branch: "main"}})
	g.expect(nested, 1, "", "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir").result.exitCode = 128
	sourceCommandContext(t, g.context(), name, false, "", "add", string(data))
	r = g.openSources(name, map[string]string{b.ID: pin})
	if err := os.Remove(nested); err != nil {
		t.Fatal(err)
	}
	if err := os.Remove(a.Root); err != nil {
		t.Fatal(err)
	}
	sourceCommandContext(t, g.context(), name, false, "", "enable", "a")
	if !r.current() {
		t.Fatal("published invalid enable")
	}
	sourceCommandContext(t, g.context(), name, true, "", "remove", "a")
	if remaining := commandRegistration(t, name).Sources; len(remaining) != 1 || remaining[0].ID != "b" {
		t.Fatal("remove")
	}
	data, _ = json.Marshal(a)
	sourceCommandContext(t, g.context(), name, false, "", "add", string(data))
}

type unexpectedEdit struct {
	sources.Storage
	t *testing.T
}

func (s unexpectedEdit) Edit(context.Context, *sources.Registry, int, string, string, string, io.Reader) error {
	s.t.Fatal("stale revision reached storage")
	return nil
}

func TestMemoryExactWriteToken(t *testing.T) {
	a, b := stationFiles(t, "notes", "first"), stationFiles(t, "notes", "second")
	a.Permission = "read_write"
	b.Permission = "read_write"
	for _, rev := range []string{"", "copied"} {
		name := memoryConfig(t)
		install := func(src *memorySource) {
			raw, _ := json.Marshal(object{"sources": []*memorySource{src}, "revision": rev})
			memoryWrite(t, name, string(raw))
		}
		install(a)
		var listing sources.Registry
		if err := json.Unmarshal([]byte(sourceCommand(t, name, true, "", "list")), &listing); err != nil {
			t.Fatal(err)
		}
		install(b)
		args := []string{"create", "notes", listing.Revision, "new.md", "new"}
		if err := sources.Manage(t.Context(), name, args, strings.NewReader("text"), io.Discard, unexpectedEdit{t: t}); err == nil {
			t.Fatal("accepted stale revision")
		}
		if _, err := os.Stat(filepath.Join(b.Root, "new.md")); !os.IsNotExist(err) {
			t.Fatal("stale create")
		}
	}
}

func TestMemoryLockedPolicyBytes(t *testing.T) {
	a := stationFiles(t, "notes", "first")
	a.Permission = "read_write"
	name := memoryConfig(t, a)
	old, err := readRegistrations(name)
	if err != nil {
		t.Fatal(err)
	}
	raw, err := os.ReadFile(name)
	if err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, name, strings.Replace(string(raw), "notes", "other", 1))
	if err := os.Chtimes(name, old.File().ModTime(), old.File().ModTime()); err != nil {
		t.Fatal(err)
	}
	if err := old.Commit(t.Context(), func() error { t.Fatal("published from different bytes"); return nil }); err == nil {
		t.Fatal("expected rejection")
	}
}

func TestMemoryEditPermissions(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("POSIX permission bits")
	}
	g := newGitRequests(t)
	a := stationFiles(t, "notes", "first")
	gitDirectory(t, a)
	pin := strings.Repeat("a", 40)
	a.Permission = "read_write"
	name := memoryConfig(t, a)
	rev := commandRegistration(t, name).Revision
	path := filepath.Join(a.Root, "guide.md")
	for _, mode := range []os.FileMode{0644, 0755} {
		if err := os.Chmod(path, mode); err != nil {
			t.Fatal(err)
		}
		raw, err := os.ReadFile(path)
		if err != nil {
			t.Fatal(err)
		}
		g.editChecks(a.Root, pin, 4)
		sourceCommandContext(t, g.context(), name, true, "edited", "edit", "notes", rev, "guide.md", fmt.Sprintf("%x", sha256.Sum256(raw)))
		g.check()
		if info, err := os.Stat(path); err != nil || info.Mode().Perm() != mode {
			t.Fatalf("lost %o", mode)
		}
	}
}
func checkSourceWarning(t *testing.T, warning, a, b string) {
	t.Helper()
	if strings.Count(warning, "warning:") != 1 || !strings.Contains(warning, a) || !strings.Contains(warning, b) {
		t.Fatalf("expected one overlap warning for %s and %s, got %q", a, b, warning)
	}
}

func TestMemoryIndependentSourceCommands(t *testing.T) {
	t.Parallel()
	for _, first := range []bool{false, true} {
		g := newGitRequests(t)
		a := stationFiles(t, "first", "original")
		gitDirectory(t, a)
		root := a.Root
		pin := strings.Repeat("a", 40)
		guide := gitDocument{"guide.md", strings.Repeat("1", 40), "# Station\n\n## Lobby\noriginal\n"}
		b := &memorySource{SourceRef: &sources.SourceRef{ID: "second", Root: a.Root, Kind: "git", Branch: "main", Permission: "read_write"}}
		pair := []*memorySource{a, b}
		if first {
			pair[0], pair[1] = b, a
		}
		name := memoryConfig(t, pair[0])
		raw, _ := json.Marshal(pair[1])
		g.bind(root, "main")
		g.tip(root, "main", pin, 1)
		checkSourceWarning(t, sourceCommandContext(t, g.context(), name, true, "", "add", string(raw)), a.ID, b.ID)
		sourceCommandContext(t, g.context(), name, false, "", "add", string(raw))
		r := g.openSources(name, map[string]string{a.ID: pin, b.ID: pin})
		g.bind(root, "main")
		sourceCommandContext(t, g.context(), name, false, "denied", "create", a.ID, r.Revision, "denied.md", "new")
		g.search(root, pin, false, guide)
		g.search(root, pin, false, guide)
		m := r.lookup("")
		reply := m.call(t.Context(), "memory_search", `{"query":"original"}`)
		hits := reply["matches"].([]memoryHit)
		if len(hits) != 2 {
			t.Fatal("missing independently granted results")
		}
		sourceCommandContext(t, g.context(), name, true, "", "disable", a.ID)
		if m.verifyReply(t.Context(), reply) || (&memoryScope{registry: r}).valid() || m.call(t.Context(), "memory_read", `{"match":1}`)["text"] != nil {
			t.Fatal("reused stale result")
		}
		r = g.openSources(name, map[string]string{b.ID: pin})
		g.expect(root, 1, "commit\n", "cat-file", "-t", pin)
		if got := r.lookup("").sources; len(got) != 1 || got[0].ID != b.ID {
			t.Fatal("wrong source")
		}
		path := filepath.Join(a.Root, "guide.md")
		memoryWrite(t, path, "external")
		g.search(root, pin, false, guide)
		m = r.lookup("")
		fresh := m.call(t.Context(), "memory_search", `{"query":"original"}`)["matches"].([]memoryHit)
		if len(fresh) != 1 || fresh[0].source.ID != b.ID {
			t.Fatal("pinned content or attribution lost")
		}
		hash := fmt.Sprintf("%x", sha256.Sum256([]byte("external")))
		g.editChecks(root, pin, 4)
		sourceCommandContext(t, g.context(), name, true, "updated", "edit", b.ID, r.Revision, "guide.md", hash)
		sourceCommandContext(t, g.context(), name, true, "", "remove", a.ID)
		if data, err := os.ReadFile(path); err != nil || string(data) != "updated" {
			t.Fatal("registration removal changed content")
		}
	}
}

func TestMemoryAddWarningScope(t *testing.T) {
	g := newGitRequests(t)
	a := stationFiles(t, "original", "text")
	other := stationFiles(t, "unrelated", "other")
	gitDirectory(t, a)
	gitDirectory(t, other)
	g.bind(other.Root, "main")
	g.tip(other.Root, "main", strings.Repeat("a", 40), 1)
	g.bind(a.Root, "main")
	g.tip(a.Root, "main", strings.Repeat("b", 40), 1)
	name := memoryConfig(t, a, &memorySource{SourceRef: &sources.SourceRef{ID: "existing", Root: a.Root, Kind: "git", Branch: "main"}})
	raw, _ := json.Marshal(other)
	if out := sourceCommandContext(t, g.context(), name, true, "", "add", string(raw)); out != "" {
		t.Fatalf("unrelated warning: %q", out)
	}
	raw, _ = json.Marshal(memorySource{SourceRef: &sources.SourceRef{ID: "third", Kind: "git", Branch: "main", Root: a.Root, Disabled: true}})
	out := sourceCommandContext(t, g.context(), name, true, "", "add", string(raw))
	if strings.Count(out, "warning:") != 1 || !strings.Contains(out, "third") || strings.Contains(out, a.Root) {
		t.Fatalf("expected one warning without paths: %q", out)
	}
	if added := commandRegistration(t, name).Sources[3]; !added.Disabled || added.ID != "third" {
		t.Fatal("warning enabled source")
	}
}

func TestMemoryLinkedRepository(t *testing.T) {
	parallelGitTest(t)
	p := primaryFixture(t)
	linked := filepath.Join(t.TempDir(), "linked")
	memoryGit(t, p.Root, "worktree", "add", "--detach", linked)
	nested := filepath.Join(linked, "notes")
	if err := os.Mkdir(nested, 0700); err != nil {
		t.Fatal(err)
	}
	// Git discovers the parent worktree even when -C names a nested folder.
	for _, root := range []string{linked, nested} {
		src := &memorySource{SourceRef: &sources.SourceRef{Root: root}}
		if _, err := src.repository(t.Context()); err != errLinkedMemory {
			t.Fatal(root, err)
		}
	}
}

func TestMemoryLinkedRegistration(t *testing.T) {
	p := stationFiles(t, "personal", "red bench")
	p.Kind = "primary"
	gitDirectory(t, p)
	healthy := stationFiles(t, "clone", "red bench")
	gitDirectory(t, healthy)
	clone := healthy.Root
	cloneTip := strings.Repeat("a", 40)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	linked := filepath.Join(t.TempDir(), "linked")
	nested := filepath.Join(linked, "notes")
	if err := os.MkdirAll(nested, 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(nested, "profile.md"), "Private note")
	for _, bad := range []*memorySource{
		{SourceRef: &sources.SourceRef{ID: "unsupported", Kind: "primary", Root: linked, Branch: "main"}},
		{SourceRef: &sources.SourceRef{ID: "unsupported", Kind: "git", Branch: "main", Root: linked}},
		{SourceRef: &sources.SourceRef{ID: "unsupported", Kind: "git", Branch: "main", Root: nested}},
	} {
		t.Run(bad.Kind+"-"+filepath.Base(bad.Root), func(t *testing.T) {
			g := newGitRequests(t)
			ctx := g.context()
			root, err := filepath.EvalSymlinks(bad.Root)
			if err != nil {
				t.Fatal(err)
			}
			common := filepath.Join(p.Root, ".git")
			reject := func() {
				g.expect(root, 1, filepath.Join(common, "worktrees", "linked")+"\n"+common+"\n", "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir")
			}
			bind := func(path string) {
				g.bind(path, "main")
				g.tip(path, "main", cloneTip, 1)
			}
			reject()
			bad.Permission = "read_write"
			name := memoryConfig(t, healthy)
			original, err := os.ReadFile(name)
			if err != nil {
				t.Fatal(err)
			}
			raw, _ := json.Marshal(bad)
			if err := sources.Manage(ctx, name, []string{"add", string(raw)}, nil, io.Discard, SourceStorage{}); err != errLinkedMemory {
				t.Fatal(err)
			}
			if after, err := os.ReadFile(name); err != nil || !bytes.Equal(after, original) {
				t.Fatal("rejected add changed configuration")
			}
			kept := commandRegistration(t, name).Sources
			if len(kept) != 1 || kept[0].ID != healthy.ID || kept[0].Root != clone || kept[0].Permission != healthy.Permission || !kept[0].Active() || kept[0].Writable(false) {
				t.Fatal("added unsupported source")
			}
			name = memoryConfig(t, healthy, bad)
			before, err := os.ReadFile(name)
			if err != nil {
				t.Fatal(err)
			}
			for idx, load := range []func(context.Context, string) (*memoryRegistry, error){loadMemory, func(ctx context.Context, name string) (*memoryRegistry, error) { return reloadMemory(ctx, name, nil) }} {
				bind(clone)
				reject()
				r, err := load(ctx, name)
				if err != nil {
					t.Fatal(err)
				}
				s := r.Sources[1]
				if !s.unavailable || s.readable() || s.writable(false) || s.maintainable() {
					t.Fatal("unsupported grant")
				}
				// Opening the clone exercises real lookup. Reload must keep the
				// same verified registration and reject the unsupported grant.
				if idx == 0 {
					g.search(clone, cloneTip, true, guide)
					if hit := primarySearch(t, r, "bench", 1).lookup.hits[0]; hit.source != r.Sources[0] || hit.Version != cloneTip {
						t.Fatal(hit)
					}
				} else {
					g.expect(clone, 1, "commit\n", "cat-file", "-t", cloneTip)
					m := r.lookup("")
					good := r.Sources[0]
					if len(m.sources) != 1 || m.sources[0] != good || m.refs[good].revision != cloneTip || !m.incomplete {
						t.Fatal("healthy clone or incomplete coverage lost")
					}
					m.reader = guideInputs{good: {revision: cloneTip, body: "red bench"}}
					if hit := checkedSearch(t, m, "bench", 1).lookup.hits[0]; hit.source != good || hit.Version != cloneTip || !m.editBlocked {
						t.Fatal(hit)
					}
				}
				reject()
				sourceCommandContext(t, ctx, name, false, "new", "create", bad.ID, r.Revision, "new.md", "new")
			}
			if after, err := os.ReadFile(name); err != nil || !bytes.Equal(before, after) {
				t.Fatal("changed configuration")
			}
			sourceCommandContext(t, ctx, name, true, "", "disable", bad.ID)
			reject()
			sourceCommandContext(t, ctx, name, false, "", "enable", bad.ID)
			sourceCommandContext(t, ctx, name, true, "", "remove", bad.ID)
			if got, err := os.ReadFile(filepath.Join(nested, "profile.md")); err != nil || string(got) != "Private note" {
				t.Fatal("changed files")
			}
			g.check()
			bind(p.Root)
			main, _ := json.Marshal(p)
			sourceCommandContext(t, ctx, name, true, "", "add", string(main))
			bind(clone)
			bind(p.Root)
			reopened, err := loadMemory(ctx, name)
			if err != nil {
				t.Fatal(err)
			}
			g.search(clone, cloneTip, true, guide)
			g.search(p.Root, cloneTip, true, guide)
			hits := primarySearch(t, reopened, "bench", 2).lookup.hits
			seen := map[string]bool{}
			for _, h := range hits {
				if h.source == nil || h.Source != h.source.ID || h.Version != cloneTip || h.Path != "guide.md" {
					t.Fatal(h)
				}
				seen[h.Source] = true
			}
			if !seen[healthy.ID] || !seen[p.ID] {
				t.Fatal("missing clone or Primary after re-add", hits)
			}
		})
	}
}

func TestMemoryCaseSensitiveRoots(t *testing.T) {
	parent := t.TempDir()
	a, b := filepath.Join(parent, "Notes"), filepath.Join(parent, "notes")
	if err := os.Mkdir(a, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(b, 0700); os.IsExist(err) {
		t.Skip("case insensitive filesystem")
	} else if err != nil {
		t.Fatal(err)
	}
	g := newGitRequests(t)
	for _, root := range []string{a, b} {
		gitDirectory(t, &memorySource{SourceRef: &sources.SourceRef{Root: root}})
	}
	for _, pair := range [][2]string{{a, b}, {b, a}} {
		name := memoryConfig(t, &memorySource{SourceRef: &sources.SourceRef{ID: "a", Kind: "git", Branch: "main", Root: pair[0]}}, &memorySource{SourceRef: &sources.SourceRef{ID: "b", Kind: "git", Branch: "main", Root: pair[1]}})
		sourceCommandContext(t, g.context(), name, true, "", "list")
		pins := map[string]string{"a": strings.Repeat("a", 40), "b": strings.Repeat("b", 40)}
		r := g.openSources(name, pins)
		for i, root := range pair {
			g.expect(gitCheckoutPath(t, root), 1, "commit\n", "cat-file", "-t", pins[r.Sources[i].ID])
		}
		if len(r.lookup("").sources) != 2 {
			t.Fatal("lost distinct roots")
		}
	}
}

func TestMemoryAliasWarning(t *testing.T) {
	g := newGitRequests(t)
	src := stationFiles(t, "alias", "notes")
	gitDirectory(t, src)
	real := src.Root
	alias := filepath.Join(t.TempDir(), "alias")
	if err := os.Symlink(real, alias); err != nil {
		t.Skipf("directory symlink unavailable: %v", err)
	}
	for _, pair := range [][2]string{{real, alias}, {alias, real}} {
		name := memoryConfig(t, &memorySource{SourceRef: &sources.SourceRef{ID: "original", Root: pair[0], Kind: "git", Branch: "main", Disabled: true}})
		raw, _ := json.Marshal(memorySource{SourceRef: &sources.SourceRef{ID: "copy", Root: pair[1], Kind: "git", Branch: "main"}})
		g.bind(real, "main")
		g.tip(real, "main", strings.Repeat("a", 40), 1)
		checkSourceWarning(t, sourceCommandContext(t, g.context(), name, true, "", "add", string(raw)), "original", "copy")
	}
}

func TestMemoryPendingCheckoutChange(t *testing.T) {
	t.Parallel()
	for _, change := range []string{"head", "switch", "pointer", "withdrawal", "reconciled"} {
		t.Run(change, func(t *testing.T) {
			g := newGitRequests(t)
			p := stationFiles(t, "personal", "red bench")
			p.Kind, p.Permission = "primary", "read_write"
			gitDirectory(t, p)
			rev, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
			linked := p.Root
			if change == "pointer" {
				linked = t.TempDir()
				admin := t.TempDir()
				if err := os.Mkdir(filepath.Join(admin, "objects"), 0700); err != nil {
					t.Fatal(err)
				}
				memoryWrite(t, filepath.Join(linked, ".git"), "gitdir: "+filepath.ToSlash(admin)+"\n")
				checkout := gitCheckoutPath(t, linked)
				g.expect(checkout, 3, admin+"\n"+admin+"\n", "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir")
				g.expect(checkout, 3, checkout+"\n", "rev-parse", "--show-toplevel")
				g.expect(checkout, 1, "", "check-ref-format", "refs/heads/main")
				g.tip(checkout, "main", rev, 2)
				g.expect(checkout, 2, "refs/heads/main\n", "symbolic-ref", "--quiet", "--no-recurse", "HEAD")
			}
			a := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: linked, Permission: "read_write"}}
			name := memoryConfig(t, p, a)
			reg := commandRegistration(t, name)
			var primary *memorySource
			if change == "withdrawal" || change == "reconciled" {
				primary = g.openSources(name, map[string]string{p.ID: rev, a.ID: rev}).Sources[0]
			}
			if change != "pointer" {
				g.editChecks(linked, rev, 2)
			}
			changed := false
			in := beforeRead(func() {
				switch change {
				case "switch":
					g.repository(linked, 1)
					g.tip(linked, "main", rev, 1)
					g.expect(linked, 1, "refs/heads/other\n", "symbolic-ref", "--quiet", "--no-recurse", "HEAD")
				case "head":
					g.workingChecks(linked, next, 1)
				case "pointer":
					linkedPointer(t, linked, filepath.Join(p.Root, ".git"))
				case "withdrawal", "reconciled":
					guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
					g.repository(linked, 1)
					g.tip(linked, "main", rev, 5)
					g.document(linked, rev, guide)
					g.expect(linked, 1, guide.blob+"\n", "rev-parse", "--verify", rev+":guide.md")
					w, err := primary.withdraw(t.Context(), rev, "guide.md", "")
					if err != nil {
						t.Fatal(err)
					}
					if change == "reconciled" {
						if err := os.Remove(filepath.Join(p.Root, "guide.md")); err != nil {
							t.Fatal(err)
						}
						g.checkTree(linked, rev, next, "")
						g.tip(linked, "main", next, 2)
						if err := primary.reconcile(t.Context(), w, next); err != nil {
							t.Fatal(err)
						}
					}
				}
				changed = true
			})
			args := []string{"create", a.ID, reg.Revision, "new.md", "new"}
			if err := sources.Manage(g.context(), name, args, in, io.Discard, SourceStorage{}); err == nil || !changed {
				t.Fatalf("pending write survived %s or input was never reached: %v", change, err)
			}
			if _, err := os.Stat(filepath.Join(linked, "new.md")); !os.IsNotExist(err) {
				t.Fatal("stale change published")
			}
		})
	}
}

func TestMemoryNoFeedbackCreate(t *testing.T) {
	g := newGitRequests(t)
	root := filepath.Join(t.TempDir(), strings.Repeat("a", 64))
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	gitDirectory(t, &memorySource{SourceRef: &sources.SourceRef{Root: root}})
	g.editChecks(gitCheckoutPath(t, root), strings.Repeat("a", 40), 1)
	memoryWrite(t, filepath.Join(root, "outbox.db"), "ledger")
	name := memoryConfig(t, &memorySource{SourceRef: &sources.SourceRef{ID: "private", Root: root, Kind: "git", Branch: "main", Permission: "read_write"}})
	sourceCommandContext(t, g.context(), name, false, "private", "create", "private", commandRegistration(t, name).Revision, "new.md", "new")
}

func TestMemorySharedCommitLock(t *testing.T) {
	g := newGitRequests(t)
	rev := strings.Repeat("a", 40)
	p := stationFiles(t, "personal", "red bench")
	p.Kind = "primary"
	gitDirectory(t, p)
	p.Permission = "read_write"
	r := g.openSources(memoryConfig(t, p, &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Root: p.Root, Kind: "git", Branch: "main", Permission: "read_write"}}), map[string]string{p.ID: rev, "notes": rev})
	primary, secondary := r.Sources[0], r.Sources[1]
	// Try to start a withdrawal at the exact point a Secondary publishes.
	// The bbolt retry timer runs entirely on the virtual clock.
	err := secondary.commitDocument(t.Context(), func() error {
		synctest.Test(t, func(t *testing.T) {
			if _, err := primary.withdraw(t.Context(), rev, "guide.md", ""); err == nil {
				t.Fatal("concurrent withdrawal entered publication")
			}
		})
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
	g.withdrawalInput(p.Root, rev, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
	if _, err := primary.withdraw(t.Context(), rev, "guide.md", ""); err != nil {
		t.Fatal("lock not released", err)
	}
}

func TestMemoryPinnedRootIdentity(t *testing.T) {
	t.Parallel()
	for _, kind := range []string{"direct", "alias", "symlink-back"} {
		t.Run(kind, func(t *testing.T) {
			g := newGitRequests(t)
			a, b := stationFiles(t, "notes", "red bench"), stationFiles(t, "replacement", "red bench")
			gitDirectory(t, a)
			gitDirectory(t, b)
			pin := strings.Repeat("a", 40)
			guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
			root := a.Root
			if kind == "alias" {
				root = filepath.Join(t.TempDir(), "selected")
				if err := os.Symlink(a.Root, root); err != nil {
					t.Skipf("symlink unavailable: %v", err)
				}
			}
			g.bind(a.Root, "main")
			g.tip(a.Root, "main", pin, 1)
			configured := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Root: root, Kind: "git", Branch: "main"}}
			r, err := loadMemory(g.context(), memoryConfig(t, configured))
			if err != nil {
				t.Fatal(err)
			}
			g.search(a.Root, pin, true, guide)
			turn := primarySearch(t, r, "bench", 1)
			g.repository(a.Root, 2)
			g.expect(a.Root, 2, "commit\n", "cat-file", "-t", pin)
			g.document(a.Root, pin, guide)
			delayed := turn.lookup.call(t.Context(), "memory_read", `{"match":1}`)
			if delayed["text"] == nil || !turn.scope.valid() {
				t.Fatal("missing initial read")
			}
			if kind == "alias" {
				if err := os.Remove(root); err != nil {
					t.Fatal(err)
				}
				if err := os.Symlink(b.Root, root); err != nil {
					t.Fatal(err)
				}
			} else {
				moved := filepath.Join(t.TempDir(), "old")
				if err := os.Rename(root, moved); err != nil {
					t.Fatal(err)
				}
				if kind == "symlink-back" {
					if err := os.Symlink(moved, root); err != nil {
						t.Skipf("symlink unavailable: %v", err)
					}
				} else if err := os.Rename(b.Root, root); err != nil {
					t.Fatal(err)
				}
			}
			if turn.scope.valid() {
				t.Error("old checkout retained for delivery")
			}
			if turn.lookup.verifyReply(t.Context(), delayed) && delayed["text"] != nil {
				t.Error("delayed text retained")
			}
			if turn.lookup.call(t.Context(), "memory_read", `{"match":1}`)["text"] != nil {
				t.Error("stale read")
			}
		})
	}
}

func TestMemoryIndependentOfflineReload(t *testing.T) {
	g := newGitRequests(t)
	a, b, c := stationFiles(t, "a", "withdraw"), stationFiles(t, "b", "offline"), stationFiles(t, "c", "healthy")
	for _, src := range []*memorySource{a, b, c} {
		gitDirectory(t, src)
	}
	pins := map[string]string{"a": strings.Repeat("a", 40), "b": strings.Repeat("b", 40), "c": strings.Repeat("c", 40)}
	c.Permission = "read_write"
	name := memoryConfig(t, a, b, c)
	old := g.openSources(name, pins)
	if err := os.Rename(b.Root, filepath.Join(t.TempDir(), "away")); err != nil {
		t.Fatal(err)
	}
	sourceCommandContext(t, g.context(), name, true, "", "disable", a.ID)
	if old.current() {
		t.Fatal("old policy still valid")
	}
	g.bind(c.Root, "main")
	g.tip(c.Root, "main", pins[c.ID], 1)
	g.search(c.Root, pins[c.ID], false, gitDocument{"guide.md", strings.Repeat("1", 40), "# Station\n\n## Lobby\nhealthy\n"})
	next, err := reloadMemory(g.context(), name, nil)
	if err != nil {
		t.Errorf("reload rejected healthy source: %v", err)
	} else {
		m := next.lookup("")
		if m == nil || !m.incomplete || len(m.sources) != 1 || m.sources[0].ID != c.ID {
			t.Fatal("wrong partial coverage")
		}
		if hits := m.call(t.Context(), "memory_search", `{"query":"healthy"}`)["matches"].([]memoryHit); len(hits) != 1 || hits[0].Source != c.ID {
			t.Fatal("healthy search failed")
		}
	}
	g.check()
	var list sources.Registry
	if err := json.Unmarshal([]byte(sourceCommandContext(t, g.context(), name, true, "", "list")), &list); err != nil {
		t.Fatal(err)
	}
	sourceCommandContext(t, g.context(), name, false, "denied", "create", a.ID, list.Revision, "new.md", "new")
	g.editChecks(c.Root, pins[c.ID], 4)
	sourceCommandContext(t, g.context(), name, true, "allowed", "create", c.ID, list.Revision, "new.md", "new")
	g.check()
	if data, err := os.ReadFile(filepath.Join(c.Root, "new.md")); err != nil || string(data) != "allowed" {
		t.Fatal("healthy write", err, string(data))
	}
	if _, err := os.Stat(filepath.Join(a.Root, "new.md")); !os.IsNotExist(err) {
		t.Fatal("disabled source changed", err)
	}
	g.bind(a.Root, "main")
	g.tip(a.Root, "main", pins[a.ID], 1)
	sourceCommandContext(t, g.context(), name, true, "", "enable", a.ID)
	memoryWrite(t, name, "{")
	if _, err := reloadMemory(g.context(), name, nil); err == nil {
		t.Fatal("malformed registry loaded")
	}
}

func TestMemoryLiveRevisionAfterDigest(t *testing.T) {
	g := newGitRequests(t)
	a := stationFiles(t, "personal", "red bench")
	gitDirectory(t, a)
	a.Permission = "read_write"
	base := strings.Repeat("a", 40)
	s := g.openSources(memoryConfig(t, a), map[string]string{a.ID: base}).Sources[0]
	path := filepath.Join(a.Root, "guide.md")
	original, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	changed := false
	ok := s.checkChange(t.Context(), base, func() bool {
		_, digest, err := s.workingDocument(t.Context(), "guide.md", 1<<20)
		if err != nil || digest != fmt.Sprintf("%x", sha256.Sum256(original)) {
			t.Fatal("digest mismatch")
		}
		g.workingChecks(a.Root, strings.Repeat("b", 40), 1)
		changed = true
		return true
	})
	if !changed || ok {
		t.Fatal("accepted a revision that advanced at the file check")
	}
}

func TestMemoryDisabledBranchPolicy(t *testing.T) {
	g := newGitRequests(t)
	pin := strings.Repeat("a", 40)
	healthy := stationFiles(t, "healthy", "available")
	gitDirectory(t, healthy)
	disabled := stationFiles(t, "disabled", "unused")
	disabled.Disabled = true
	disabled.Branch = "bad..branch"
	name := memoryConfig(t, healthy, disabled)
	if _, err := loadMemory(g.context(), name); err == nil {
		t.Error("startup accepted malformed disabled branch")
	}
	if _, err := reloadMemory(g.context(), name, nil); err == nil {
		t.Error("reload accepted malformed disabled branch")
	}
	if err := sources.Manage(g.context(), name, []string{"permission", "healthy", "read_write"}, nil, io.Discard, SourceStorage{}); err == nil {
		t.Error("permission change republished malformed disabled branch")
	}
	current := g.openSources(memoryConfig(t, healthy), map[string]string{healthy.ID: pin})
	data, err := json.Marshal(disabled)
	if err != nil {
		t.Fatal(err)
	}
	sourceCommandContext(t, g.context(), current.Path(), false, "", "add", string(data))
	if !current.current() || !current.Sources[0].Active() {
		t.Fatal("rejected add retired healthy grants")
	}
	sourceCommandContext(t, g.context(), current.Path(), true, "", "disable", healthy.ID)
	if current.Sources[0].Active() || g.openSources(current.Path(), nil).Sources[0].Active() {
		t.Fatal("disable left a live grant")
	}
}

func TestMemoryReloadBranchPolicy(t *testing.T) {
	g := newGitRequests(t)
	pin := strings.Repeat("a", 40)
	p := stationFiles(t, "personal", "red bench")
	p.Kind = "primary"
	gitDirectory(t, p)
	healthy := stationFiles(t, "healthy", "available")
	gitDirectory(t, healthy)
	for _, offline := range []bool{false, true} {
		if offline {
			p.Root = filepath.Join(t.TempDir(), "offline")
		}
		p.Branch = "bad..branch"
		next, err := reloadMemory(g.context(), memoryConfig(t, healthy, p), nil)
		if err == nil {
			t.Errorf("malformed branch installed sibling grant (offline=%v, readable=%v)", offline, next.Sources[0].readable())
		}
	}
	p.Branch = "main"
	g.bind(healthy.Root, "main")
	g.tip(healthy.Root, "main", pin, 1)
	next, err := reloadMemory(g.context(), memoryConfig(t, healthy, p), nil)
	if err != nil || !next.Sources[0].readable() || next.Sources[1].readable() {
		t.Fatal("valid offline branch blocked healthy source or acquired access")
	}
}

func TestMemoryRestoreRegistration(t *testing.T) {
	g := newGitRequests(t)
	pin := strings.Repeat("a", 40)
	src := stationFiles(t, "notes", "original")
	gitDirectory(t, src)
	r := g.openSources(memoryConfig(t, src), map[string]string{src.ID: pin})
	original := gitDocument{"guide.md", strings.Repeat("1", 40), "# Station\n\n## Lobby\noriginal\n"}
	memoryWrite(t, filepath.Join(src.Root, "guide.md"), "external")
	reload := func() {
		t.Helper()
		next, err := reloadMemory(g.context(), r.Path(), r)
		if err != nil {
			t.Fatal(err)
		}
		r = next
	}
	away := filepath.Join(t.TempDir(), "away")
	if err := os.Rename(src.Root, away); err != nil {
		t.Fatal(err)
	}
	reload()
	if r.Sources[0].readable() {
		t.Fatal("offline access")
	}
	if err := os.Rename(away, src.Root); err != nil {
		t.Fatal(err)
	}
	g.bind(src.Root, "main")
	reload()
	g.search(src.Root, pin, true, original)
	primarySearch(t, r, "original", 1)
	sourceCommandContext(t, g.context(), r.Path(), true, "", "disable", src.ID)
	reload()
	if r.Sources[0].readable() {
		t.Fatal("disabled access")
	}
	// Enable observes the external tip, but a reload of the same checkout
	// retains the original binding.
	g.bind(src.Root, "main")
	g.tip(src.Root, "main", strings.Repeat("b", 40), 1)
	sourceCommandContext(t, g.context(), r.Path(), true, "", "enable", src.ID)
	g.bind(src.Root, "main")
	reload()
	g.search(src.Root, pin, true, original)
	primarySearch(t, r, "original", 1)
}

func TestMemoryRestoreUnbornPrimary(t *testing.T) {
	g := newGitRequests(t)
	p := &memorySource{SourceRef: &sources.SourceRef{Root: t.TempDir(), Kind: "primary", ID: "personal", Branch: "main", Permission: "read_only"}}
	gitDirectory(t, p)
	root := p.Root
	unborn := func(n int) {
		g.expect(root, n, "", "for-each-ref", "--count=1", "--sort=refname", "--format=%(refname) %(objectname)", "refs/heads/main")
		g.expect(root, n, "", "show-ref", "--exists", "refs/heads/main").result.exitCode = 2
	}
	g.bind(root, "main")
	unborn(1)
	r, err := loadMemory(g.context(), memoryConfig(t, p))
	if err != nil {
		t.Fatal(err)
	}
	if r.lookup("").changeJob("operation", "read-only") != nil {
		t.Fatal("read-only save")
	}
	sourceCommandContext(t, g.context(), r.Path(), true, "", "permission", "personal", "read_write")
	g.bind(root, "main")
	next, err := reloadMemory(g.context(), r.Path(), r)
	if err != nil {
		t.Fatal(err)
	}
	g.check()
	j := admittedJob(t, next, "initial")
	if j.base != "" {
		t.Fatal("first save acquired a parent")
	}
	note := gitDocument{"memories/" + j.id + ".md", strings.Repeat("1", 40), "Blue boat\n"}
	pin := strings.Repeat("a", 40)
	unborn(7)
	g.clean(root, 3)
	c := memoryCandidate{Job: j.id, Grant: j.source.writeGrant(), Repository: j.repository, Branch: "main", Generation: j.generation, Path: note.path, Blob: note.blob, Evidence: memoryDigest(j.id, "add", "", "Blue boat", "", "")}
	merge := g.indexCommit(root, c, note, pin)
	g.expect(root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+j.id, pin).after = merge
	if got := j.apply(t.Context(), addNote); got != changeCommitted {
		t.Fatal(got)
	}
	g.search(root, pin, true, note)
	primarySearch(t, next, "Blue boat", 1)
}

func TestMemoryConcurrentStartupForget(t *testing.T) {
	g := newGitRequests(t)
	base, nextOID := strings.Repeat("a", 40), strings.Repeat("b", 40)
	r := g.primary(base)
	srcRoot := r.Sources[0].Root
	g.bind(srcRoot, "main")
	g.tip(srcRoot, "main", base, 1)
	next, err := readRegistrations(r.Path())
	if err != nil || next.bindSources(g.context(), false) != nil {
		t.Fatal("bind failed", err)
	}
	src := next.Sources[0]
	forgotten := false
	src.primary.checkpoint = func(step string) {
		if step == "baseline-resolved" {
			g.changeGuide(r, "forget", "forget", base, nextOID)
			forgotten = true
		}
	}
	next.initializeBaselines(t.Context(), nil)
	if !forgotten || len(next.snapshot(t.Context(), "")) != 0 {
		t.Fatal("revived a commit from before withdrawal")
	}
	fresh := g.openSources(r.Path(), map[string]string{src.ID: nextOID})
	g.search(srcRoot, nextOID, false, editedGuide())
	primarySearch(t, fresh, "red bench", 0)
}
