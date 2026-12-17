package voice

import (
	"bytes"
	"context"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

func sourceCommand(t *testing.T, name string, ok bool, input string, args ...string) string {
	t.Helper()
	return sourceCommandContext(t, t.Context(), name, ok, input, args...)
}

func sourceCommandContext(t *testing.T, ctx context.Context, name string, ok bool, input string, args ...string) string {
	t.Helper()
	var out bytes.Buffer
	err := sources.Manage(ctx, name, args, strings.NewReader(input), &out, memory.Storage{})
	if (err == nil) != ok {
		t.Fatalf("%v: %v", args, err)
	}
	return out.String()
}

// A command's revision token comes from registration bytes. The command
// itself still binds and verifies the selected checkout through memory.Storage.
func commandRegistration(t *testing.T, name string) *sources.Registry {
	t.Helper()
	r, err := sources.Read(name)
	if err != nil {
		t.Fatal(err)
	}
	return r
}

// Only supply the Git observations. Registration, access checks, working
// file reads, protection checks and replacement use the actual filesystem.
func (g *gitRequests) openSources(name string, pins map[string]string) *memory.Registry {
	g.t.Helper()
	for _, src := range commandRegistration(g.t, name).Sources {
		if !src.Disabled {
			oid, ok := pins[src.ID]
			if !ok {
				g.t.Fatal("unexpected active registration", src.ID)
			}
			root := gitCheckoutPath(g.t, src.Root)
			g.Bind(root, src.Branch)
			g.Tip(root, src.Branch, oid, 1)
		}
	}
	r, err := loadMemory(g.context(), name)
	if err != nil {
		g.t.Fatal(err)
	}
	g.Check()
	return r
}

func (g *gitRequests) editChecks(root, pin string, n int) {
	g.Bind(root, "main")
	g.workingChecks(root, pin, n)
}

func (g *gitRequests) workingChecks(root, pin string, n int) {
	if n != 0 {
		g.Repository(root, n)
		g.Tip(root, "main", pin, n)
		g.Expect(root, n, "refs/heads/main\n", "symbolic-ref", "--quiet", "--no-recurse", "HEAD")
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
	g.Expect(a.Root, 1, "commit\n", "cat-file", "-t", pins[a.ID])
	g.Expect(b.Root, 4, "commit\n", "cat-file", "-t", pins[b.ID])
	ctx, cancel := context.WithCancel(g.context())
	s := &voiceService{config: serviceConfig{mode: "general"}, ctx: ctx, events: make(chan any), memory: r}
	ticks := make(chan time.Time)
	done := make(chan struct{})
	go func() { defer close(done); s.watchMemoryTicks(r, ticks) }()
	defer func() { cancel(); <-done }()
	for _, id := range []string{"", "tour", "other", ""} {
		s.activities.selection.ID = id
		turn := s.admitMemory(&inputLease{})
		if id == "other" && turn != nil || id == "tour" && (turn == nil || turn.lookup.Sources()[0].ID != "a") || id == "" && (turn == nil || turn.lookup.Sources()[0].ID != "b") {
			t.Fatal("scope widened", id)
		}
		s.expireMemoryActivity()
	}
	if !r.IsCurrent() {
		t.Fatal("activity mutated registration")
	}
	g.Check()
	g.Bind(b.Root, "main")
	g.Expect(b.Root, 2, "commit\n", "cat-file", "-t", pins[b.ID])
	sourceCommandContext(t, g.context(), name, true, "", "disable", "a")
	ticks <- time.Time{}
	event := <-s.events
	current := event.(*memory.Registry)
	if !current.IsCurrent() || current.Lookup("tour") != nil || current.Lookup("") == nil {
		t.Fatal("reload")
	}

}
