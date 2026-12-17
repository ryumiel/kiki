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
	var out bytes.Buffer
	err := sources.Manage(t.Context(), name, args, strings.NewReader(input), &out, SourceStorage{})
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
	parallelGitTest(t)
	a, b := memoryStation(t, "a", "first"), memoryStation(t, "b", "second")
	b.Kind = "git"
	head := memoryGit(t, b.Root, "rev-parse", "HEAD")
	name := memoryConfig(t)
	add := func(src *memorySource, ok bool) {
		data, _ := json.Marshal(src)
		sourceCommand(t, name, ok, "", "add", string(data))
	}
	add(a, true)
	add(b, true)
	old := sourceSnapshot(t, name)
	add(a, false)
	add(&memorySource{SourceRef: &sources.SourceRef{Root: a.Root, ID: "bad", Permission: "maybe", Kind: "git", Branch: "main"}}, false)
	if !old.current() {
		t.Fatal("failed update replaced registration")
	}
	var listing sources.Registry
	if err := json.Unmarshal([]byte(sourceCommand(t, name, true, "", "list")), &listing); err != nil || len(listing.Sources) != 2 || listing.Sources[0].Permission != "read_only" {
		t.Fatal("list defaults")
	}
	m := old.lookup("")
	reply := m.call(t.Context(), "memory_search", `{"query":"Lobby"}`)
	if len(reply["matches"].([]memoryHit)) != 2 || m.call(t.Context(), "memory_read", `{"match":1}`)["text"] == nil {
		t.Fatal("general lookup")
	}
	scope := &memoryScope{registry: old}
	sourceCommand(t, name, true, "", "disable", "a")
	if scope.valid() || m.verifyReply(t.Context(), reply) || m.call(t.Context(), "memory_read", `{"match":1}`)["text"] != nil {
		t.Fatal("stale lookup")
	}
	r := sourceSnapshot(t, name)
	if got := r.lookup("").sources; len(got) != 1 || got[0].ID != "b" {
		t.Fatal("disabled source visible or unrelated source lost")
	}
	sourceCommand(t, name, true, "", "permission", "a", "read_write")
	disabled := commandRegistration(t, name).Sources[0]
	if !disabled.Disabled || disabled.Writable(false) {
		t.Fatal("permission enabled a disabled source")
	}
	memoryWrite(t, filepath.Join(a.Root, "guide.md"), "replacement")
	memoryGit(t, a.Root, "commit", "-qam", "replacement")
	sourceCommand(t, name, true, "", "enable", "a")
	r = sourceSnapshot(t, name)
	enabled := r.lookup("")
	found := enabled.call(t.Context(), "memory_search", `{"query":"replacement"}`)
	if !r.Sources[0].writable(false) || !enabled.verifyReply(t.Context(), found) || len(enabled.hits) != 1 || enabled.hits[0].source != r.Sources[0] {
		t.Fatal("re-enable")
	}
	m = r.lookup("")
	reply = m.call(t.Context(), "memory_search", `{"source":"b","query":"second"}`)
	if len(m.hits) != 1 || m.hits[0].source != r.Sources[1] {
		t.Fatal(reply)
	}
	sourceCommand(t, name, true, "", "remove", "b")
	add(b, true)
	if m.verifyReply(t.Context(), reply) || (&memoryScope{registry: r}).valid() || sourceSnapshot(t, name).Sources[1].generation == r.Sources[1].generation {
		t.Fatal("reused ID")
	}
	if head != memoryGit(t, b.Root, "rev-parse", "HEAD") || memoryGit(t, b.Root, "status", "--porcelain") != "" {
		t.Fatal("registration touched repository")
	}
}

