package voice

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"testing/synctest"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
	bolt "go.etcd.io/bbolt"
)

var primaryStation = stationCopies("personal", "red bench")

func primaryFixture(t *testing.T) *memorySource {
	t.Helper()
	p := primaryStation(t)
	p.Kind = "primary"
	return p
}

func freshPrimaryFixture(t *testing.T) *memorySource {
	t.Helper()
	p := memoryStation(t, "personal", "red bench")
	p.Kind, p.Branch = "primary", "main"
	return p
}

func primarySearch(t *testing.T, r *memoryRegistry, query string, want int) *memoryTurn {
	t.Helper()
	r.Limits.Millis = 60000
	return checkedSearch(t, r.lookup(""), query, want)
}

func checkedSearch(t *testing.T, m *memoryLookup, query string, want int) *memoryTurn {
	t.Helper()
	r := m.registry
	out := m.call(t.Context(), "memory_search", `{"query":"`+query+`"}`)
	turn := &memoryTurn{scope: &memoryScope{registry: r}, lookup: m}
	if !turn.bindSources() || !m.verifyReply(t.Context(), out) || len(m.hits) != want || want > 0 && m.hits[0].source == nil {
		t.Fatalf("search %s: %v", query, out)
	}
	return turn
}

func TestMemoryIndependentRegistrations(t *testing.T) {
	g := newGitRequests(t)
	base := strings.Repeat("a", 40)
	p := stationFiles(t, "personal", "red bench")
	p.Kind, p.Permission = "primary", "read_write"
	gitDirectory(t, p)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	other := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root, Activity: "tour", Permission: "read_write"}}
	pins := map[string]string{p.ID: base, other.ID: base}
	r := g.openSources(memoryConfig(t, p, other), pins)
	g.search(p.Root, base, true, guide)
	old := primarySearch(t, r, "bench", 1)
	g.repository(p.Root, 2)
	g.expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	g.document(p.Root, base, guide)
	delayed := old.lookup.call(t.Context(), "memory_read", `{"match":1}`)
	if delayed["text"] == nil {
		t.Fatal("initial read")
	}
	p.Disabled = true
	// Replace the registration without changing its checkout or commit.
	replacement := memoryConfig(t, p, other)
	if err := os.Rename(replacement, r.Path()); err != nil {
		t.Fatal(err)
	}
	next := g.openSources(r.Path(), pins)
	if old.scope.valid() || old.lookup.verifyReply(t.Context(), delayed) || delayed["text"] != nil || old.lookup.call(t.Context(), "memory_read", `{"match":1}`)["text"] != nil {
		t.Fatal("old Primary result survived policy change")
	}
	if next.lookup("") != nil || !next.Sources[0].Disabled || next.Sources[0].Permission != "read_write" || next.Sources[1].maintainable() {
		t.Fatal("wrong grant")
	}
	next.Limits.Millis = 60000
	g.search(p.Root, base, false, guide)
	g.repository(p.Root, 2)
	g.expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	g.document(p.Root, base, guide)
	m := next.lookup("tour")
	if out := m.call(t.Context(), "memory_read", `{"match":1}`); out["text"] != nil {
		t.Fatal("old handle accepted")
	}
	m.call(t.Context(), "memory_search", `{"query":"bench"}`)
	if len(m.hits) != 1 || m.hits[0].Source != "notes" || m.hits[0].Generation == old.lookup.hits[0].Generation {
		t.Fatal("wrong provenance")
	}
	if out := m.call(t.Context(), "memory_read", `{"match":1}`); out["text"] != "red bench" {
		t.Fatal(out)
	}
}

func TestMemoryIndependentWorktree(t *testing.T) {
	g := newGitRequests(t)
	p := stationFiles(t, "personal", "red bench")
	p.Kind, p.Disabled = "primary", true
	other := stationFiles(t, "notes", "red bench")
	gitDirectory(t, p)
	gitDirectory(t, other)
	path := other.Root
	pin := strings.Repeat("a", 40)
	pins := map[string]string{other.ID: pin}
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	r := g.openSources(memoryConfig(t, p, other), pins)
	g.search(path, pin, true, guide)
	turn := primarySearch(t, r, "bench", 1)
	moved := filepath.Join(t.TempDir(), "moved")
	if err := os.Rename(path, moved); err != nil {
		t.Fatal(err)
	}
	if out := turn.lookup.call(t.Context(), "memory_read", `{"match":1}`); out["text"] != nil {
		t.Fatal("moved source reused")
	}
	other.Root = moved
	next := g.openSources(memoryConfig(t, p, other), pins)
	g.search(gitCheckoutPath(t, moved), pin, true, guide)
	primarySearch(t, next, "bench", 1)
}

func TestMemoryIndependentReconnect(t *testing.T) {
	g := newGitRequests(t)
	s := stationFiles(t, "personal", "red bench")
	gitDirectory(t, s)
	base := strings.Repeat("a", 40)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	pins := map[string]string{s.ID: base}
	path := filepath.Join(t.TempDir(), "offline")
	p := &memorySource{SourceRef: &sources.SourceRef{ID: "away", Kind: "primary", Disabled: true, Root: path, Branch: "main"}}
	r := g.openSources(memoryConfig(t, p, s), pins)
	if len(r.overlaps) != 0 {
		t.Fatal("unrelated offline warning")
	}
	g.search(s.Root, base, true, guide)
	turn := primarySearch(t, r, "bench", 1)
	g.read(s.Root, base, guide)
	delayed := turn.lookup.call(t.Context(), "memory_read", `{"match":1}`)
	if err := os.Mkdir(path, 0700); err != nil {
		t.Fatal(err)
	}
	linkedPointer(t, path, filepath.Join(s.Root, ".git"))
	if !turn.scope.valid() || !turn.lookup.verifyReply(t.Context(), delayed) || delayed["text"] != "red bench" {
		t.Fatal("disabled root revoked independent read")
	}
	g.search(s.Root, base, true, guide)
	primarySearch(t, r, "bench", 1)
	if len(r.overlaps) != 0 || len(g.openSources(memoryConfig(t, p, s), pins).overlaps) != 1 {
		t.Fatal("warning was not registration-only")
	}
	if err := os.Rename(path, filepath.Join(t.TempDir(), "away")); err != nil {
		t.Fatal(err)
	}
	g.search(s.Root, base, true, guide)
	primarySearch(t, r, "bench", 1)
	if !turn.scope.valid() {
		t.Fatal("disabled move changed enabled grant")
	}
	if err := os.Symlink(s.Root, path); err != nil {
		t.Skip(err)
	}
	if len(g.openSources(memoryConfig(t, p, s), pins).overlaps) != 1 {
		t.Fatal("alias not detected")
	}
	g.search(s.Root, base, true, guide)
	primarySearch(t, r, "bench", 1)
}

func TestMemorySharedPending(t *testing.T) {
	g := newGitRequests(t)
	p := stationFiles(t, "personal", "red bench")
	p.Kind, p.Permission = "primary", "read_write"
	gitDirectory(t, p)
	base := strings.Repeat("a", 40)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	ref := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root}}
	pins := map[string]string{p.ID: base, ref.ID: base}
	r := g.openSources(memoryConfig(t, p, ref), pins)
	r.Limits.Millis = 60000
	g.expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	g.enumerate(p.Root, base, true, guide)
	m := r.lookup("")
	out := m.call(t.Context(), "memory_search", `{"query":"bench","source":"notes"}`)
	turn := &memoryTurn{scope: &memoryScope{registry: r}, lookup: m}
	if !turn.bindSources() || !m.verifyReply(t.Context(), out) || len(m.hits) != 1 || m.hits[0].Source != "notes" {
		t.Fatal(out)
	}
	g.repository(p.Root, 2)
	g.expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	g.document(p.Root, base, guide)
	delayed := m.call(t.Context(), "memory_read", `{"match":1}`)
	if delayed["text"] != "red bench" || delayed["citation"] == nil {
		t.Fatal("missing original reply", delayed)
	}
	g.withdrawalInput(p.Root, base, guide)
	if _, err := r.Sources[0].withdraw(t.Context(), base, "guide.md", ""); err != nil {
		t.Fatal(err)
	}
	p.Disabled = true
	if turn.scope.valid() || m.verifyReply(t.Context(), delayed) || delayed["text"] != nil {
		t.Fatal("pending withdrawal replayed through shared checkout")
	}
	fresh := g.openSources(memoryConfig(t, p, ref), pins)
	g.search(p.Root, base, false, guide)
	g.expect(p.Root, 1, guide.blob+"\n", "hash-object", "--stdin").input = guide.text
	primarySearch(t, fresh, "bench", 0)
}

func TestMemoryInterruptedGeneration(t *testing.T) {
	t.Run("cancel", func(t *testing.T) { checkInterruptedGeneration(t, "cancel") })
	t.Run("disable", func(t *testing.T) { checkInterruptedGeneration(t, "disable") })
	t.Run("write-failure", func(t *testing.T) { checkInterruptedGeneration(t, "write-failure") })
}

