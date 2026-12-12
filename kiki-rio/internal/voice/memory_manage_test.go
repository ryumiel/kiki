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
	"time"
)

func sourceCommand(t *testing.T, name string, ok bool, input string, args ...string) string {
	t.Helper()
	var out bytes.Buffer
	err := ManageSources(t.Context(), name, args, strings.NewReader(input), &out)
	if (err == nil) != ok {
		t.Fatalf("%v: %v", args, err)
	}
	return out.String()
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
	a, b := memoryStation(t, "a", "first"), memoryStation(t, "b", "second")
	b.Kind = "git"
	memoryGit(t, b.Root, "init", "-q")
	memoryGit(t, b.Root, "add", "guide.md")
	memoryGit(t, b.Root, "commit", "-qm", "initial")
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
	add(&memorySource{Root: a.Root, ID: "alias", Kind: "directory"}, false)
	add(&memorySource{Root: a.Root, ID: "bad", Permission: "maybe", Kind: "directory"}, false)
	if !old.current() {
		t.Fatal("failed update replaced registration")
	}
	var listing memoryRegistry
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
	r = sourceSnapshot(t, name)
	if !r.Sources[0].Disabled || r.Sources[0].writable(false) {
		t.Fatal("permission enabled a disabled source")
	}
	memoryWrite(t, filepath.Join(a.Root, "guide.md"), "replacement")
	sourceCommand(t, name, true, "", "enable", "a")
	r = sourceSnapshot(t, name)
	if !r.Sources[0].writable(false) || r.lookup("").call(t.Context(), "memory_search", `{"query":"replacement"}`)["matches"] == nil {
		t.Fatal("re-enable")
	}
	m = r.lookup("")
	reply = m.call(t.Context(), "memory_search", `{"query":"second"}`)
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
	a, b := memoryStation(t, "a", "first"), memoryStation(t, "b", "second")
	a.Permission = "read_write"
	name := memoryConfig(t, a, b)
	sourceCommand(t, name, false, "text", "create", "b", sourceSnapshot(t, name).Revision, "new.md", "new")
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

func TestMemoryPendingReservation(t *testing.T) {
	for _, kind := range []string{"symlink", "worktree"} {
		for _, first := range []bool{false, true} {
			t.Run(fmt.Sprintf("%s/primaryFirst=%t", kind, first), func(t *testing.T) {
				a := memoryStation(t, "notes", "original")
				a.Kind, a.Permission = "git", "read_write"
				memoryGit(t, a.Root, "init", "-q")
				memoryGit(t, a.Root, "add", "guide.md")
				memoryGit(t, a.Root, "commit", "-qm", "seed")
				head := memoryGit(t, a.Root, "rev-parse", "HEAD")
				p := &memorySource{ID: "away", Kind: "primary", Root: filepath.Join(t.TempDir(), "away"), Disabled: true}
				sources := []*memorySource{a, p}
				if first {
					sources[0], sources[1] = p, a
				}
				name := memoryConfig(t, sources...)
				rev := sourceSnapshot(t, name).Revision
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
				if err := ManageSources(t.Context(), name, args, in, io.Discard); err == nil || !changed {
					t.Fatal("expected conflict after input")
				}
				sourceCommand(t, name, false, "retry", args...)
				if after, err := os.ReadFile(path); err != nil || !bytes.Equal(before, after) || memoryGit(t, a.Root, "rev-parse", "HEAD") != head {
					t.Fatal("pending edit changed the original")
				}
				sourceCommand(t, name, true, "", "remove", p.ID)
				args[2] = sourceSnapshot(t, name).Revision
				sourceCommand(t, name, true, "permitted", args...)
			})
		}
	}
}

func TestMemoryPendingPolicy(t *testing.T) {
	for _, args := range [][]string{{"disable", "a"}, {"permission", "a", "read_only"}, {"remove", "a"}} {
		a := memoryStation(t, "a", "first")
		a.Permission = "read_write"
		name := memoryConfig(t, a)
		pending := sourceSnapshot(t, name)
		in := beforeRead(func() { sourceCommand(t, name, true, "", args...) })
		if err := ManageSources(t.Context(), name, []string{"create", "a", pending.Revision, "new.md", "new"}, in, io.Discard); err == nil {
			t.Fatal("stale create")
		}
		if _, err := os.Stat(filepath.Join(a.Root, "new.md")); !os.IsNotExist(err) {
			t.Fatal("created file")
		}
		if err := pending.commit(t.Context(), func() error { t.Fatal("stale commit"); return nil }); err == nil {
			t.Fatal("stale policy")
		}
		sourceCommand(t, name, false, "retry", "create", "a", pending.Revision, "new.md", "new")
	}
}

func TestMemoryRegistryReload(t *testing.T) {
	a := memoryStation(t, "a", "first")
	a.Activity = "tour"
	name := memoryConfig(t, a, memoryStation(t, "b", "second"))
	r := sourceSnapshot(t, name)
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	s := &voiceService{config: serviceConfig{mode: "general"}, ctx: ctx, events: make(chan any), memory: r}
	go s.watchMemory(r)
	for _, id := range []string{"", "tour", "other", ""} {
		s.activities.selection.id = id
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
	select {
	case event := <-s.events:
		current := event.(*memoryRegistry)
		if !current.current() || current.lookup("tour") != nil || current.lookup("") == nil {
			t.Fatal("reload")
		}
	case <-time.After(4 * time.Second):
		t.Fatal("reload timeout")
	}
}
func TestMemoryPrimaryPolicy(t *testing.T) {
	a := memoryStation(t, "p", "primary")
	memoryGit(t, a.Root, "init", "-q", "-b", "main")
	memoryGit(t, a.Root, "add", "guide.md")
	memoryGit(t, a.Root, "commit", "-qm", "seed")
	a.Kind = "primary"
	a.Permission = "read_write"
	if memoryFixture(t, a).Sources[0].writable(true) {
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
		if err := r.commit(t.Context(), func() error { t.Fatal("pending Primary publication"); return nil }); err == nil {
			t.Fatal("revoked Primary")
		}
		sourceCommand(t, name, true, "", "enable", "p")
	}
}
func TestMemoryGitWorkingChange(t *testing.T) {
	a := memoryStation(t, "guide", "initial")
	memoryGit(t, a.Root, "init", "-q")
	memoryGit(t, a.Root, "add", "guide.md")
	memoryGit(t, a.Root, "commit", "-qm", "seed")
	a.Kind = "git"
	a.Permission = "read_write"
	name := memoryConfig(t, a)
	head := memoryGit(t, a.Root, "rev-parse", "HEAD")
	sourceCommand(t, name, true, "more", "create", "guide", sourceSnapshot(t, name).Revision, "next.md", "new")
	if memoryGit(t, a.Root, "rev-parse", "HEAD") != head || memoryGit(t, a.Root, "status", "--porcelain") != "?? next.md" {
		t.Fatal("Git publication or unexpected changes")
	}
}

func TestMemoryOfflineRecovery(t *testing.T) {
	a, b := memoryStation(t, "a", "first"), memoryStation(t, "b", "second")
	name := memoryConfig(t, a, b)
	if err := os.Rename(a.Root, filepath.Join(t.TempDir(), "offline")); err != nil {
		t.Fatal(err)
	}
	var listing memoryRegistry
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
	data, _ := json.Marshal(memorySource{ID: "nested", Root: nested, Kind: "directory"})
	sourceCommand(t, name, false, "", "add", string(data))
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
	if len(sourceSnapshot(t, name).Sources) != 1 {
		t.Fatal("remove")
	}
	data, _ = json.Marshal(a)
	sourceCommand(t, name, false, "", "add", string(data))
}

func TestMemoryExactWriteToken(t *testing.T) {
	a, b := memoryStation(t, "notes", "first"), memoryStation(t, "notes", "second")
	a.Permission = "read_write"
	b.Permission = "read_write"
	for _, rev := range []string{"", "copied"} {
		name := memoryConfig(t)
		install := func(src *memorySource) {
			raw, _ := json.Marshal(object{"sources": []*memorySource{src}, "revision": rev})
			memoryWrite(t, name, string(raw))
		}
		install(a)
		var listing memoryRegistry
		if err := json.Unmarshal([]byte(sourceCommand(t, name, true, "", "list")), &listing); err != nil {
			t.Fatal(err)
		}
		install(b)
		sourceCommand(t, name, false, "text", "create", "notes", listing.Revision, "new.md", "new")
		if _, err := os.Stat(filepath.Join(b.Root, "new.md")); !os.IsNotExist(err) {
			t.Fatal("stale create")
		}
	}
}

func TestMemoryLockedPolicyBytes(t *testing.T) {
	a := memoryStation(t, "notes", "first")
	a.Permission = "read_write"
	name := memoryConfig(t, a)
	old := sourceSnapshot(t, name)
	raw, err := os.ReadFile(name)
	if err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, name, strings.Replace(string(raw), "notes", "other", 1))
	if err := os.Chtimes(name, old.file.ModTime(), old.file.ModTime()); err != nil {
		t.Fatal(err)
	}
	if err := old.commit(t.Context(), func() error { t.Fatal("published from different bytes"); return nil }); err == nil {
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
func TestMemoryDisabledPrimaryReservation(t *testing.T) {
	primary := memoryStation(t, "private", "reserved")
	primary.Kind = "primary"
	primary.Disabled = true
	memoryGit(t, primary.Root, "init", "-q")
	memoryGit(t, primary.Root, "add", "guide.md")
	memoryGit(t, primary.Root, "commit", "-qm", "seed")
	linked := filepath.Join(t.TempDir(), "linked")
	memoryGit(t, primary.Root, "worktree", "add", "--detach", linked)
	alias := &memorySource{ID: "reference", Kind: "git", Root: linked}
	name := memoryConfig(t, primary)
	before := sourceSnapshot(t, name)
	raw, _ := json.Marshal(alias)
	sourceCommand(t, name, false, "", "add", string(raw))
	if !before.current() {
		t.Fatal("published conflicting add")
	}
	for _, sources := range [][]*memorySource{{primary, alias}, {alias, primary}} {
		name = memoryConfig(t, sources...)
		if _, err := loadMemory(t.Context(), name); err == nil {
			t.Fatal("enabled linked alias")
		}
		sourceCommand(t, name, true, "", "disable", "reference")
		sourceCommand(t, name, false, "", "enable", "reference")
		if sourceSnapshot(t, name).lookup("") != nil {
			t.Fatal("published conflicting enable")
		}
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
	for _, pair := range [][2]string{{a, b}, {b, a}} {
		name := memoryConfig(t, &memorySource{ID: "a", Kind: "directory", Root: pair[0]}, &memorySource{ID: "b", Kind: "directory", Root: pair[1]})
		sourceCommand(t, name, true, "", "list")
		if len(sourceSnapshot(t, name).lookup("").sources) != 2 {
			t.Fatal("lost distinct roots")
		}
	}
}

func TestMemoryOfflineConflictWithdrawal(t *testing.T) {
	root := t.TempDir()
	offline := &memorySource{ID: "away", Kind: "directory", Root: filepath.Join(root, "offline"), Disabled: true}
	other := &memorySource{ID: "other", Kind: "directory", Root: root}
	for _, sources := range [][]*memorySource{{offline, other}, {other, offline}} {
		name := memoryConfig(t, sources...)
		if _, err := loadMemory(t.Context(), name); err == nil {
			t.Fatal("allowed overlapping roots")
		}
		sourceCommand(t, name, true, "", "list")
		sourceCommand(t, name, true, "", "disable", "other")
		sourceCommand(t, name, true, "", "remove", "away")
		r := sourceSnapshot(t, name)
		if len(r.Sources) != 1 || r.Sources[0].ID != "other" || !r.Sources[0].Disabled || r.lookup("") != nil {
			t.Fatal("withdrawal failed")
		}
	}
}

func TestMemoryReservationPhysicalAliases(t *testing.T) {
	parent := t.TempDir()
	real := filepath.Join(parent, "real")
	child := filepath.Join(real, "child")
	if err := os.MkdirAll(child, 0700); err != nil {
		t.Fatal(err)
	}
	alias := filepath.Join(parent, "alternate")
	if err := os.Symlink(real, alias); err != nil {
		t.Skipf("directory symlink unavailable: %v", err)
	}
	// Git can return a different spelling of a worktree. Feed the alias
	// directly to the reservation check before any source canonicalization.
	for _, pair := range [][2]string{{alias, real}, {alias, child}, {filepath.Join(alias, "child"), real}} {
		active := &memorySource{Root: pair[0]}
		disabled := &memorySource{Root: pair[1], Disabled: true}
		for _, sources := range [][]*memorySource{{active, disabled}, {disabled, active}} {
			if (&memoryRegistry{Sources: sources}).reservationsValid(t.Context()) {
				t.Fatal("missed alias", pair)
			}
			active.Disabled = true
			if (&memoryRegistry{Sources: sources}).reservationsValid(t.Context()) {
				t.Fatal("missed disabled alias", pair)
			}
			active.Disabled = false
		}
	}
}

func TestMemoryReservationCaseVariants(t *testing.T) {
	parent := t.TempDir()
	root := filepath.Join(parent, "Notes")
	alternate := filepath.Join(parent, "notes")
	if err := os.MkdirAll(filepath.Join(root, "child"), 0700); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(alternate); os.IsNotExist(err) {
		t.Skip("case-sensitive filesystem")
	} else if err != nil {
		t.Fatal(err)
	}
	for _, pair := range [][2]string{{root, alternate}, {filepath.Join(root, "child"), alternate}, {root, filepath.Join(alternate, "child")}} {
		active := &memorySource{ID: "active", Kind: "directory", Root: pair[0]}
		disabled := &memorySource{ID: "offline", Kind: "directory", Root: pair[1], Disabled: true}
		for _, sources := range [][]*memorySource{{active, disabled}, {disabled, active}} {
			if _, err := loadMemory(t.Context(), memoryConfig(t, sources...)); err == nil {
				t.Fatal("missed case alias", pair)
			}
		}
	}
}