func TestMemoryExplicitChanges(t *testing.T) {
	parallelGitTest(t)
	a, b := memoryStation(t, "a", "first"), memoryStation(t, "b", "second")
	a.Permission = "read_write"
	name := memoryConfig(t, a, b)
	sourceCommand(t, name, false, "text", "create", "b", commandRegistration(t, name).Revision, "new.md", "new")
	sourceCommand(t, name, true, "", "permission", "b", "read_write")
	r := sourceSnapshot(t, name)
	for _, src := range r.Sources {
		if !src.writable(false) || src.writable(true) {
			t.Fatal("secondary policy")
		}
	}
	change := func(ok bool, op, path, old, text string) {
		expected := fmt.Sprintf("%x", sha256.Sum256([]byte(old)))
		if op == "create" {
			expected = "new"
		}
		sourceCommand(t, name, ok, text, op, "b", r.Revision, path, expected)
	}
	change(false, "create", "../bad.md", "", "attempt")
	change(true, "create", "new.md", "", "first")
	change(false, "create", "new.md", "", "retry")
	change(false, "edit", "new.md", "wrong", "lost")
	change(true, "edit", "new.md", "first", "next")
	change(false, "edit", "new.md", "first", "retry")
	change(true, "delete", "new.md", "next", "")
	change(false, "delete", "new.md", "next", "")
	if _, err := os.Stat(filepath.Join(b.Root, "new.md")); !os.IsNotExist(err) {
		t.Fatal("delete")
	}
	change(true, "create", "keep.md", "", "keep")
	sourceCommand(t, name, true, "", "remove", "b")
	if data, err := os.ReadFile(filepath.Join(b.Root, "keep.md")); err != nil || string(data) != "keep" {
		t.Fatal("remove deleted content")
	}
}

type beforeRead func()

func (f beforeRead) Read([]byte) (int, error) { f(); return 0, io.EOF }

func TestMemoryPendingIndependentEdit(t *testing.T) {
	t.Parallel()
	station := stationCopies("notes", "original")
	for _, kind := range []string{"symlink", "worktree"} {
		for _, first := range []bool{false, true} {
			t.Run(fmt.Sprintf("%s/primaryFirst=%t", kind, first), func(t *testing.T) {
				parallelGitTest(t)
				a := station(t)
				a.Kind, a.Permission = "git", "read_write"
				head := memoryGit(t, a.Root, "rev-parse", "HEAD")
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
						memoryGit(t, a.Root, "worktree", "add", "--detach", p.Root)
					}
					changed = true
				})
				if err := sources.Manage(t.Context(), name, args, io.MultiReader(in, strings.NewReader("allowed")), io.Discard, SourceStorage{}); err != nil || !changed {
					t.Fatalf("independent edit blocked: %v", err)
				}
				sourceCommand(t, name, false, "stale retry", args...)
				if after, err := os.ReadFile(path); err != nil || string(after) != "allowed" || memoryGit(t, a.Root, "rev-parse", "HEAD") != head {
					t.Fatal("unexpected working file or HEAD")
				}
				if got := sourceSnapshot(t, name).lookup("").sources; len(got) != 1 || got[0].ID != a.ID {
					t.Fatal("returning disabled path changed eligibility")
				}
			})
		}
	}
}

func TestMemoryPendingPolicy(t *testing.T) {
	parallelGitTest(t)
	station := stationCopies("a", "first")
	for _, args := range [][]string{{"disable", "a"}, {"permission", "a", "read_only"}, {"remove", "a"}} {
		a := station(t)
		a.Permission = "read_write"
		name := memoryConfig(t, a)
		pending := commandRegistration(t, name)
		in := beforeRead(func() { sourceCommand(t, name, true, "", args...) })
		if err := sources.Manage(t.Context(), name, []string{"create", "a", pending.Revision, "new.md", "new"}, in, io.Discard, SourceStorage{}); err == nil {
			t.Fatal("stale create")
		}
		if _, err := os.Stat(filepath.Join(a.Root, "new.md")); !os.IsNotExist(err) {
			t.Fatal("created file")
		}
		if err := pending.Commit(t.Context(), func() error { t.Fatal("stale commit"); return nil }); err == nil {
			t.Fatal("stale policy")
		}
		sourceCommand(t, name, false, "retry", "create", "a", pending.Revision, "new.md", "new")
	}
}