func checkInterruptedGeneration(t *testing.T, mode string) {
	disable := mode == "disable"
	fail := mode == "write-failure"
	p := stationFiles(t, "personal", "red bench")
	p.Kind, p.Permission = "primary", "read_write"
	gitDirectory(t, p)
	root := p.Root
	memoryWrite(t, filepath.Join(root, "park.md"), "park bench")
	ref := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: root, Activity: "tour"}}
	base, clean := strings.Repeat("a", 40), strings.Repeat("c", 40)
	guide := gitDocument{"guide.md", strings.Repeat("b", 40), initialGuide}
	park := gitDocument{"park.md", strings.Repeat("f", 40), "park bench"}
	edited := editedGuide()
	g := newGitRequests(t)
	start := func(name string) *memoryRegistry {
		t.Helper()
		g.bind(root, "main")
		g.bind(root, "main")
		reg, err := loadMemory(g.context(), name)
		if err != nil {
			t.Fatal(err)
		}
		g.check()
		return reg
	}
	g.tip(root, "main", base, 2)
	r := start(memoryConfig(t, p, ref))
	s := r.Sources[0]
	r.Limits.Millis = 60000
	g.search(root, base, true, guide, park)
	before := primarySearch(t, r, "red bench", 1)
	if before.lookup.hits[0].Path != "guide.md" {
		t.Fatal("wrong initial guide")
	}
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	g.search(root, base, false, guide, park)
	old := r.lookup("tour")
	old.call(t.Context(), "memory_search", `{"source":"notes","query":"red bench"}`)
	if len(old.hits) != 1 {
		t.Fatal("missing initial Secondary result")
	}
	original := r.Sources[1].baseline.Load().commit
	if original != base {
		t.Fatal("unexpected original pin")
	}
	g.check()
	g.withdrawGuide(s, base, clean, guide, edited)
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	check := func(reg *memoryRegistry, disabled, restarted bool) {
		// Before restart the Secondary still exposes the original blob,
		// so its visible text must be filtered through the pending marker.
		if !disabled {
			g.search(root, clean, true, edited, park)
			for _, d := range []gitDocument{edited, park} {
				g.expect(root, 1, d.blob+"\n", "hash-object", "--stdin").input = d.text
			}
			g.expect(root, 1, "commit\n", "cat-file", "-t", clean)
		}
		if restarted {
			g.search(root, clean, true, edited, park)
			for _, d := range []gitDocument{edited, park} {
				g.expect(root, 1, d.blob+"\n", "hash-object", "--stdin").input = d.text
			}
		} else {
			g.search(root, base, true, guide, park)
			g.masked(root, guide, park)
		}
		t.Helper()
		if disabled {
			if len(reg.snapshot(t.Context(), "")) != 0 {
				t.Fatal("disabled Primary readable")
			}
		} else {
			// Both documents contain "bench". Only the unrelated path may survive.
			hit := primarySearch(t, reg, "bench", 1).lookup.hits[0]
			if hit.source != reg.Sources[0] || hit.Path != "park.md" {
				t.Fatal(hit)
			}
		}
		m := reg.lookup("tour")
		out := m.call(t.Context(), "memory_search", `{"source":"notes","query":"bench"}`)
		if len(m.hits) != 1 || !m.verifyReply(t.Context(), out) || m.hits[0].source != reg.Sources[1] || m.hits[0].Path != "park.md" {
			t.Fatal("expected only the independent Secondary path", out)
		}
		if before.scope.valid() || old.call(t.Context(), "memory_read", `{"match":1}`)["text"] != nil {
			t.Fatal("withdrawn note or old handle revived")
		}
	}
	scope := &memoryScope{registry: r}
	generationPath := filepath.Join(s.common, recoveryGenerationName)
	pins := func() {
		for _, oid := range []string{base, clean} {
			g.expect(root, 1, "commit\n", "cat-file", "-t", oid)
		}
	}
	// Capture the pin after the local commit but before attempting recovery.
	if fail {
		pins()
		pin, ok := r.snapshot(t.Context(), "tour")[r.Sources[1]]
		if !ok {
			t.Fatal("missing Secondary before generation change")
		}
		scope.retainReference(pin)
	}
	s.primary.checkpoint = func(step string) {
		if step == "generation-prepared" && fail {
			// A directory at the destination makes the generation rename fail.
			if err := os.Mkdir(generationPath, 0700); err != nil {
				t.Fatal(err)
			}
		}
		if step == "generation-written" {
			check(r, false, false)
			if disable {
				sourceCommand(t, r.Path(), true, "", "disable", s.ID)
			}

			cancel()
		}
	}
	tree := edited.entry() + park.entry()
	g.replayWithdrawal(root, base, clean, tree)
	g.tip(root, "main", clean, 1)
	if !fail && !disable {
		g.tip(root, "main", clean, 1)
	}
	replayWithdrawal(t, ctx, s, "committed_reconciliation_pending")
	if !fail && ctx.Err() == nil {
		t.Fatal("missed interruption")
	}
	g.check()
	if fail {
		if err := os.Remove(generationPath); err != nil {
			t.Fatal(err)
		}
		check(r, false, false)
		pins()
		if scope.references.Load() == nil || !scope.reusable(r.snapshot(t.Context(), "tour")) {
			t.Fatal("failed generation write discarded unchanged Secondary scope")
		}
		return
	}
	if disable {
		g.bind(root, "main")
		next, err := reloadMemory(g.context(), r.Path(), r)
		if err != nil {
			t.Fatal(err)
		}
		check(next, true, false)
		return
	}
	check(r, false, false)
	if r.Sources[1].baseline.Load().commit != original {
		t.Fatal("advanced a retained Secondary")
	}
	g.check()
	// The generation was written before cancellation. Neither registration
	// may replay an old-generation receipt or drop the masking marker.
	g.tip(root, "main", clean, 2)
	restarted := start(r.Path())
	if pin := restarted.Sources[1].baseline.Load(); restarted.Sources[0].unblocked() || pin == nil || pin.commit != clean {
		t.Fatal("lost mask or restarted pin")
	}
	check(restarted, false, true)
	w, err := s.pending()
	if err != nil {
		t.Fatal(err)
	}
	replace := func(change primaryWithdrawal) {
		data, err := json.Marshal(change.record())
		if err != nil {
			t.Fatal(err)
		}
		memoryWrite(t, filepath.Join(s.common, pendingName), string(data))
	}
	pins()
	pending, ok := r.snapshot(t.Context(), "tour")[r.Sources[1]]
	if !ok || !pending.valid() {
		t.Fatal("missing pending reference")
	}
	other := w
	other.Path = "other.md"
	replace(other)
	pins()
	if pending.valid() || len(r.snapshot(t.Context(), "tour")) != 0 {
		t.Fatal("binding reused under a different path")
	}
	other = w
	other.Branch = "other"
	replace(other)
	pins()
	if pending.valid() || len(r.snapshot(t.Context(), "tour")) != 0 {
		t.Fatal("binding reused under a different withdrawal")
	}
	replace(w)
	if err := s.advanceRecoveryGeneration(newConversationID()); err != nil {
		t.Fatal(err)
	}
	if pending.valid() || len(r.snapshot(t.Context(), "tour")) != 0 {
		t.Fatal("binding reused under a different generation")
	}
}

func TestMemoryReconciledSecondary(t *testing.T) {
	g := newGitRequests(t)
	base, clean := strings.Repeat("a", 40), strings.Repeat("b", 40)
	p := stationFiles(t, "personal", "red bench")
	p.Kind, p.Permission = "primary", "read_write"
	gitDirectory(t, p)
	ref := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root, Activity: "tour"}}
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	park := gitDocument{"park.md", strings.Repeat("2", 40), "park"}
	memoryWrite(t, filepath.Join(p.Root, park.path), park.text)
	r := g.openSources(memoryConfig(t, p, ref), map[string]string{p.ID: base, ref.ID: base})
	g.expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	r.Limits.Millis = 60000
	service := &voiceService{memory: r}
	service.config.mode = "general"
	service.activities.selection.ID = "tour"
	turn := service.admitMemory(&inputLease{})
	m := turn.lookup
	notes := r.Sources[1]
	g.enumerate(p.Root, base, true, guide, park)
	out := m.call(t.Context(), "memory_search", `{"source":"notes","query":"bench"}`)
	if !turn.bindSources() || !m.verifyReply(t.Context(), out) || out["partial"] == true || len(m.hits) != 1 || m.hits[0].source != notes || m.hits[0].Path != "guide.md" {
		t.Fatal(out)
	}
	g.repository(p.Root, 2)
	g.expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	g.document(p.Root, base, guide)
	delayed := m.call(t.Context(), "memory_read", `{"match":1}`)
	provider := providerAction{dispatch: &providerDispatch{inherited: turn.scope}}
	if !provider.memoryValid() || delayed["text"] == nil {
		t.Fatal("initial answer")
	}
	src := r.Sources[0]
	g.withdrawalInput(p.Root, base, guide)
	w, err := src.withdraw(t.Context(), base, guide.path, "")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.Remove(filepath.Join(p.Root, guide.path)); err != nil {
		t.Fatal(err)
	}
	g.checkTree(p.Root, base, clean, park.entry())
	g.tip(p.Root, "main", clean, 2)
	if err := src.reconcile(t.Context(), w, clean); err != nil {
		t.Fatal(err)
	}
	g.check()
	// No scope or lookup check occurred during the entire hold.
	if provider.memoryValid() || turn.scope.valid() || m.verifyReply(t.Context(), delayed) || delayed["text"] != nil {
		t.Fatal("old answer revived")
	}
	g.expect(p.Root, 2, "commit\n", "cat-file", "-t", clean)
	g.enumerate(p.Root, clean, false, park)
	g.enumerate(p.Root, clean, true, park)
	fresh := service.admitMemory(&inputLease{})
	if fresh == nil || fresh.scope == turn.scope || !fresh.scope.valid() {
		t.Fatal("expired Activity scope reused")
	}
	result := fresh.lookup.call(t.Context(), "memory_search", `{"source":"notes","query":"bench"}`)
	if !fresh.bindSources() || !fresh.lookup.verifyReply(t.Context(), result) || len(fresh.lookup.hits) != 0 {
		t.Fatal("fresh Activity lookup failed")
	}
	result = fresh.lookup.call(t.Context(), "memory_search", `{"source":"notes","query":"park"}`)
	if !fresh.lookup.verifyReply(t.Context(), result) || len(fresh.lookup.hits) != 1 {
		t.Fatal("unrelated note unavailable after reconciliation", result)
	}
}

