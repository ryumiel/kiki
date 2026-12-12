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
	sourceCommand(t, name, false, "text", "create", "b", "initial", "new.md", "new")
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

func TestMemoryPendingPolicy(t *testing.T) {
	for _, args := range [][]string{{"disable", "a"}, {"permission", "a", "read_only"}, {"remove", "a"}} {
		a := memoryStation(t, "a", "first")
		a.Permission = "read_write"
		name := memoryConfig(t, a)
		pending := sourceSnapshot(t, name)
		in := beforeRead(func() { sourceCommand(t, name, true, "", args...) })
		if err := ManageSources(t.Context(), name, []string{"create", "a", "initial", "new.md", "new"}, in, io.Discard); err == nil {
			t.Fatal("stale create")
		}
		if _, err := os.Stat(filepath.Join(a.Root, "new.md")); !os.IsNotExist(err) {
			t.Fatal("created file")
		}
		if err := pending.commit(t.Context(), func() error { t.Fatal("stale commit"); return nil }); err == nil {
			t.Fatal("stale policy")
		}
		sourceCommand(t, name, false, "retry", "create", "a", "initial", "new.md", "new")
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
	sourceCommand(t, name, true, "more", "create", "guide", "initial", "next.md", "new")
	if memoryGit(t, a.Root, "rev-parse", "HEAD") != head || memoryGit(t, a.Root, "status", "--porcelain") != "?? next.md" {
		t.Fatal("Git publication or unexpected changes")
	}
}