func TestMemoryMovedWorktreeEdit(t *testing.T) {
	parallelGitTest(t)
	repo := memoryStation(t, "repo", "original")
	root := t.TempDir()
	linked, moved := filepath.Join(root, "linked"), filepath.Join(root, "moved")
	memoryGit(t, repo.Root, "clone", "--no-local", repo.Root, linked)
	a := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: linked, Permission: "read_write"}}
	name := memoryConfig(t, a)
	r := sourceSnapshot(t, name)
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
	sourceCommand(t, name, false, "stale", "create", a.ID, r.Revision, "new.md", "new")
	if _, err := os.Stat(filepath.Join(moved, "new.md")); !os.IsNotExist(err) {
		t.Fatal("followed moved worktree")
	}
	sourceCommand(t, name, true, "", "remove", a.ID)
	a.Root = moved
	data, _ := json.Marshal(a)
	sourceCommand(t, name, true, "", "add", string(data))
	sourceCommand(t, name, true, "fresh", "create", a.ID, commandRegistration(t, name).Revision, "new.md", "new")
}

func TestMemorySelectedAliasMoved(t *testing.T) {
	parallelGitTest(t)
	a, b := memoryStation(t, "notes", "previous"), memoryStation(t, "other", "replacement")
	link := filepath.Join(t.TempDir(), "current")
	if err := os.Symlink(a.Root, link); err != nil {
		t.Skipf("directory symlink unavailable: %v", err)
	}
	name := memoryConfig(t, &memorySource{SourceRef: &sources.SourceRef{ID: a.ID, Kind: "git", Branch: "main", Root: link, Permission: "read_write"}})
	r := sourceSnapshot(t, name)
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
	if err := sources.Manage(t.Context(), name, args, in, io.Discard, SourceStorage{}); err == nil || !moved {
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
	parallelGitTest(t)
	a := memoryStation(t, "a", "first")
	a.Activity = "tour"
	name := memoryConfig(t, a, memoryStation(t, "b", "second"))
	r := sourceSnapshot(t, name)
	ctx, cancel := context.WithCancel(t.Context())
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
	sourceCommand(t, name, true, "", "disable", "a")
	ticks <- time.Time{}
	event := <-s.events
	current := event.(*memoryRegistry)
	if !current.current() || current.lookup("tour") != nil || current.lookup("") == nil {
		t.Fatal("reload")
	}

}
func TestMemoryPrimaryPolicy(t *testing.T) {
	parallelGitTest(t)
	a := memoryStation(t, "p", "primary")
	a.Kind = "primary"
	a.Permission = "read_write"
	a.Branch = ""
	if _, err := loadMemory(t.Context(), memoryConfig(t, a)); err == nil {
		t.Fatal("implicit HEAD")
	}
	a.Branch = "main"
	name := memoryConfig(t, a)
	for _, args := range [][]string{{"disable", "p"}, {"permission", "p", "read_only"}} {
		r := sourceSnapshot(t, name)
		if !r.Sources[0].writable(true) {
			t.Fatal("missing Primary eligibility")
		}
		sourceCommand(t, name, false, "attempt", "create", "p", r.Revision, "new.md", "new")
		sourceCommand(t, name, true, "", args...)
		if r.Sources[0].writable(true) || sourceSnapshot(t, name).Sources[0].writable(true) {
			t.Fatal("stale Primary authority")
		}
		if err := r.Commit(t.Context(), func() error { t.Fatal("pending Primary publication"); return nil }); err == nil {
			t.Fatal("revoked Primary")
		}
		sourceCommand(t, name, true, "", "enable", "p")
	}
}
func TestMemoryGitWorkingChange(t *testing.T) {
	parallelGitTest(t)
	a := memoryStation(t, "guide", "initial")
	a.Kind = "git"
	a.Permission = "read_write"
	name := memoryConfig(t, a)
	head := memoryGit(t, a.Root, "rev-parse", "HEAD")
	sourceCommand(t, name, true, "more", "create", "guide", commandRegistration(t, name).Revision, "next.md", "new")
	if memoryGit(t, a.Root, "rev-parse", "HEAD") != head || memoryGit(t, a.Root, "status", "--porcelain") != "?? next.md" {
		t.Fatal("Git publication or unexpected changes")
	}
}

func TestMemoryOfflineRecovery(t *testing.T) {
	parallelGitTest(t)
	a, b := memoryStation(t, "a", "first"), memoryStation(t, "b", "second")
	name := memoryConfig(t, a, b)
	if err := os.Rename(a.Root, filepath.Join(t.TempDir(), "offline")); err != nil {
		t.Fatal(err)
	}
	var listing sources.Registry
	if err := json.Unmarshal([]byte(sourceCommand(t, name, true, "", "list")), &listing); err != nil || len(listing.Sources) != 2 {
		t.Fatal("missing registration")
	}
	sourceCommand(t, name, true, "", "disable", "a")
	r := sourceSnapshot(t, name)
	if !r.Sources[0].Disabled || len(r.lookup("").sources) != 1 || r.lookup("").sources[0].ID != "b" {
		t.Fatal("offline registration affected other source")
	}
	nested := filepath.Join(a.Root, "new")
	if err := os.MkdirAll(nested, 0700); err != nil {
		t.Fatal(err)
	}
	data, _ := json.Marshal(memorySource{SourceRef: &sources.SourceRef{ID: "nested", Root: nested, Kind: "git", Branch: "main"}})
	sourceCommand(t, name, false, "", "add", string(data))
	r = sourceSnapshot(t, name)
	if err := os.Remove(nested); err != nil {
		t.Fatal(err)
	}
	if err := os.Remove(a.Root); err != nil {
		t.Fatal(err)
	}
	sourceCommand(t, name, false, "", "enable", "a")
	if !r.current() {
		t.Fatal("published invalid enable")
	}
	sourceCommand(t, name, true, "", "remove", "a")
	if remaining := commandRegistration(t, name).Sources; len(remaining) != 1 || remaining[0].ID != "b" {
		t.Fatal("remove")
	}
	data, _ = json.Marshal(a)
	sourceCommand(t, name, false, "", "add", string(data))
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
	a := memoryStation(t, "notes", "first")
	a.Permission = "read_write"
	name := memoryConfig(t, a)
	rev := sourceSnapshot(t, name).Revision
	path := filepath.Join(a.Root, "guide.md")
	for _, mode := range []os.FileMode{0644, 0755} {
		if err := os.Chmod(path, mode); err != nil {
			t.Fatal(err)
		}
		raw, err := os.ReadFile(path)
		if err != nil {
			t.Fatal(err)
		}
		sourceCommand(t, name, true, "edited", "edit", "notes", rev, "guide.md", fmt.Sprintf("%x", sha256.Sum256(raw)))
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
	parallelGitTest(t)
	for _, first := range []bool{false, true} {
		a := memoryStation(t, "first", "original")
		b := &memorySource{SourceRef: &sources.SourceRef{ID: "second", Root: a.Root, Kind: "git", Branch: "main", Permission: "read_write"}}
		pair := []*memorySource{a, b}
		if first {
			pair[0], pair[1] = b, a
		}
		name := memoryConfig(t, pair[0])
		raw, _ := json.Marshal(pair[1])
		checkSourceWarning(t, sourceCommand(t, name, true, "", "add", string(raw)), a.ID, b.ID)
		sourceCommand(t, name, false, "", "add", string(raw))
		r := sourceSnapshot(t, name)
		sourceCommand(t, name, false, "denied", "create", a.ID, r.Revision, "denied.md", "new")
		m := r.lookup("")
		reply := m.call(t.Context(), "memory_search", `{"query":"original"}`)
		hits := reply["matches"].([]memoryHit)
		if len(hits) != 2 {
			t.Fatal("missing independently granted results")
		}
		sourceCommand(t, name, true, "", "disable", a.ID)
		if m.verifyReply(t.Context(), reply) || (&memoryScope{registry: r}).valid() || m.call(t.Context(), "memory_read", `{"match":1}`)["text"] != nil {
			t.Fatal("reused stale result")
		}
		r = sourceSnapshot(t, name)
		if got := r.lookup("").sources; len(got) != 1 || got[0].ID != b.ID {
			t.Fatal("wrong source")
		}
		path := filepath.Join(a.Root, "guide.md")
		memoryWrite(t, path, "external")
		m = r.lookup("")
		fresh := m.call(t.Context(), "memory_search", `{"query":"original"}`)["matches"].([]memoryHit)
		if len(fresh) != 1 || fresh[0].source.ID != b.ID {
			t.Fatal("pinned content or attribution lost")
		}
		hash := fmt.Sprintf("%x", sha256.Sum256([]byte("external")))
		sourceCommand(t, name, true, "updated", "edit", b.ID, r.Revision, "guide.md", hash)
		sourceCommand(t, name, true, "", "remove", a.ID)
		if data, err := os.ReadFile(path); err != nil || string(data) != "updated" {
			t.Fatal("registration removal changed content")
		}
	}
}

func TestMemoryAddWarningScope(t *testing.T) {
	parallelGitTest(t)
	a := memoryStation(t, "original", "text")
	name := memoryConfig(t, a, &memorySource{SourceRef: &sources.SourceRef{ID: "existing", Root: a.Root, Kind: "git", Branch: "main"}})
	raw, _ := json.Marshal(memoryStation(t, "unrelated", "other"))
	if out := sourceCommand(t, name, true, "", "add", string(raw)); out != "" {
		t.Fatalf("unrelated warning: %q", out)
	}
	raw, _ = json.Marshal(memorySource{SourceRef: &sources.SourceRef{ID: "third", Kind: "git", Branch: "main", Root: a.Root, Disabled: true}})
	out := sourceCommand(t, name, true, "", "add", string(raw))
	if strings.Count(out, "warning:") != 1 || !strings.Contains(out, "third") || strings.Contains(out, a.Root) {
		t.Fatalf("expected one warning without paths: %q", out)
	}
	if added := commandRegistration(t, name).Sources[3]; !added.Disabled || added.ID != "third" {
		t.Fatal("warning enabled source")
	}
}

// An ordinary clone with a separate Git directory has a .git file too.
func memorySeparateClone(t *testing.T, root, clone string) {
	t.Helper()
	memoryGit(t, root, "clone", "--no-local", "--separate-git-dir="+filepath.Join(t.TempDir(), "admin"), root, clone)
}

func TestMemoryLinkedRegistration(t *testing.T) {
	parallelGitTest(t)
	p := primaryFixture(t)
	linked := filepath.Join(t.TempDir(), "linked")
	memoryGit(t, p.Root, "worktree", "add", "--detach", linked)
	nested := filepath.Join(linked, "notes")
	if err := os.Mkdir(nested, 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(nested, "profile.md"), "Private note")
	clone := filepath.Join(t.TempDir(), "clone")
	memorySeparateClone(t, p.Root, clone)
	cloneTip := memoryGit(t, clone, "rev-parse", "main")
	healthy := &memorySource{SourceRef: &sources.SourceRef{ID: "clone", Kind: "git", Branch: "main", Root: clone}}
	for _, bad := range []*memorySource{
		{SourceRef: &sources.SourceRef{ID: "unsupported", Kind: "primary", Root: linked, Branch: "main"}},
		{SourceRef: &sources.SourceRef{ID: "unsupported", Kind: "git", Branch: "main", Root: linked}},
		{SourceRef: &sources.SourceRef{ID: "unsupported", Kind: "git", Branch: "main", Root: nested}},
	} {
		t.Run(bad.Kind+"-"+filepath.Base(bad.Root), func(t *testing.T) {
			bad.Permission = "read_write"
			name := memoryConfig(t, healthy)
			original, err := os.ReadFile(name)
			if err != nil {
				t.Fatal(err)
			}
			raw, _ := json.Marshal(bad)
			if err := sources.Manage(t.Context(), name, []string{"add", string(raw)}, nil, io.Discard, SourceStorage{}); err != errLinkedMemory {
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
				r, err := load(t.Context(), name)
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
					if hit := primarySearch(t, r, "bench", 1).lookup.hits[0]; hit.source != r.Sources[0] || hit.Version != cloneTip {
						t.Fatal(hit)
					}
				} else {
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
				sourceCommand(t, name, false, "new", "create", bad.ID, r.Revision, "new.md", "new")
			}
			if after, err := os.ReadFile(name); err != nil || !bytes.Equal(before, after) {
				t.Fatal("changed configuration")
			}
			sourceCommand(t, name, true, "", "disable", bad.ID)
			sourceCommand(t, name, false, "", "enable", bad.ID)
			sourceCommand(t, name, true, "", "remove", bad.ID)
			if got, err := os.ReadFile(filepath.Join(nested, "profile.md")); err != nil || string(got) != "Private note" {
				t.Fatal("changed files")
			}
			main, _ := json.Marshal(p)
			sourceCommand(t, name, true, "", "add", string(main))
			reopened := sourceSnapshot(t, name)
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
	for _, root := range []string{a, b} {
		memoryGit(t, root, "init", "-q", "-b", "main")
		memoryGit(t, root, "commit", "--allow-empty", "-qm", "notes")
	}
	for _, pair := range [][2]string{{a, b}, {b, a}} {
		name := memoryConfig(t, &memorySource{SourceRef: &sources.SourceRef{ID: "a", Kind: "git", Branch: "main", Root: pair[0]}}, &memorySource{SourceRef: &sources.SourceRef{ID: "b", Kind: "git", Branch: "main", Root: pair[1]}})
		sourceCommand(t, name, true, "", "list")
		if len(sourceSnapshot(t, name).lookup("").sources) != 2 {
			t.Fatal("lost distinct roots")
		}
	}
}

func TestMemoryAliasWarning(t *testing.T) {
	parallelGitTest(t)
	real := memoryStation(t, "alias", "notes").Root
	alias := filepath.Join(t.TempDir(), "alias")
	if err := os.Symlink(real, alias); err != nil {
		t.Skipf("directory symlink unavailable: %v", err)
	}
	for _, pair := range [][2]string{{real, alias}, {alias, real}} {
		name := memoryConfig(t, &memorySource{SourceRef: &sources.SourceRef{ID: "original", Root: pair[0], Kind: "git", Branch: "main", Disabled: true}})
		raw, _ := json.Marshal(memorySource{SourceRef: &sources.SourceRef{ID: "copy", Root: pair[1], Kind: "git", Branch: "main"}})
		checkSourceWarning(t, sourceCommand(t, name, true, "", "add", string(raw)), "original", "copy")
	}
}

func TestMemoryPendingCheckoutChange(t *testing.T) {
	t.Parallel()
	for _, change := range []string{"head", "switch", "pointer", "withdrawal", "reconciled"} {
		t.Run(change, func(t *testing.T) {
			parallelGitTest(t)
			p := primaryFixture(t)
			p.Permission = "read_write"
			root := t.TempDir()
			linked := p.Root
			if change == "pointer" {
				linked = filepath.Join(root, "clone")
				memorySeparateClone(t, p.Root, linked)
			}
			a := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: linked, Permission: "read_write"}}
			name := memoryConfig(t, p, a)
			reg := commandRegistration(t, name)
			var primary *memorySource
			var rev string
			if change == "withdrawal" || change == "reconciled" {
				primary = sourceSnapshot(t, name).Sources[0]
				rev = memoryGit(t, linked, "rev-parse", "HEAD")
			}
			changed := false
			in := beforeRead(func() {
				switch change {
				case "switch":
					memoryGit(t, linked, "switch", "-qc", "other")
					memoryGit(t, linked, "commit", "--allow-empty", "-qm", "other tip")
				case "head":
					memoryGit(t, linked, "commit", "--allow-empty", "-qm", "advance")
				case "pointer":
					other := filepath.Join(root, "other")
					memoryGit(t, p.Root, "worktree", "add", "--detach", other)
					pointer, err := os.ReadFile(filepath.Join(other, ".git"))
					if err != nil {
						t.Fatal(err)
					}
					memoryWrite(t, filepath.Join(linked, ".git"), string(pointer))
				case "withdrawal", "reconciled":
					w, err := primary.withdraw(t.Context(), rev, "guide.md", "")
					if err != nil {
						t.Fatal(err)
					}
					if change == "reconciled" {
						memoryGit(t, p.Root, "rm", "guide.md")
						memoryGit(t, p.Root, "commit", "-qm", "forget")
						if err := primary.reconcile(t.Context(), w, memoryGit(t, p.Root, "rev-parse", "HEAD")); err != nil {
							t.Fatal(err)
						}
					}
				}
				changed = true
			})
			args := []string{"create", a.ID, reg.Revision, "new.md", "new"}
			if err := sources.Manage(t.Context(), name, args, in, io.Discard, SourceStorage{}); err == nil || !changed {
				t.Fatalf("pending write survived %s or input was never reached: %v", change, err)
			}
			if _, err := os.Stat(filepath.Join(linked, "new.md")); !os.IsNotExist(err) {
				t.Fatal("stale change published")
			}
		})
	}
}

func TestMemoryNoFeedbackCreate(t *testing.T) {
	parallelGitTest(t)
	root := filepath.Join(t.TempDir(), strings.Repeat("a", 64))
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	memoryGit(t, root, "init", "-q", "-b", "main")
	memoryGit(t, root, "commit", "--allow-empty", "-qm", "start")
	memoryWrite(t, filepath.Join(root, "outbox.db"), "ledger")
	name := memoryConfig(t, &memorySource{SourceRef: &sources.SourceRef{ID: "private", Root: root, Kind: "git", Branch: "main", Permission: "read_write"}})
	sourceCommand(t, name, false, "private", "create", "private", commandRegistration(t, name).Revision, "new.md", "new")
}

func TestMemorySharedCommitLock(t *testing.T) {
	p := primaryFixture(t)
	p.Permission = "read_write"
	r := memoryFixture(t, p, &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Root: p.Root, Kind: "git", Branch: "main", Permission: "read_write"}})
	primary, secondary := r.Sources[0], r.Sources[1]
	rev := memoryGit(t, p.Root, "rev-parse", "HEAD")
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
	if _, err := primary.withdraw(t.Context(), rev, "guide.md", ""); err != nil {
		t.Fatal("lock not released", err)
	}
}

func TestMemoryPinnedRootIdentity(t *testing.T) {
	t.Parallel()
	for _, kind := range []string{"direct", "alias", "symlink-back"} {
		t.Run(kind, func(t *testing.T) {
			parallelGitTest(t)
			a, b := primaryFixture(t), primaryFixture(t)
			root := a.Root
			if kind == "alias" {
				root = filepath.Join(t.TempDir(), "selected")
				if err := os.Symlink(a.Root, root); err != nil {
					t.Skipf("symlink unavailable: %v", err)
				}
			}
			r := memoryFixture(t, &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Root: root, Kind: "git", Branch: "main"}})
			turn := initialGuideScope(t, r)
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
	parallelGitTest(t)
	a, b, c := memoryStation(t, "a", "withdraw"), memoryStation(t, "b", "offline"), memoryStation(t, "c", "healthy")
	c.Permission = "read_write"
	name := memoryConfig(t, a, b, c)
	old := sourceSnapshot(t, name)
	if err := os.Rename(b.Root, filepath.Join(t.TempDir(), "away")); err != nil {
		t.Fatal(err)
	}
	sourceCommand(t, name, true, "", "disable", a.ID)
	if old.current() {
		t.Fatal("old policy still valid")
	}
	next, err := reloadMemory(t.Context(), name, nil)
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
	var list sources.Registry
	if err := json.Unmarshal([]byte(sourceCommand(t, name, true, "", "list")), &list); err != nil {
		t.Fatal(err)
	}
	sourceCommand(t, name, false, "denied", "create", a.ID, list.Revision, "new.md", "new")
	sourceCommand(t, name, true, "allowed", "create", c.ID, list.Revision, "new.md", "new")
	sourceCommand(t, name, true, "", "enable", a.ID)
	memoryWrite(t, name, "{")
	if _, err := reloadMemory(t.Context(), name, nil); err == nil {
		t.Fatal("malformed registry loaded")
	}
}

func TestMemoryLiveRevisionAfterDigest(t *testing.T) {
	parallelGitTest(t)
	a := primaryFixture(t)
	a.Kind, a.Branch, a.Permission = "git", "main", "read_write"
	s := memoryFixture(t, a).Sources[0]
	base := memoryGit(t, a.Root, "rev-parse", "HEAD")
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
		memoryGit(t, a.Root, "commit", "--allow-empty", "-qm", "advance")
		changed = true
		return true
	})
	if !changed || ok {
		t.Fatal("accepted a revision that advanced at the file check")
	}
}