func TestMemoryWorktreeLocalHead(t *testing.T) {
	g := newGitRequests(t)
	src := stationFiles(t, "notes", "red bench")
	gitDirectory(t, src)
	root := src.Root
	pin := strings.Repeat("a", 40)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	// Resolve only refs/heads/main, even with a checkout-local HEAD.
	head := filepath.Join(root, ".git", "refs", "worktree", "memory")
	if err := os.MkdirAll(filepath.Dir(head), 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, head, pin+"\n")
	memoryWrite(t, filepath.Join(root, ".git", "HEAD"), "ref: refs/worktree/memory\n")
	r := g.openSources(memoryConfig(t, src), map[string]string{src.ID: pin})
	g.search(root, pin, true, guide)
	g.read(root, pin, guide)
	turn := primarySearch(t, r, "bench", 1)
	out := turn.lookup.call(t.Context(), "memory_read", `{"match":1}`)
	if !turn.lookup.verifyReply(t.Context(), out) || out["text"] == nil || len(*turn.scope.references.Load()) != 1 {
		t.Fatal("repeated read lost or duplicated dependency", out)
	}
	memoryWrite(t, head, strings.Repeat("b", 40)+"\n")
	g.expect(root, 1, "commit\n", "cat-file", "-t", pin)
	g.search(root, pin, true, guide)
	if !turn.scope.valid() || !turn.scope.reusable(r.snapshot(t.Context(), "")) {
		t.Fatal("worktree ref refresh")
	}
	primarySearch(t, r, "bench", 1)
}

func TestMemoryRecoveryStoreIdentity(t *testing.T) {
	g := newGitRequests(t)
	base := strings.Repeat("a", 40)
	p := stationFiles(t, "personal", "red bench")
	p.Kind = "primary"
	gitDirectory(t, p)
	r := g.openSources(memoryConfig(t, p), map[string]string{p.ID: base})
	lookup := func() *memoryTurn {
		g.search(p.Root, base, true, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
		return primarySearch(t, r, "bench", 1)
	}
	turn, other := lookup(), lookup()
	dir := filepath.Join(p.Root, ".git")
	if err := os.Rename(dir, filepath.Join(p.Root, "detached-store")); err != nil {
		t.Fatal(err)
	}
	if turn.scope.valid() {
		t.Fatal("missing recovery store accepted")
	}
	if err := os.Mkdir(dir, 0700); err != nil {
		t.Fatal(err)
	}
	if other.scope.valid() {
		t.Fatal("replacement recovery store accepted")
	}
}

func TestMemoryIncompleteSearch(t *testing.T) {
	t.Parallel()
	p := stationFiles(t, "personal", "invalid")
	p.Kind = "primary"
	r := decisionRegistry(t, p, stationFiles(t, "green", "green bench"))
	m, _ := guideLookup(t, r, "", "\xff", "green bench")
	out := m.call(t.Context(), "memory_search", `{"query":"bench"}`)
	turn := &memoryTurn{scope: &memoryScope{registry: r}, lookup: m}
	if !turn.bindSources() || !m.verifyReply(t.Context(), out) || out["partial"] != true || len(m.hits) != 1 || m.hits[0].Source != "green" {
		t.Fatal(out)
	}
	memoryWrite(t, filepath.Join(p.Root, ".git", pendingName), "pending")
	if !turn.scope.valid() || len(*turn.scope.references.Load()) != 1 || (*turn.scope.references.Load())[0].source.ID != "green" {
		t.Fatal("incomplete source invalidated independent hit")
	}
}

func TestMemoryIndependentPartialTurn(t *testing.T) {
	t.Parallel()
	for _, scenario := range []string{"offline", "store changed"} {
		t.Run(scenario, func(t *testing.T) {
			g := newGitRequests(t)
			base, pin := strings.Repeat("a", 40), strings.Repeat("b", 40)
			p := stationFiles(t, "personal", "red bench")
			p.Kind = "primary"
			green := stationFiles(t, "green", "green bench")
			gitDirectory(t, p)
			gitDirectory(t, green)
			r := g.openSources(memoryConfig(t, p, green), map[string]string{p.ID: base, green.ID: pin})
			r.Limits.Millis = 60000
			g.search(p.Root, base, false, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
			g.search(green.Root, pin, true, gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\ngreen bench\n"})
			m := r.lookup("")
			a, b := r.Sources[0], r.Sources[1]
			out := m.call(t.Context(), "memory_search", `{"query":"bench"}`)
			if len(m.hits) != 2 || m.hits[0].source != a || m.hits[1].source != b || out["partial"] == true {
				t.Fatal(out)
			}
			if scenario == "offline" {
				if err := os.Rename(p.Root, p.Root+"-offline"); err != nil {
					t.Fatal(err)
				}
				t.Cleanup(func() {
					if err := os.Rename(p.Root+"-offline", p.Root); err != nil {
						t.Error(err)
					}
				})
			} else {
				common := filepath.Join(p.Root, ".git")
				info := filepath.Join(common, "objects", "info")
				if err := os.MkdirAll(info, 0700); err != nil {
					t.Fatal(err)
				}
				memoryWrite(t, filepath.Join(info, "alternates"), "")
				g.expect(p.Root, 1, common+"\n"+common+"\n", "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir")
			}
			turn := &memoryTurn{scope: &memoryScope{registry: r}, lookup: m}
			if !turn.bindSources() || !m.verifyReply(t.Context(), out) || !turn.scope.valid() || out["partial"] != true {
				t.Fatal(out)
			}
			hits := out["matches"].([]memoryHit)
			if len(hits) != 1 || hits[0].Source != "green" || m.hits[0] != (memoryHit{}) || len(*turn.scope.references.Load()) != 1 || (*turn.scope.references.Load())[0].source.ID != "green" {
				t.Fatal(hits)
			}
		})
	}
}

func TestMemoryPinnedTurn(t *testing.T) {
	g := newGitRequests(t)
	p := stationFiles(t, "personal", "red bench")
	p.Kind = "primary"
	gitDirectory(t, p)
	notes := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root}}
	name := memoryConfig(t, p, notes)
	base, external := strings.Repeat("a", 40), strings.Repeat("b", 40)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	r := g.openSources(name, map[string]string{p.ID: base, notes.ID: base})
	r.Limits.Millis = 60000
	g.search(p.Root, base, true, guide)
	g.search(p.Root, base, true, guide)
	pins := r.snapshot(t.Context(), "")
	update := func(text string) {
		memoryWrite(t, filepath.Join(p.Root, "guide.md"), text)
	}
	update("external edit")
	service := &voiceService{memory: r, config: serviceConfig{mode: "general"}}
	turn := service.admitMemory(&inputLease{memoryPins: pins})
	m := turn.lookup
	out := m.call(t.Context(), "memory_search", `{"query":"bench"}`)
	update("supporting task")
	if !turn.bindSources() || !m.verifyReply(t.Context(), out) || len(m.hits) != 2 {
		t.Fatal(out)
	}
	for i, h := range m.hits {
		if h.Version != base {
			t.Fatal("mixed revisions", h)
		}
		g.read(p.Root, base, guide)
		read := m.call(t.Context(), "memory_read", fmt.Sprintf(`{"match":%d}`, i+1))
		update(fmt.Sprintf("advance %d", i))
		if !m.verifyReply(t.Context(), read) || read["text"] != "red bench" {
			t.Fatal(read)
		}
	}
	action := providerAction{dispatch: &providerDispatch{inherited: turn.scope}}
	update("queued")
	g.expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	if !action.memoryValid() || !turn.scope.valid() || !turn.scope.reusable(r.snapshot(t.Context(), "")) {
		t.Fatal("wrong delivery or next-turn eligibility")
	}
	g.search(p.Root, base, true, guide)
	g.search(p.Root, base, true, guide)
	primarySearch(t, r, "bench", 2)
	reloaded := g.openSources(name, map[string]string{p.ID: external, notes.ID: external})
	queued := gitDocument{"guide.md", strings.Repeat("2", 40), "queued"}
	g.search(p.Root, external, true, queued)
	g.search(p.Root, external, true, queued)
	primarySearch(t, reloaded, "queued", 2)
}

func TestMemorySecondaryRefStorage(t *testing.T) {
	parallelGitTest(t)
	for _, format := range []string{"reftable", "packed"} {
		t.Run(format, func(t *testing.T) {
			s := stationFiles(t, "notes", "red bench")
			s.Kind = "git"
			if format == "reftable" {
				if err := exec.Command("git", "-C", s.Root, "init", "-q", "-b", "main", "--ref-format=reftable").Run(); err != nil {
					t.Skipf("Git lacks reftable support: %v", err)
				}
			} else {
				memoryGit(t, s.Root, "init", "-q", "-b", "main")
			}
			memoryGit(t, s.Root, "add", "guide.md")
			memoryGit(t, s.Root, "commit", "-qm", "start")
			if format == "packed" {
				sha := memoryGit(t, s.Root, "rev-parse", "HEAD")
				memoryGit(t, s.Root, "pack-refs", "--all")
				var packed strings.Builder
				fmt.Fprintf(&packed, "%s refs/heads/main\n", sha)
				for i := 0; packed.Len() <= 1<<20; i++ {
					fmt.Fprintf(&packed, "%s refs/tags/item%06d\n", sha, i)
				}
				memoryWrite(t, filepath.Join(s.Root, ".git", "packed-refs"), packed.String())
			}
			r := memoryFixture(t, s)
			turn := primarySearch(t, r, "bench", 1)
			memoryGit(t, s.Root, "commit", "--allow-empty", "-qm", "advance")
			if !turn.scope.valid() || !turn.scope.reusable(r.snapshot(t.Context(), "")) {
				t.Fatal("HEAD change timing")
			}
			primarySearch(t, r, "bench", 1)
		})
	}
}

func TestMemoryObservedRevision(t *testing.T) {
	g := newGitRequests(t)
	base, independent := strings.Repeat("a", 40), strings.Repeat("b", 40)
	p := stationFiles(t, "personal", "red bench")
	p.Kind = "primary"
	gitDirectory(t, p)
	notes := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root}}
	other := stationFiles(t, "other", "red bench")
	gitDirectory(t, other)
	r := g.openSources(memoryConfig(t, p, notes, other), map[string]string{p.ID: base, notes.ID: base, other.ID: independent})
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	// Snapshots may verify commits but may never resolve a newer branch
	// tip after registration, even when the files no longer match.
	snapshot := func() {
		g.expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
		g.expect(other.Root, 1, "commit\n", "cat-file", "-t", independent)
	}
	snapshot()
	g.enumerate(p.Root, base, true, guide)
	r.Limits.Millis = 60000
	lookup := r.lookup("")
	result := lookup.call(t.Context(), "memory_search", `{"source":"notes","query":"bench"}`)
	turn := &memoryTurn{scope: &memoryScope{registry: r}, lookup: lookup}
	if !turn.bindSources() || !lookup.verifyReply(t.Context(), result) || len(lookup.hits) != 1 || len(*turn.scope.references.Load()) != 1 {
		t.Fatal(result)
	}
	memoryWrite(t, filepath.Join(other.Root, "guide.md"), "unrelated")
	snapshot()
	if !turn.scope.reusable(r.snapshot(t.Context(), "")) {
		t.Fatal("unrelated checkout invalidated result")
	}
	if err := os.Remove(filepath.Join(p.Root, "guide.md")); err != nil {
		t.Fatal(err)
	}
	snapshot()
	if !turn.scope.valid() || !turn.scope.reusable(r.snapshot(t.Context(), "")) {
		t.Fatal("stale Secondary answer")
	}
	snapshot()
	g.enumerate(p.Root, base, false, guide)
	fresh := r.lookup("")
	fresh.call(t.Context(), "memory_search", `{"source":"notes","query":"bench"}`)
	if len(fresh.hits) != 1 || fresh.hits[0].Version != base || fresh.hits[0].Source != notes.ID {
		t.Fatal("external deletion changed the pinned revision")
	}
}

func TestMemoryReconciledRewind(t *testing.T) {
	g := newGitRequests(t)
	base, clean := strings.Repeat("a", 40), strings.Repeat("b", 40)
	r := g.primary(base)
	src := r.Sources[0]
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	g.search(src.Root, base, true, guide)
	turn := primarySearch(t, r, "bench", 1)
	g.repository(src.Root, 2)
	g.expect(src.Root, 2, "commit\n", "cat-file", "-t", base)
	g.document(src.Root, base, guide)
	delayed := turn.lookup.call(t.Context(), "memory_read", `{"match":1}`)
	if delayed["text"] != "red bench" {
		t.Fatal(delayed)
	}
	g.withdrawalInput(src.Root, base, guide)
	w, err := src.withdraw(t.Context(), base, "guide.md", "")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.Remove(filepath.Join(src.Root, guide.path)); err != nil {
		t.Fatal(err)
	}
	g.checkTree(src.Root, base, clean, "")
	g.tip(src.Root, "main", clean, 2)
	if err := src.reconcile(t.Context(), w, clean); err != nil {
		t.Fatal(err)
	}
	g.check()
	// A rewound branch must not be consulted by the live registry.
	// A separate registration sees the old tip, never the old generation.
	g.bind(src.Root, "main")
	g.tip(src.Root, "main", base, 1)
	rewound, err := loadMemory(g.context(), r.Path())
	if err != nil || rewound.Sources[0].baseline.Load().commit != base {
		t.Fatal("rewind not observed", err)
	}
	g.check()
	if turn.scope.valid() || turn.lookup.verifyReply(t.Context(), delayed) || turn.lookup.call(t.Context(), "memory_read", `{"match":1}`)["text"] != nil {
		t.Fatal("old handle or context revived")
	}
	g.search(src.Root, clean, false)
	primarySearch(t, r, "bench", 0)
}

func TestMemoryDetachedSecondary(t *testing.T) {
	g := newGitRequests(t)
	base, clean := strings.Repeat("a", 40), strings.Repeat("b", 40)
	p := stationFiles(t, "personal", "red bench")
	p.Kind, p.Permission = "primary", "read_write"
	s := stationFiles(t, "independent", "red bench")
	gitDirectory(t, p)
	gitDirectory(t, s)
	// A detached checkout still resolves the registration's named branch.
	memoryWrite(t, filepath.Join(s.Root, ".git", "HEAD"), base+"\n")
	r := g.openSources(memoryConfig(t, p, s), map[string]string{p.ID: base, s.ID: base})
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	g.withdrawalInput(p.Root, base, guide)
	w, err := r.Sources[0].withdraw(t.Context(), base, "guide.md", "")
	if err != nil {
		t.Fatal(err)
	}
	g.search(p.Root, base, false, guide)
	g.expect(p.Root, 1, guide.blob+"\n", "hash-object", "--stdin").input = guide.text
	g.search(s.Root, base, true, guide)
	if hit := primarySearch(t, r, "bench", 1).lookup.hits[0]; hit.Source != s.ID || hit.Version != base {
		t.Fatal("wrong pending source", hit)
	}
	if err := os.Remove(filepath.Join(p.Root, "guide.md")); err != nil {
		t.Fatal(err)
	}
	g.checkTree(p.Root, base, clean, "")
	g.tip(p.Root, "main", clean, 2)
	if err := r.Sources[0].reconcile(t.Context(), w, clean); err != nil {
		t.Fatal(err)
	}
	g.search(p.Root, clean, false)
	g.search(s.Root, base, true, guide)
	turn := primarySearch(t, r, "bench", 1)
	if hit := turn.lookup.hits[0]; hit.Source != s.ID || hit.Version != base {
		t.Fatal("incorrect detached provenance")
	}
	if err := os.RemoveAll(filepath.Join(s.Root, ".git")); err != nil {
		t.Fatal(err)
	}
	common := filepath.Join(p.Root, ".git")
	linkedPointer(t, s.Root, common)
	g.expect(s.Root, 1, filepath.Join(common, "worktrees", "other")+"\n"+common+"\n", "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir")
	// The old metadata parent is now a file. Windows treats ENOTDIR as
	// missing metadata. Where it makes the registration unreadable,
	// revision stops before Git, so check linked discovery separately.
	if _, err := os.Lstat(filepath.Join(s.Root, ".git", pendingName)); !os.IsNotExist(err) {
		if !errors.Is(err, syscall.ENOTDIR) {
			t.Fatal("unexpected pending metadata result", err)
		}
		if _, err := r.Sources[1].repository(t.Context()); err != errLinkedMemory {
			t.Fatal("linked repository accepted", err)
		}
	}
	g.expect(p.Root, 1, "commit\n", "cat-file", "-t", clean)
	if _, err := r.Sources[1].revision(t.Context()); err == nil || turn.scope.reusable(r.snapshot(t.Context(), "")) {
		t.Fatal("retargeted clone to linked worktree")
	}
}

func TestMemorySecondaryPointer(t *testing.T) {
	parallelGitTest(t)
	g := newGitRequests(t)
	p := stationFiles(t, "primary", "red bench")
	p.Kind, p.Disabled = "primary", true
	gitDirectory(t, p)
	s := stationFiles(t, "notes", "red bench")
	gitDirectory(t, s)
	s.Disabled = true
	if pairs := g.openSources(memoryConfig(t, p, s), nil).overlaps; len(pairs) != 0 {
		t.Errorf("independent clone warning %v", pairs)
	}
	s.Disabled = false
	pin := strings.Repeat("a", 40)
	r := g.openSources(memoryConfig(t, s), map[string]string{s.ID: pin})
	g.search(s.Root, pin, true, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
	turn := primarySearch(t, r, "bench", 1)
	other := stationFiles(t, "other", "red bench")
	gitDirectory(t, other)
	if err := os.RemoveAll(filepath.Join(s.Root, ".git")); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(s.Root, ".git"), "gitdir: "+filepath.ToSlash(filepath.Join(other.Root, ".git"))+"\n")
	if turn.scope.reusable(turn.scope.registry.snapshot(t.Context(), "")) {
		t.Fatal("retargeted checkout retained")
	}
}

func TestMemorySecondaryListHold(t *testing.T) {
	g := newGitRequests(t)
	pin := strings.Repeat("a", 40)
	p := stationFiles(t, "personal", "red bench")
	gitDirectory(t, p)
	p.Kind = "primary"
	p.Permission = "read_write"
	ref := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root, Activity: "tour"}}
	r := g.openSources(memoryConfig(t, p, ref), map[string]string{p.ID: pin, ref.ID: pin})
	g.expect(p.Root, 2, "commit\n", "cat-file", "-t", pin)
	m := r.lookup("tour")
	out := m.call(t.Context(), "memory_list", "{}")
	if len(out["sources"].([]object)) != 2 {
		t.Fatal(out)
	}
	g.withdrawalInput(p.Root, pin, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
	if _, err := r.Sources[0].withdraw(t.Context(), pin, "guide.md", ""); err != nil {
		t.Fatal(err)
	}
	if !m.verifyReply(t.Context(), out) || out["partial"] != true || len(out["sources"].([]object)) != 0 {
		t.Fatal(out)
	}
	if after := m.call(t.Context(), "memory_list", "{}"); after["partial"] != true || len(after["sources"].([]object)) != 0 {
		t.Fatal(after)
	}
}