func TestMemoryDisabledBranchPolicy(t *testing.T) {
	parallelGitTest(t)
	healthy := memoryStation(t, "healthy", "available")
	disabled := stationFiles(t, "disabled", "unused")
	disabled.Disabled = true
	disabled.Branch = "bad..branch"
	name := memoryConfig(t, healthy, disabled)
	if _, err := loadMemory(t.Context(), name); err == nil {
		t.Error("startup accepted malformed disabled branch")
	}
	if _, err := reloadMemory(t.Context(), name, nil); err == nil {
		t.Error("reload accepted malformed disabled branch")
	}
	if err := sources.Manage(t.Context(), name, []string{"permission", "healthy", "read_write"}, nil, io.Discard, SourceStorage{}); err == nil {
		t.Error("permission change republished malformed disabled branch")
	}
	current := memoryFixture(t, healthy)
	data, err := json.Marshal(disabled)
	if err != nil {
		t.Fatal(err)
	}
	sourceCommand(t, current.Path(), false, "", "add", string(data))
	if !current.current() || !current.Sources[0].Active() {
		t.Fatal("rejected add retired healthy grants")
	}
	sourceCommand(t, current.Path(), true, "", "disable", healthy.ID)
	if current.Sources[0].Active() || sourceSnapshot(t, current.Path()).Sources[0].Active() {
		t.Fatal("disable left a live grant")
	}
}