func TestMemoryPreparationEnd(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		ctx, cancel := context.WithCancel(t.Context())
		defer cancel()
		conn, client := net.Pipe()
		defer conn.Close()
		defer client.Close()
		s := &voiceService{ctx: ctx, memoryConfigured: true, memory: &memoryRegistry{}, events: make(chan any, 12)}
		go s.readAttachment(&voiceAttachment{conn: conn}, false)
		id := newConversationID()
		if _, err := fmt.Fprintf(client, `{"type":"hello","request_id":1,"version":3}
{"type":"utterance_start","request_id":2,"operation_id":"%s","utterance_id":1,"interruption":{"kind":"none"}}
`, id); err != nil {
			t.Fatal(err)
		}
		expect := func(kind string) command {
			t.Helper()
			event := <-s.events
			c, ok := event.(readCommand)
			if !ok || c.cmd.kind != kind {
				t.Fatalf("expected %s, got %v", kind, event)
			}
			return c.cmd
		}
		expect("hello")
		slow := (<-s.events).(memoryPreparation)
		peerDeadline, stop := context.WithTimeout(t.Context(), 7*time.Second)
		defer stop()
		sent := make(chan error, 1)
		go func() {
			_, err := fmt.Fprintf(client, `{"type":"end","request_id":3,"operation_id":"%s"}
{"type":"start","request_id":4}
`, id)
			sent <- err
		}()
		// Queue End while preparation is held. Only the virtual clock can
		// release the decoder when all goroutines are blocked.
		synctest.Wait()
		if slow.ctx.Err() != nil || len(s.events) != 0 {
			t.Fatal("preparation did not hold the ordered input")
		}
		<-slow.ctx.Done()
		if slow.ctx.Err() != context.DeadlineExceeded {
			t.Fatal(slow.ctx.Err())
		}
		if pins := expect("utterance_start").memoryPins; pins == nil || len(pins) != 0 {
			t.Fatal("timed-out input could repin or reuse stale data")
		}
		expect("end")
		if peerDeadline.Err() != nil {
			t.Fatal("native peer expired before End reached the owner")
		}
		if err := <-sent; err != nil {
			t.Fatal(err)
		}
		client.Close()
		slow.ready <- memorySnapshot{nil: {revision: "late"}}
		fresh := (<-s.events).(memoryPreparation)
		fresh.ready <- memorySnapshot{nil: {revision: "new"}}
		if expect("start").memoryPins[nil].revision != "new" {
			t.Fatal("late result escaped into next admission")
		}
		if _, ok := (<-s.events).(readEnd); !ok {
			t.Fatal("missing EOF")
		}
	})
}

func TestMemoryScopeWithdrawal(t *testing.T) {
	g := newGitRequests(t)
	base := strings.Repeat("a", 40)
	r := g.primary(base)
	p := copyInstructionSource(r.Sources[0])
	g.expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	g.repository(p.Root, 1)
	turn := initialGuideScope(t, r)
	if !r.Sources[0].adopt(strings.Repeat("b", 40)) {
		t.Fatal("ordinary advance")
	}
	if !turn.scope.valid() {
		t.Fatal("lost pinned delivery")
	}
	p.Disabled = true
	config := memoryConfig(t, &p)
	checked, release := make(chan bool, 1), make(chan struct{})
	result := make(chan bool, 1)
	go func() {
		result <- turn.scope.validate(func(ref memoryReference) bool {
			valid := ref.valid()
			checked <- valid
			<-release
			return valid
		})
	}()
	select {
	case valid := <-checked:
		if !valid {
			close(release)
			t.Fatal("dependency unavailable before disable")
		}
	case <-result:
		t.Fatal("missing dependency check")
	}
	err := os.Rename(config, r.Path())
	close(release)
	if err != nil || <-result {
		t.Fatal("disabled source remained valid through metadata reads", err)
	}
}

func TestMemoryLinkedDelivery(t *testing.T) {
	g := newGitRequests(t)
	p := stationFiles(t, "personal", "red bench")
	p.Kind = "primary"
	linked, admin := p.Root, t.TempDir()
	if err := os.Mkdir(filepath.Join(admin, "objects"), 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(linked, ".git"), "gitdir: "+filepath.ToSlash(admin)+"\n")
	notes := stationFiles(t, "notes", "red bench")
	notes.Activity = "tour"
	gitDirectory(t, notes)
	base := strings.Repeat("a", 40)
	checkout := gitCheckoutPath(t, linked)
	g.expect(checkout, 2, admin+"\n"+admin+"\n", "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir")
	g.expect(checkout, 2, checkout+"\n", "rev-parse", "--show-toplevel")
	g.expect(checkout, 1, "", "check-ref-format", "refs/heads/main")
	g.tip(checkout, "main", base, 1)
	g.bind(notes.Root, "main")
	g.tip(notes.Root, "main", base, 1)
	r, err := loadMemory(g.context(), memoryConfig(t, p, notes))
	if err != nil {
		t.Fatal(err)
	}
	g.expect(checkout, 3, "commit\n", "cat-file", "-t", base)
	g.search(notes.Root, base, true, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
	turn := initialGuideScope(t, r)
	continuation := providerAction{dispatch: &providerDispatch{inherited: turn.scope}}
	audio := &deliveryPCM{pcm: testPCM(4, 1), state: &deliveryState{memory: turn.scope}}
	epoch := &deliveryEpoch{}
	queue := make(chan deliveryItem, 1)
	queue <- deliveryItem{memory: turn.scope, epoch: epoch, transcript: object{"type": "transcript"}}
	close(queue)

	independent := r.lookup("tour")
	result := independent.call(t.Context(), "memory_search", `{"source":"notes","query":"bench"}`)
	unaffected := &memoryTurn{scope: &memoryScope{registry: r, activity: "tour"}, lookup: independent}
	if !unaffected.bindSources() || !independent.verifyReply(t.Context(), result) || len(independent.hits) != 1 {
		t.Fatal(result)
	}
	g.check()
	if !r.Sources[0].adopt(strings.Repeat("b", 40)) || !continuation.memoryValid() || !audio.state.memory.valid() {
		t.Fatal("moving the branch interrupted pinned delivery")
	}

	// Retarget the clone to an unsupported checkout during delivery.
	linkedPointer(t, linked, filepath.Join(notes.Root, ".git"))
	// A closed pipe makes any attempted write an observable failure.
	conn, peer := net.Pipe()
	conn.Close()
	peer.Close()
	if err := writeAudio(conn, epoch, audio); err != nil {
		t.Error("attempted stale audio", err)
	}
	if err := (&voiceService{}).writeDelivery(&voiceAttachment{conn: conn, out: queue}); err != nil {
		t.Error("attempted stale transcript", err)
	}
	if continuation.memoryValid() {
		t.Error("continued with a different worktree")
	}
	if !unaffected.scope.valid() {
		t.Error("retired an independent checkout")
	}
}

func TestMemoryHeldCoverage(t *testing.T) {
	g := newGitRequests(t)
	base, pin := strings.Repeat("a", 40), strings.Repeat("b", 40)
	p := stationFiles(t, "personal", "red bench")
	p.Kind, p.Permission = "primary", "read_write"
	other := stationFiles(t, "other", "green bench")
	gitDirectory(t, p)
	gitDirectory(t, other)
	r := g.openSources(memoryConfig(t, p, other), map[string]string{p.ID: base, other.ID: pin})
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	green := gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\ngreen bench\n"}
	g.withdrawalInput(p.Root, base, guide)
	if _, err := r.Sources[0].withdraw(t.Context(), base, guide.path, ""); err != nil {
		t.Fatal(err)
	}
	g.expect(p.Root, 1, "commit\n", "cat-file", "-t", base)
	g.expect(other.Root, 1, "commit\n", "cat-file", "-t", pin)
	m := r.lookup("")
	list := m.call(t.Context(), "memory_list", "{}")
	if sources := list["sources"].([]object); len(sources) != 2 || sources[1]["source"] != "other" {
		t.Error(list)
	}
	for _, query := range []string{"bench", "missing"} {
		g.enumerate(p.Root, base, false, guide)
		g.expect(p.Root, 1, guide.blob+"\n", "hash-object", "--stdin").input = guide.text
		g.enumerate(other.Root, pin, query == "bench", green)
		out := m.call(t.Context(), "memory_search", `{"query":"`+query+`"}`)
		if !m.verifyReply(t.Context(), out) || out["partial"] != true {
			t.Error(out)
		}
	}
	if len(m.hits) != 1 || m.hits[0].Source != "other" {
		t.Fatal("independent result lost", m.hits)
	}
	g.enumerate(other.Root, pin, false, green)
	out := m.call(t.Context(), "memory_search", `{"source":"other","query":"bench"}`)
	if out["partial"] != nil || len(out["matches"].([]memoryHit)) != 1 {
		t.Fatal(out)
	}
}

func TestMemoryGrantDuringResolution(t *testing.T) {
	g := newGitRequests(t)
	head, confirmed := strings.Repeat("a", 40), strings.Repeat("b", 40)
	p := stationFiles(t, "personal", "red bench")
	p.Kind, p.Permission = "primary", "read_write"
	gitDirectory(t, p)
	r := g.openSources(memoryConfig(t, p), map[string]string{p.ID: head})
	s := r.Sources[0]
	g.withdrawalInput(p.Root, head, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
	g.tip(p.Root, "main", head, 2)
	w, err := s.withdraw(t.Context(), head, "guide.md", "")
	if err != nil || !s.canPublish(w) {
		t.Fatal("initial write grant missing", err)
	}
	checked := false
	ok := s.checkPrimaryHead(head, func(ctx context.Context) (string, error) {
		rev, err := s.resolveCommit(ctx)
		if err != nil || rev != head {
			t.Fatal("unexpected branch", err)
		}
		p.Disabled = true
		if err := os.Rename(memoryConfig(t, p), r.Path()); err != nil {
			t.Fatal(err)
		}
		checked = true
		return rev, nil
	})
	if !checked || ok || s.canPublish(w) {
		t.Fatal("grant replacement did not stop recovery")
	}
	g.check()
	if err := os.Remove(filepath.Join(p.Root, "guide.md")); err != nil {
		t.Fatal(err)
	}
	if s.reconcile(t.Context(), w, confirmed) == nil || s.unblocked() {
		t.Fatal("retired registration removed pending withdrawal")
	}
	p.Disabled = false
	fresh := g.openSources(memoryConfig(t, p), map[string]string{p.ID: confirmed}).Sources[0]
	g.checkTree(p.Root, head, confirmed, "")
	g.tip(p.Root, "main", confirmed, 2)
	if err := fresh.reconcile(t.Context(), w, confirmed); err != nil || !fresh.unblocked() {
		t.Fatal("current registration could not finish recovery", err)
	}
}

func TestMemoryExactPrimaryBranch(t *testing.T) {
	parallelGitTest(t)
	p := primaryFixture(t)
	p.Permission = "read_write"
	head := memoryGit(t, p.Root, "rev-parse", "HEAD")
	p.Branch = "missing"
	memoryGit(t, p.Root, "tag", "refs/heads/missing", head)
	r := memoryFixture(t, p)
	src := r.Sources[0]
	if _, err := src.revision(t.Context()); err == nil || src.primaryHead(head) {
		t.Error("tag supplied a missing branch")
	}
	if _, err := src.withdraw(t.Context(), head, "guide.md", ""); err == nil {
		t.Fatal("tag authorized a withdrawal")
	}
	memoryGit(t, p.Root, "branch", "missing", head)
	if got, err := src.revision(t.Context()); err != nil || got != head || !src.primaryHead(head) {
		t.Fatal("exact branch unavailable", err)
	}
}

type memoryTranscriptConn struct {
	net.Conn
	onWrite func()
	written strings.Builder
}

func (c *memoryTranscriptConn) Write(b []byte) (int, error) {
	if c.onWrite != nil {
		c.onWrite()
		c.onWrite = nil
	}
	return c.written.Write(b)
}

func TestMemoryEndBeforeCompletion(t *testing.T) {
	ref := maintenancePin(t)
	m, _ := guideLookup(t, ref.source.registry, "", "red bench")
	turn := checkedSearch(t, m, "bench", 1)
	epoch := &deliveryEpoch{}
	state := &deliveryState{mediaEpoch: epoch, memory: turn.scope}
	conn, other := net.Pipe()
	defer conn.Close()
	defer other.Close()
	wire := &memoryTranscriptConn{Conn: conn}
	peer := &voiceAttachment{conn: wire, epoch: epoch, delivery: state, out: make(chan deliveryItem, 1), attachment: &attachment{}}
	s := &voiceService{ctx: t.Context(), current: peer, events: make(chan any, 1), fences: make(map[*deliveryEpoch]*voiceAttachment)}
	peer.out <- deliveryItem{epoch: epoch, completed: state, memory: turn.scope,
		transcript: object{"type": "transcript"}, message: object{"type": "output_done"}}
	close(peer.out)
	s.config.beforeWriterFinal = func() {
		// The writer is draining its original queue. Let End enqueue its fence.
		peer.out = make(chan deliveryItem, 1)
		if err := s.revoke(peer, true); err != nil {
			t.Fatal(err)
		}
	}
	if err := s.writeDelivery(peer); err != nil {
		t.Fatal(err)
	}
	if !epoch.revoked.Load() || state.complete.Load() || len(s.events) != 0 || strings.TrimSpace(wire.written.String()) != `{"type":"transcript"}` {
		t.Fatalf("retired=%v complete=%v sent=%q", epoch.revoked.Load(), state.complete.Load(), wire.written.String())
	}
}

func TestMemorySuppressedCompletion(t *testing.T) {
	t.Parallel()
	t.Run("queued", func(t *testing.T) { checkMemoryCompletion(t, false, false) })
	t.Run("during transcript", func(t *testing.T) { checkMemoryCompletion(t, true, false) })
	t.Run("ordinary update", func(t *testing.T) { checkMemoryCompletion(t, true, true) })
}

func checkMemoryCompletion(t *testing.T, duringTranscript, advance bool) {
	var turn *memoryTurn
	if advance {
		g := newGitRequests(t)
		base := strings.Repeat("a", 40)
		r := g.primary(base)
		g.search(r.Sources[0].Root, base, true, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
		turn = primarySearch(t, r, "bench", 1)
	} else {
		ref := maintenancePin(t)
		m, _ := guideLookup(t, ref.source.registry, "", "red bench")
		turn = checkedSearch(t, m, "bench", 1)
	}
	p := turn.lookup.sources[0]
	epoch := &deliveryEpoch{}
	state := &deliveryState{mediaEpoch: epoch, memory: turn.scope}
	state.published.Store(true)
	s := &voiceService{ctx: t.Context(), events: make(chan any, 1), fences: make(map[*deliveryEpoch]*voiceAttachment), operation: &voiceOperation{memoryContext: turn.scope, cancel: func() {}}, state: conversation{id: "op", nextInput: 2}}
	var reply object
	peer := &voiceAttachment{epoch: epoch, delivery: state, out: make(chan deliveryItem, 1), attachment: &attachment{session: &s.state, hello: true, ready: true, output: 1, outputSamples: 4, busy: s.admissionBlocked, send: func(m object) error {
		if m["type"] == "reply" {
			reply = m
		}
		return nil
	}}}
	peer.admit = func(c command) bool { return s.admitInput(peer, c) }
	s.current = peer
	// The generation has already finished. Only the writer holds completion.
	item := deliveryItem{epoch: epoch, completed: state, memory: turn.scope, message: object{"type": "output_done"}}
	pending := filepath.Join(p.Root, ".git", pendingName)
	wire := &memoryTranscriptConn{}
	if duringTranscript {
		conn, other := net.Pipe()
		defer conn.Close()
		defer other.Close()
		wire.Conn = conn
		wire.onWrite = func() {
			if advance {
				if !p.adopt(strings.Repeat("b", 40)) {
					t.Error("ordinary update")
				}
			} else {
				memoryWrite(t, pending, "pending")
			}
		}
		peer.conn = wire
		item.transcript = object{"type": "transcript"}
	} else {
		memoryWrite(t, pending, "pending")
	}
	peer.out <- item
	close(peer.out)
	if err := s.writeDelivery(peer); err != nil {
		t.Fatal(err)
	}
	got := wire.written.String()
	if strings.Contains(got, "transcript") != duringTranscript || strings.Contains(got, "output_done") != advance {
		t.Fatalf("unexpected delivery %q", got)
	}
	if advance {
		if !state.complete.Load() || len(s.events) != 1 || (<-s.events).(writerFinal).state != state {
			t.Fatal("ordinary branch update interrupted completion")
		}
		return
	}
	if len(s.events) != 1 || reply != nil || state.complete.Load() {
		t.Fatal("expected suppressed completion to request retirement")
	}
	event := (<-s.events).(memoryOutputExpired)
	peer.out = make(chan deliveryItem, 4)
	peer.delivery = &deliveryState{mediaEpoch: epoch}
	s.retireMemoryOutput(event)
	if peer.output != 1 || len(peer.out) != 0 {
		t.Fatal("stale event retired replacement output")
	}
	peer.delivery = state
	s.retireMemoryOutput(event)
	if peer.output != 0 || peer.delivery != nil || len(peer.out) != 2 {
		t.Fatal("output not retired")
	}
	abort, fence := <-peer.out, <-peer.out
	if abort.abort != state || abort.message["type"] != "output_abort" || fence.fence != epoch {
		t.Fatal("wrong playback settlement")
	}
	delete(s.fences, fence.fence)
	cmd := command{kind: "utterance_start", data: object{"operation_id": "op", "request_id": float64(4), "utterance_id": float64(2), "interruption": object{"kind": "none"}}}
	if err := peer.handle(cmd); err != nil || reply["reason"] != "operation_ended" || s.operation != nil {
		t.Fatal("stale provider remained busy", err, reply)
	}
}

func TestMemoryPrimaryGuard(t *testing.T) {
	base, head, last := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	t.Run("disabled offline", func(t *testing.T) {
		p := &memorySource{SourceRef: &sources.SourceRef{ID: "away", Root: filepath.Join(t.TempDir(), "offline"), Branch: "main", Kind: "primary", Disabled: true}}
		g := newGitRequests(t)
		other := stationFiles(t, "other", "safe")
		gitDirectory(t, other)
		r := g.openSources(memoryConfig(t, p, other), map[string]string{"other": base})
		g.search(other.Root, base, true, gitDocument{"guide.md", guide.blob, "# Station\n\n## Lobby\nsafe\n"})
		primarySearch(t, r, "safe", 1)
	})
	t.Run("worktree pointer", func(t *testing.T) {
		g := newGitRequests(t)
		p := stationFiles(t, "personal", "red bench")
		p.Kind = "primary"
		linked := p.Root
		admin := t.TempDir()
		if err := os.Mkdir(filepath.Join(admin, "objects"), 0700); err != nil {
			t.Fatal(err)
		}
		memoryWrite(t, filepath.Join(linked, ".git"), "gitdir: "+filepath.ToSlash(admin)+"\n")
		checkout := gitCheckoutPath(t, linked)
		g.expect(checkout, 2, admin+"\n"+admin+"\n", "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir")
		g.expect(checkout, 2, checkout+"\n", "rev-parse", "--show-toplevel")
		g.expect(checkout, 1, "", "check-ref-format", "refs/heads/main")
		g.tip(checkout, "main", base, 1)
		r, err := loadMemory(g.context(), memoryConfig(t, p))
		if err != nil {
			t.Fatal(err)
		}
		g.expect(checkout, 2, "commit\n", "cat-file", "-t", base)
		turn := initialGuideScope(t, r)
		other := stationFiles(t, "other", "red bench")
		gitDirectory(t, other)
		memoryWrite(t, filepath.Join(linked, ".git"), "gitdir: "+filepath.ToSlash(filepath.Join(other.Root, ".git"))+"\n")
		if turn.scope.reusable(turn.scope.registry.snapshot(t.Context(), "")) {
			t.Fatal("old checkout still eligible")
		}
	})
	t.Run("shared lock", func(t *testing.T) {
		g := newGitRequests(t)
		r := g.primary(base)
		a := r.Sources[0]
		b := g.openSources(memoryConfig(t, a), map[string]string{a.ID: base}).Sources[0]
		g.withdrawalInput(a.Root, base, guide)
		w, err := a.withdraw(t.Context(), base, guide.path, "")
		if err != nil {
			t.Fatal(err)
		}
		if err := os.Remove(filepath.Join(a.Root, guide.path)); err != nil {
			t.Fatal(err)
		}
		lock, err := bolt.Open(filepath.Join(a.common, pendingName+".lock"), 0600, nil)
		if err != nil {
			t.Fatal(err)
		}
		// Run bbolt's retry timer on the virtual clock while the other
		// registration holds the real recovery lock.
		synctest.Test(t, func(t *testing.T) {
			err = b.reconcile(t.Context(), w, head)
		})
		if e := lock.Close(); e != nil {
			t.Fatal(e)
		}
		g.tip(a.Root, "main", head, 1)
		if err == nil || b.primaryCurrent(head) {
			t.Fatal("concurrent reconciler cleared hold")
		}
		g.checkTree(a.Root, base, head, "")
		g.tip(a.Root, "main", head, 2)
		if err = a.reconcile(t.Context(), w, head); err != nil {
			t.Fatal(err)
		}
		later := gitDocument{"next.md", strings.Repeat("2", 40), "next"}
		memoryWrite(t, filepath.Join(a.Root, later.path), later.text)
		g.withdrawalInput(a.Root, last, later)
		next, err := a.withdraw(t.Context(), last, later.path, "")
		g.tip(a.Root, "main", last, 1)
		if err != nil || b.reconcile(t.Context(), w, head) == nil || !a.canPublish(next) {
			t.Fatal("newer hold lost", err)
		}
	})
	t.Run("delayed list", func(t *testing.T) {
		g := newGitRequests(t)
		r := g.primary(base)
		root := r.Sources[0].Root
		g.expect(root, 1, "commit\n", "cat-file", "-t", base)
		m := r.lookup("")
		list := m.call(t.Context(), "memory_list", "{}")
		turn := &memoryTurn{scope: &memoryScope{registry: r}, lookup: m}
		if !turn.bindSources() || !m.verifyReply(t.Context(), list) || len(list["sources"].([]object)) != 1 {
			t.Fatal(list)
		}
		g.withdrawalInput(root, base, guide)
		_, err := r.Sources[0].withdraw(t.Context(), base, "guide.md", "")
		if err != nil || turn.scope.valid() {
			t.Fatal("withdrawn list", err)
		}
	})
	t.Run("empty search", func(t *testing.T) {
		g := newGitRequests(t)
		r := g.primary(base)
		root := r.Sources[0].Root
		g.search(root, base, false, guide)
		turn := primarySearch(t, r, "added", 0)
		memoryWrite(t, filepath.Join(root, "guide.md"), "added")
		g.expect(root, 1, "commit\n", "cat-file", "-t", base)
		if !turn.scope.valid() || !turn.scope.reusable(r.snapshot(t.Context(), "")) {
			t.Fatal("replayed empty result")
		}
	})
}

func TestMemoryPrimarySync(t *testing.T) {
	g := newGitRequests(t)
	const dest = "https://example.invalid/primary"
	base, green, silver, deleted := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40), strings.Repeat("d", 40)
	initial := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	changed := gitDocument{"guide.md", strings.Repeat("2", 40), "green clock"}
	external := gitDocument{"guide.md", strings.Repeat("3", 40), "silver lamp"}
	start := func(oid, body string) *memoryRegistry {
		t.Helper()
		p := stationFiles(t, "personal", "red bench")
		p.Kind, p.Permission = "primary", "read_write"
		gitDirectory(t, p)
		memoryWrite(t, filepath.Join(p.Root, "guide.md"), body)
		g.bind(p.Root, "main")
		g.tip(p.Root, "main", oid, 1)
		r, err := loadMemory(g.context(), memoryConfig(t, p))
		if err != nil {
			t.Fatal(err)
		}
		g.check()
		return r
	}
	r := start(base, initialGuide)
	root := r.Sources[0].Root
	for _, dir := range []string{"inbox", ".rio", "drafts", "pending"} {
		if err := os.Mkdir(filepath.Join(root, dir), 0700); err != nil {
			t.Fatal(err)
		}
		memoryWrite(t, filepath.Join(root, dir, "private.md"), "hidden")
	}
	// The reserved paths are present in Git's listing. A read of any of
	// them is an unexpected request, even if the resulting text is masked.
	g.repository(root, 2)
	g.expect(root, 3, "commit\n", "cat-file", "-t", base)
	g.expect(root, 1, ".rio/private.md\x00drafts/private.md\x00guide.md\x00inbox/private.md\x00pending/private.md\x00", "ls-tree", "-r", "-z", "--name-only", base, "--")
	g.document(root, base, initial)
	primarySearch(t, r, "hidden", 0)
	memoryWrite(t, filepath.Join(root, "guide.md"), "unpublished")
	g.search(root, base, false, initial)
	primarySearch(t, r, "unpublished", 0)
	g.search(root, base, true, initial)
	turn := primarySearch(t, r, "red bench", 1)
	g.repository(root, 2)
	g.expect(root, 2, "commit\n", "cat-file", "-t", base)
	g.document(root, base, initial)
	result := turn.lookup.call(t.Context(), "memory_read", `{"match":1}`)
	if result["text"] != "red bench" {
		t.Fatal(result)
	}
	s := &voiceService{memory: r, config: serviceConfig{mode: "general"}}
	s.shared.Open()
	op := &voiceOperation{sharedID: s.shared.ID(), origin: &voiceAttachment{attachment: &attachment{shared: true}}}
	transcript := func(text string) object {
		return object{"type": "transcript", "speaker": "rio", "text": text, "final": true}
	}
	s.recordExchange(transcript("other"), &memoryScope{registry: r}, 1)
	s.recordExchange(transcript("red summary"), turn.scope, 2)
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	history := s.workingHistory(op)
	if !strings.Contains(history.text, "red summary") || history.scope != turn.scope {
		t.Fatal(history)
	}
	memoryWrite(t, filepath.Join(root, "guide.md"), "green clock")
	g.search(root, base, true, initial)
	primarySearch(t, r, "red bench", 1)
	g.push(r, "push", dest, base, green, base)
	g.expect(root, 2, "commit\n", "cat-file", "-t", green)
	g.repository(root, 1)
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	if history.scope.reusable(r.snapshot(t.Context(), "")) || !turn.scope.valid() || !turn.lookup.verifyReply(t.Context(), result) || result["text"] != "red bench" {
		t.Fatal("external edit changed the current turn or failed to retire history")
	}
	if h := s.workingHistory(op); strings.Contains(h.text, "red") || !strings.Contains(h.text, "other") {
		t.Fatal(h)
	}
	g.search(root, green, true, changed)
	primarySearch(t, r, "green clock", 1)
	// The working tree now belongs to an unrelated branch.
	memoryWrite(t, filepath.Join(root, "guide.md"), "unrelated branch")
	g.search(root, green, false, changed)
	primarySearch(t, r, "unrelated", 0)
	memoryWrite(t, filepath.Join(root, "guide.md"), "silver lamp")
	s.shared.restart()
	op.sharedID = s.shared.ID()
	if s.workingHistory(op).text != "" {
		t.Fatal("old conversation reused")
	}
	g.search(root, green, true, changed)
	primarySearch(t, r, "green clock", 1)
	g.push(r, "sync", dest, green, silver, green)
	g.search(root, silver, true, external)
	freshTurn := s.admitMemory(&inputLease{})
	answer := freshTurn.lookup.call(t.Context(), "memory_search", `{"query":"silver lamp"}`)
	if !freshTurn.bindSources() || !freshTurn.lookup.verifyReply(t.Context(), answer) || freshTurn.scope.references.Load() == nil {
		t.Fatal("fresh lookup")
	}
	s.recordExchange(transcript("silver lamp"), freshTurn.scope, 1)
	g.expect(root, 1, "commit\n", "cat-file", "-t", silver)
	replacement := s.workingHistory(op)
	if !strings.Contains(replacement.text, "silver lamp") || !replacement.scope.valid() {
		t.Fatal("provider replacement")
	}
	if !(providerAction{dispatch: &providerDispatch{inherited: replacement.scope}}).memoryValid() {
		t.Fatal("current provider dispatch denied")
	}
	// A second registration points at its own checkout. Its origin is
	// the first checkout, whose origin is the independent remote above.
	fresh := start(silver, external.text)
	other := fresh.Sources[0]
	clone := other.Root
	g.search(clone, silver, true, external)
	delayed := primarySearch(t, fresh, "silver lamp", 1)
	for _, dir := range []string{root, clone} {
		if err := os.Remove(filepath.Join(dir, "guide.md")); err != nil {
			t.Fatal(err)
		}
	}
	g.push(r, "sync", dest, silver, deleted, silver)
	g.expect(root, 1, "commit\n", "cat-file", "-t", deleted)
	if replacement.scope.reusable(r.snapshot(t.Context(), "")) {
		t.Fatal("stale provider dispatch")
	}
	g.repository(clone, 2)
	g.expect(clone, 2, "commit\n", "cat-file", "-t", silver)
	g.document(clone, silver, external)
	if !delayed.scope.valid() || delayed.lookup.call(t.Context(), "memory_read", `{"match":1}`)["text"] != "silver lamp" {
		t.Fatal("stale match")
	}
	g.search(clone, silver, true, external)
	primarySearch(t, fresh, "silver lamp", 1)
	g.expect(clone, 1, "commit\n", "cat-file", "-t", silver)
	g.tip(clone, "main", deleted, 3)
	g.clean(clone, 2)
	g.origin(clone, root, 3)
	done := g.transfers(other, listOrigin(root, deleted))
	requestSync(t, fresh, "sync", "up_to_date")
	done()
	g.search(clone, deleted, false)
	primarySearch(t, fresh, "silver lamp", 0)
}

const initialGuide = "# Station\n\n## Lobby\nred bench\n"

// Only the initial search uses fixed documents. Each active source gets
// its actual pin. Delivery and all subsequent reads use the live checkout.
func priorSearch(t *testing.T, r *memoryRegistry, query, path string, want int, docs ...guideInput) *memoryTurn {
	t.Helper()
	prior := r.lookup("")
	if prior == nil || len(prior.sources) != len(docs) {
		t.Fatal("expected one input per active source")
	}
	inputs := guideInputs{}
	for i, src := range prior.sources {
		doc := docs[i]
		doc.revision = prior.refs[src].revision
		inputs[src] = doc
	}
	prior.reader = inputs
	raw, err := json.Marshal(object{"query": query})
	if err != nil {
		t.Fatal(err)
	}
	reply := prior.call(t.Context(), "memory_search", string(raw))
	prior.reader = nil
	turn := &memoryTurn{scope: &memoryScope{registry: r}, lookup: prior}
	if !turn.bindSources() || !prior.verifyReply(t.Context(), reply) || reply["partial"] == true || len(prior.hits) != want || !turn.scope.valid() {
		t.Fatal(reply)
	}
	for i, hit := range prior.hits {
		if hit.source != prior.sources[i] || hit.Path != path || hit.Version != inputs[hit.source].revision {
			t.Fatal(hit)
		}
	}
	return turn
}

func initialGuideScope(t *testing.T, r *memoryRegistry) *memoryTurn {
	t.Helper()
	r.Limits.Millis = 60000
	return priorSearch(t, r, "bench", "guide.md", 1, guideInput{body: initialGuide})
}

func TestMemoryPrimaryRecovery(t *testing.T) {
	for _, forget := range []bool{false, true} {
		t.Run(map[bool]string{true: "forget", false: "correct"}[forget], func(t *testing.T) {
			p := stationFiles(t, "personal", "red bench")
			p.Kind, p.Permission = "primary", "read_write"
			secondary := stationFiles(t, "other", "safe bench")
			secondary.Permission = "read_write"
			gitDirectory(t, p)
			gitDirectory(t, secondary)
			g := newGitRequests(t)
			root := p.Root
			base, alias, head, pin := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40), strings.Repeat("d", 40)
			guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
			safe := gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\nsafe bench\n"}
			update := gitDocument{"guide.md", strings.Repeat("3", 40), "new lamp"}
			replacement, tree := "", ""
			if !forget {
				replacement, tree = update.blob, update.entry()
			}
			start := func() *memoryRegistry {
				t.Helper()
				g.bind(root, "main")
				g.bind(secondary.Root, "main")
				g.tip(root, "main", base, 1)
				g.tip(secondary.Root, "main", pin, 1)
				r, err := loadMemory(g.context(), memoryConfig(t, p, secondary))
				if err != nil {
					t.Fatal(err)
				}
				g.check()
				return r
			}
			r := start()
			src := r.Sources[0]
			g.search(root, base, true, guide)
			g.search(secondary.Root, pin, false, safe)
			turn := primarySearch(t, r, "red bench", 1)
			g.repository(root, 1)
			g.tip(root, "main", base, 6)
			g.document(root, base, guide)
			g.expect(root, 1, guide.blob+"\n", "rev-parse", "--verify", base+":guide.md")
			w, err := src.withdraw(t.Context(), base, "guide.md", replacement)
			if err != nil || !src.canPublish(w) || turn.scope.valid() {
				t.Fatal("local suppression", err)
			}
			if src.reconcile(t.Context(), w, base) == nil || src.reconcile(t.Context(), w, "") == nil {
				t.Fatal("local receipt cleared pending state")
			}
			g.check()
			restarted := start()
			src = restarted.Sources[0]
			if recovered, err := src.pending(); err != nil || recovered != w {
				t.Fatal(recovered, err)
			}
			masked := func() {
				g.search(root, base, false, guide)
				g.expect(root, 1, guide.blob+"\n", "hash-object", "--stdin").input = guide.text
				if !forget {
					g.expect(root, 1, update.text, "cat-file", "blob", replacement)
				}
			}
			masked()
			g.search(secondary.Root, pin, true, safe)
			hit := primarySearch(t, restarted, "bench", 1).lookup.hits[0]
			if hit.source != restarted.Sources[1] || hit.Path != "guide.md" {
				t.Fatal("withdrawn Primary leaked or independent Secondary lost", hit)
			}
			if restarted.Sources[1].maintainable() || src.canPublish(primaryWithdrawal{}) {
				t.Fatal("incorrect target")
			}
			g.tip(root, "main", alias, 1)
			g.checkTree(root, base, alias, "100644 blob "+guide.blob+"\talias.md\x00"+tree)
			if src.canPublish(w) || src.reconcile(t.Context(), w, alias) == nil {
				t.Fatal("accepted stale work or alias")
			}
			g.tip(root, "main", head, 1)
			if src.reconcile(t.Context(), w, alias) == nil {
				t.Fatal("wrong receipt")
			}
			masked()
			g.search(secondary.Root, pin, false, safe)
			primarySearch(t, restarted, "red bench", 0)
			g.check()
			g.checkTree(root, base, head, tree)
			g.tip(root, "main", head, 3)
			if err := src.reconcile(t.Context(), w, head); err != nil {
				t.Fatal(err)
			}
			if src.canPublish(w) || !src.primaryCurrent(head) || turn.scope.valid() {
				t.Fatal("stale retry")
			}
			var docs []gitDocument
			if !forget {
				docs = []gitDocument{update}
			}
			g.search(root, head, false, docs...)
			g.search(secondary.Root, pin, false, safe)
			primarySearch(t, restarted, "red bench", 0)
			if !forget {
				g.search(root, head, true, update)
				g.search(secondary.Root, pin, false, safe)
				primarySearch(t, restarted, "new lamp", 1)
			}
			// No command that could rewrite history is allowed by this script.
			if data, err := os.ReadFile(filepath.Join(secondary.Root, "guide.md")); err != nil || string(data) != safe.text {
				t.Fatal("secondary changed")
			}
		})
	}
}

func TestMemoryPrimaryAccess(t *testing.T) {
	g := newGitRequests(t)
	p := stationFiles(t, "personal", "red bench")
	p.Kind = "primary"
	gitDirectory(t, p)
	base := strings.Repeat("a", 40)
	pins := map[string]string{p.ID: base, "alias": base}
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	for _, permission := range []string{"", "read_only"} {
		src := stationFiles(t, "personal", "red bench")
		src.Kind, src.Permission = "primary", permission
		r := decisionRegistry(t, src)
		m, _ := guideLookup(t, r, "", "red bench")
		turn := checkedSearch(t, m, "bench", 1)
		if r.Sources[0].maintainable() || r.Sources[0].writeBound() {
			t.Fatal("read-only grant enabled publication")
		}
		if _, err := r.Sources[0].withdraw(t.Context(), turn.lookup.hits[0].Version, "guide.md", ""); err == nil {
			t.Fatal("read-only mutation")
		}
	}
	p.Permission = "unknown"
	if _, err := loadMemory(g.context(), memoryConfig(t, p)); err == nil {
		t.Fatal("unknown permission")
	}
	p.Permission = "read_write"
	r := g.openSources(memoryConfig(t, p), pins)
	old := r.Sources[0]
	g.search(p.Root, base, true, guide)
	g.withdrawalInput(p.Root, base, guide)
	turn := primarySearch(t, r, "bench", 1)
	w, err := old.withdraw(t.Context(), turn.lookup.hits[0].Version, "guide.md", "")
	if err != nil {
		t.Fatal(err)
	}
	p.Disabled = true
	memoryWrite(t, r.Path(), "{}")
	disabled := g.openSources(memoryConfig(t, p), pins)
	if old.canPublish(w) || disabled.lookup("") != nil || disabled.Sources[0].canPublish(w) || disabled.Sources[0].maintainable() {
		t.Fatal("disabled")
	}
	p.Disabled = false
	p.Permission = "read_only"
	if g.openSources(memoryConfig(t, p), pins).Sources[0].canPublish(w) {
		t.Fatal("downgrade")
	}
	p.Permission = "read_write"
	retry := g.openSources(memoryConfig(t, p), pins)
	g.tip(p.Root, "main", base, 1)
	if !retry.Sources[0].canPublish(w) {
		t.Fatal("retry")
	}
	memoryWrite(t, filepath.Join(old.common, pendingName), "{")
	corrupt := g.openSources(memoryConfig(t, p), pins).Sources[0]
	g.tip(p.Root, "main", base, 1)
	if corrupt.canPublish(w) || corrupt.primaryCurrent(w.Base) {
		t.Fatal("corrupt recovery")
	}
	alias := &memorySource{SourceRef: &sources.SourceRef{Kind: "git", Branch: "main", ID: "alias", Root: p.Root}}
	if g.openSources(memoryConfig(t, alias), pins).lookup("") != nil {
		t.Fatal("registration bypassed pending suppression")
	}
	p.Branch = ""
	if _, err := loadMemory(g.context(), memoryConfig(t, p)); err == nil {
		t.Fatal("legacy reservation")
	}
}