func TestMemoryReloadBranchPolicy(t *testing.T) {
	parallelGitTest(t)
	p := primaryFixture(t)
	healthy := memoryStation(t, "healthy", "available")
	for _, offline := range []bool{false, true} {
		if offline {
			p.Root = filepath.Join(t.TempDir(), "offline")
		}
		p.Branch = "bad..branch"
		next, err := reloadMemory(t.Context(), memoryConfig(t, healthy, p), nil)
		if err == nil {
			t.Errorf("malformed branch installed sibling grant (offline=%v, readable=%v)", offline, next.Sources[0].readable())
		}
	}
	p.Branch = "main"
	next, err := reloadMemory(t.Context(), memoryConfig(t, healthy, p), nil)
	if err != nil || !next.Sources[0].readable() || next.Sources[1].readable() {
		t.Fatal("valid offline branch blocked healthy source or acquired access")
	}
}

func TestMemoryRestoreRegistration(t *testing.T) {
	parallelGitTest(t)
	src := memoryStation(t, "notes", "original")
	r := memoryFixture(t, src)
	memoryWrite(t, filepath.Join(src.Root, "guide.md"), "external")
	memoryGit(t, src.Root, "commit", "-qam", "external")
	reload := func() {
		t.Helper()
		next, err := reloadMemory(t.Context(), r.Path(), r)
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
	reload()
	primarySearch(t, r, "original", 1)
	sourceCommand(t, r.Path(), true, "", "disable", src.ID)
	reload()
	if r.Sources[0].readable() {
		t.Fatal("disabled access")
	}
	sourceCommand(t, r.Path(), true, "", "enable", src.ID)
	reload()
	primarySearch(t, r, "original", 1)
}

func TestMemoryRestoreUnbornPrimary(t *testing.T) {
	parallelGitTest(t)
	root := t.TempDir()
	memoryGit(t, root, "init", "-q", "-b", "main")
	r := memoryFixture(t, &memorySource{SourceRef: &sources.SourceRef{Root: root, Kind: "primary", ID: "personal", Branch: "main", Permission: "read_only"}})
	if r.lookup("").changeJob("operation", "read-only") != nil {
		t.Fatal("read-only save")
	}
	sourceCommand(t, r.Path(), true, "", "permission", "personal", "read_write")
	next, err := reloadMemory(t.Context(), r.Path(), r)
	if err != nil {
		t.Fatal(err)
	}
	if got := admittedJob(t, next, "initial").apply(t.Context(), addNote); got != changeCommitted {
		t.Fatal(got)
	}
	primarySearch(t, next, "Blue boat", 1)
}

func TestMemoryConcurrentStartupForget(t *testing.T) {
	parallelGitTest(t)
	r, _ := changeFixture(t)
	next, err := readRegistrations(r.Path())
	if err != nil || next.bindSources(t.Context(), false) != nil {
		t.Fatal("bind failed", err)
	}
	src := next.Sources[0]
	forgotten := false
	src.primary.checkpoint = func(step string) {
		if step == "baseline-resolved" {
			if got := initialGuideJob(t, r, "forget").apply(t.Context(), forgetNote); got != changeCommitted {
				t.Fatal(got)
			}
			forgotten = true
		}
	}
	next.initializeBaselines(t.Context(), nil)
	if !forgotten || len(next.snapshot(t.Context(), "")) != 0 {
		t.Fatal("revived a commit from before withdrawal")
	}
	primarySearch(t, sourceSnapshot(t, r.Path()), "red bench", 0)
}
