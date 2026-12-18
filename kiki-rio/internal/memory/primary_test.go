package memory

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"testing/synctest"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
	bolt "go.etcd.io/bbolt"
)

var primaryStation = stationCopies("personal", "red bench")

func TestRecoveryPreservesJournalMetadata(t *testing.T) {
	g := newGitRequests(t)
	tip := strings.Repeat("a", 40)
	s := g.primary(tip).Sources[0]
	gen, ok := s.recoveryGeneration()
	if !ok {
		t.Fatal("missing recovery generation")
	}
	c := memoryCandidate{Job: Digest("pending"), Commit: tip, Attempted: true, Branch: s.Branch, Repository: s.repositoryKey(""), Generation: gen}
	c.Proposal = c.identity()
	db, err := s.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	if err := c.save(db); err != nil {
		t.Fatal(err)
	}
	// Simulate a crash after the branch advanced but before settlement.
	digest := Digest("approved text")
	err = db.Update(func(tx *bolt.Tx) error {
		b := tx.Bucket(changesBucket)
		key := []byte(c.Job)
		raw := b.Get(key)[64:]
		var fields map[string]json.RawMessage
		if err := json.Unmarshal(raw, &fields); err != nil {
			return err
		}
		if fields["TextDigest"] != nil || fields["SyncStatus"] != nil {
			return errors.New("new candidate emitted legacy metadata")
		}
		fields["TextDigest"] = json.RawMessage(`"` + digest + `"`)
		fields["SyncStatus"] = json.RawMessage(`"unknown"`)
		record, err := json.Marshal(fields)
		if err != nil {
			return err
		}
		return b.Put(key, append([]byte(Digest(string(record))), record...))
	})
	if closeErr := db.Close(); err != nil || closeErr != nil {
		t.Fatal(err, closeErr)
	}
	g.Tip(s.Root, s.Branch, tip, 1)
	g.Expect(s.Root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+c.Job, tip)
	s.recoverChanges(g.context())
	g.Check()
	db, err = s.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	var saved struct {
		Published              bool
		TextDigest, SyncStatus string
	}
	if err := db.View(func(tx *bolt.Tx) error {
		return json.Unmarshal(tx.Bucket(changesBucket).Get([]byte(c.Job))[64:], &saved)
	}); err != nil || !saved.Published || saved.TextDigest != digest || saved.SyncStatus != "unknown" {
		t.Fatal(saved, err)
	}
}

func primaryFixture(t *testing.T) *Source {
	t.Helper()
	p := primaryStation(t)
	p.Kind = "primary"
	return p
}

func freshPrimaryFixture(t *testing.T) *Source {
	t.Helper()
	p := memoryStation(t, "personal", "red bench")
	p.Kind, p.Branch = "primary", "main"
	return p
}

func primarySearch(t *testing.T, r *Registry, query string, want int) *checkedLookup {
	t.Helper()
	r.Limits.Millis = 60000
	return checkedSearch(t, r.lookup(""), query, want)
}

func checkedSearch(t *testing.T, m *Lookup, query string, want int) *checkedLookup {
	t.Helper()
	r := m.registry
	out := m.Read(t.Context(), Query{Operation: SearchDocuments, Text: query})
	turn := &checkedLookup{scope: &checkedEvidence{registry: r}, lookup: m}
	if !r.IsCurrent() || !m.VerifyReply(t.Context(), out, &turn.scope.Evidence) || len(m.hits) != want || want > 0 && m.hits[0].source == nil {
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
	other := &Source{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root, Activity: "tour", Permission: "read_write"}}
	pins := map[string]string{p.ID: base, other.ID: base}
	r := g.openSources(memoryConfig(t, p, other), pins)
	g.search(p.Root, base, true, guide)
	old := primarySearch(t, r, "bench", 1)
	g.Repository(p.Root, 2)
	g.Expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	g.document(p.Root, base, guide)
	delayed := old.lookup.Read(t.Context(), Query{Operation: ReadMatch, Match: 1})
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
	if old.scope.valid() || old.lookup.VerifyReply(t.Context(), delayed, nil) || delayed["text"] != nil || old.lookup.Read(t.Context(), Query{Operation: ReadMatch, Match: 1})["text"] != nil {
		t.Fatal("old Primary result survived policy change")
	}
	if next.lookup("") != nil || !next.Sources[0].Disabled || next.Sources[0].Permission != "read_write" || next.Sources[1].Maintainable() {
		t.Fatal("wrong grant")
	}
	next.Limits.Millis = 60000
	g.search(p.Root, base, false, guide)
	g.Repository(p.Root, 2)
	g.Expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	g.document(p.Root, base, guide)
	m := next.lookup("tour")
	if out := m.Read(t.Context(), Query{Operation: ReadMatch, Match: 1}); out["text"] != nil {
		t.Fatal("old handle accepted")
	}
	m.Read(t.Context(), Query{Operation: SearchDocuments, Text: "bench"})
	if len(m.hits) != 1 || m.hits[0].Source != "notes" || m.hits[0].Generation == old.lookup.hits[0].Generation {
		t.Fatal("wrong provenance")
	}
	if out := m.Read(t.Context(), Query{Operation: ReadMatch, Match: 1}); out["text"] != "red bench" {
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
	if out := turn.lookup.Read(t.Context(), Query{Operation: ReadMatch, Match: 1}); out["text"] != nil {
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
	p := &Source{SourceRef: &sources.SourceRef{ID: "away", Kind: "primary", Disabled: true, Root: path, Branch: "main"}}
	r := g.openSources(memoryConfig(t, p, s), pins)
	if len(r.Overlaps) != 0 {
		t.Fatal("unrelated offline warning")
	}
	g.search(s.Root, base, true, guide)
	turn := primarySearch(t, r, "bench", 1)
	g.read(s.Root, base, guide)
	delayed := turn.lookup.Read(t.Context(), Query{Operation: ReadMatch, Match: 1})
	if err := os.Mkdir(path, 0700); err != nil {
		t.Fatal(err)
	}
	linkedPointer(t, path, filepath.Join(s.Root, ".git"))
	if !turn.scope.valid() || !turn.lookup.VerifyReply(t.Context(), delayed, nil) || delayed["text"] != "red bench" {
		t.Fatal("disabled root revoked independent read")
	}
	g.search(s.Root, base, true, guide)
	primarySearch(t, r, "bench", 1)
	if len(r.Overlaps) != 0 || len(g.openSources(memoryConfig(t, p, s), pins).Overlaps) != 1 {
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
	if len(g.openSources(memoryConfig(t, p, s), pins).Overlaps) != 1 {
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
	ref := &Source{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root}}
	pins := map[string]string{p.ID: base, ref.ID: base}
	r := g.openSources(memoryConfig(t, p, ref), pins)
	r.Limits.Millis = 60000
	g.Expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	g.enumerate(p.Root, base, true, guide)
	m := r.lookup("")
	out := m.Read(t.Context(), Query{Operation: SearchDocuments, Text: "bench", Source: "notes"})
	turn := &checkedLookup{scope: &checkedEvidence{registry: r}, lookup: m}
	if !r.IsCurrent() || !m.VerifyReply(t.Context(), out, &turn.scope.Evidence) || len(m.hits) != 1 || m.hits[0].Source != "notes" {
		t.Fatal(out)
	}
	g.Repository(p.Root, 2)
	g.Expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	g.document(p.Root, base, guide)
	delayed := m.Read(t.Context(), Query{Operation: ReadMatch, Match: 1})
	if delayed["text"] != "red bench" || delayed["citation"] == nil {
		t.Fatal("missing original reply", delayed)
	}
	g.withdrawalInput(p.Root, base, guide)
	if _, err := r.Sources[0].withdraw(t.Context(), base, "guide.md", ""); err != nil {
		t.Fatal(err)
	}
	p.Disabled = true
	if turn.scope.valid() || m.VerifyReply(t.Context(), delayed, nil) || delayed["text"] != nil {
		t.Fatal("pending withdrawal replayed through shared checkout")
	}
	fresh := g.openSources(memoryConfig(t, p, ref), pins)
	g.search(p.Root, base, false, guide)
	g.Expect(p.Root, 1, guide.blob+"\n", "hash-object", "--stdin").Input = guide.text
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
	ref := &Source{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: root, Activity: "tour"}}
	base, clean := strings.Repeat("a", 40), strings.Repeat("c", 40)
	guide := gitDocument{"guide.md", strings.Repeat("b", 40), initialGuide}
	park := gitDocument{"park.md", strings.Repeat("f", 40), "park bench"}
	edited := editedGuide()
	g := newGitRequests(t)
	start := func(name string) *Registry {
		t.Helper()
		g.Bind(root, "main")
		g.Bind(root, "main")
		reg, err := loadMemory(g.context(), name)
		if err != nil {
			t.Fatal(err)
		}
		g.Check()
		return reg
	}
	g.Tip(root, "main", base, 2)
	r := start(memoryConfig(t, p, ref))
	s := r.Sources[0]
	r.Limits.Millis = 60000
	g.search(root, base, true, guide, park)
	before := primarySearch(t, r, "red bench", 1)
	if before.lookup.hits[0].Path != "guide.md" {
		t.Fatal("wrong initial guide")
	}
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	g.search(root, base, false, guide, park)
	old := r.lookup("tour")
	old.Read(t.Context(), Query{Operation: SearchDocuments, Source: "notes", Text: "red bench"})
	if len(old.hits) != 1 {
		t.Fatal("missing initial Secondary result")
	}
	original := r.Sources[1].baseline.Load().commit
	if original != base {
		t.Fatal("unexpected original pin")
	}
	g.Check()
	g.withdrawGuide(s, base, clean, guide, edited)
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	check := func(reg *Registry, disabled, restarted bool) {
		// Before restart the Secondary still exposes the original blob,
		// so its visible text must be filtered through the pending marker.
		if !disabled {
			g.search(root, clean, true, edited, park)
			for _, d := range []gitDocument{edited, park} {
				g.Expect(root, 1, d.blob+"\n", "hash-object", "--stdin").Input = d.text
			}
			g.Expect(root, 1, "commit\n", "cat-file", "-t", clean)
		}
		if restarted {
			g.search(root, clean, true, edited, park)
			for _, d := range []gitDocument{edited, park} {
				g.Expect(root, 1, d.blob+"\n", "hash-object", "--stdin").Input = d.text
			}
		} else {
			g.search(root, base, true, guide, park)
			g.masked(root, guide, park)
		}
		t.Helper()
		if disabled {
			if len(reg.Snapshot(t.Context(), "")) != 0 {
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
		out := m.Read(t.Context(), Query{Operation: SearchDocuments, Source: "notes", Text: "bench"})
		if len(m.hits) != 1 || !m.VerifyReply(t.Context(), out, nil) || m.hits[0].source != reg.Sources[1] || m.hits[0].Path != "park.md" {
			t.Fatal("expected only the independent Secondary path", out)
		}
		if before.scope.valid() || old.Read(t.Context(), Query{Operation: ReadMatch, Match: 1})["text"] != nil {
			t.Fatal("withdrawn note or old handle revived")
		}
	}
	scope := &checkedEvidence{registry: r}
	generationPath := filepath.Join(s.common, recoveryGenerationName)
	pins := func() {
		for _, oid := range []string{base, clean} {
			g.Expect(root, 1, "commit\n", "cat-file", "-t", oid)
		}
	}
	// Capture the pin after the local commit but before attempting recovery.
	if fail {
		pins()
		pin, ok := r.Snapshot(t.Context(), "tour")[r.Sources[1]]
		if !ok {
			t.Fatal("missing Secondary before generation change")
		}
		scope.retain(pin)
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
	g.Tip(root, "main", clean, 1)
	if !fail && !disable {
		g.Tip(root, "main", clean, 1)
	}
	replayWithdrawal(t, ctx, s, "committed_reconciliation_pending")
	if !fail && ctx.Err() == nil {
		t.Fatal("missed interruption")
	}
	g.Check()
	if fail {
		if err := os.Remove(generationPath); err != nil {
			t.Fatal(err)
		}
		check(r, false, false)
		pins()
		if len(scope.References) == 0 || !scope.reusable(r.Snapshot(t.Context(), "tour")) {
			t.Fatal("failed generation write discarded unchanged Secondary scope")
		}
		return
	}
	if disable {
		g.Bind(root, "main")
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
	g.Check()
	// The generation was written before cancellation. Neither registration
	// may replay an old-generation receipt or drop the masking marker.
	g.Tip(root, "main", clean, 2)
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
	pending, ok := r.Snapshot(t.Context(), "tour")[r.Sources[1]]
	if !ok || !pending.Valid() {
		t.Fatal("missing pending reference")
	}
	other := w
	other.Path = "other.md"
	replace(other)
	pins()
	if pending.Valid() || len(r.Snapshot(t.Context(), "tour")) != 0 {
		t.Fatal("binding reused under a different path")
	}
	other = w
	other.Branch = "other"
	replace(other)
	pins()
	if pending.Valid() || len(r.Snapshot(t.Context(), "tour")) != 0 {
		t.Fatal("binding reused under a different withdrawal")
	}
	replace(w)
	if err := s.advanceRecoveryGeneration(newID()); err != nil {
		t.Fatal(err)
	}
	if pending.Valid() || len(r.Snapshot(t.Context(), "tour")) != 0 {
		t.Fatal("binding reused under a different generation")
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
	out := turn.lookup.Read(t.Context(), Query{Operation: ReadMatch, Match: 1})
	if !turn.lookup.VerifyReply(t.Context(), out, &turn.scope.Evidence) || out["text"] == nil || len(turn.scope.References) != 1 {
		t.Fatal("repeated read lost or duplicated dependency", out)
	}
	memoryWrite(t, head, strings.Repeat("b", 40)+"\n")
	g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
	g.search(root, pin, true, guide)
	if !turn.scope.valid() || !turn.scope.reusable(r.Snapshot(t.Context(), "")) {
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
	lookup := func() *checkedLookup {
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
	out := m.Read(t.Context(), Query{Operation: SearchDocuments, Text: "bench"})
	turn := &checkedLookup{scope: &checkedEvidence{registry: r}, lookup: m}
	if !r.IsCurrent() || !m.VerifyReply(t.Context(), out, &turn.scope.Evidence) || out["partial"] != true || len(m.hits) != 1 || m.hits[0].Source != "green" {
		t.Fatal(out)
	}
	memoryWrite(t, filepath.Join(p.Root, ".git", pendingName), "pending")
	if !turn.scope.valid() || len(turn.scope.References) != 1 || turn.scope.References[0].source.ID != "green" {
		t.Fatal("incomplete source invalidated independent hit")
	}
}

func TestMemoryIndependentPartialTurn(t *testing.T) {
	t.Parallel()
	for _, scenario := range []string{"offline", "missing commit"} {
		t.Run(scenario, func(t *testing.T) {
			g := newGitRequests(t)
			base, pin := strings.Repeat("a", 40), strings.Repeat("b", 40)
			p := stationFiles(t, "personal", "red bench")
			p.Kind = "primary"
			green := stationFiles(t, "green", "green bench")
			gitDirectory(t, p)
			gitDirectory(t, green)
			borrower, lender := p, green
			if scenario == "offline" {
				borrower, lender = green, p
			}
			info := filepath.Join(borrower.Root, ".git", "objects", "info")
			if err := os.MkdirAll(info, 0700); err != nil {
				t.Fatal(err)
			}
			objects := filepath.Join(lender.Root, ".git", "objects")
			memoryWrite(t, filepath.Join(info, "alternates"), filepath.ToSlash(objects)+"\n")
			r := g.openSources(memoryConfig(t, p, green), map[string]string{p.ID: base, green.ID: pin})
			r.Limits.Millis = 60000
			g.search(p.Root, base, false, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
			g.search(green.Root, pin, true, gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\ngreen bench\n"})
			m := r.lookup("")
			a, b := r.Sources[0], r.Sources[1]
			out := m.Read(t.Context(), Query{Operation: SearchDocuments, Text: "bench"})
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
				g.Repository(p.Root, 1)
				g.Expect(p.Root, 1, "", "cat-file", "-t", base).Result.WaitErr = errors.New("missing commit")
			}
			turn := &checkedLookup{scope: &checkedEvidence{registry: r}, lookup: m}
			if !r.IsCurrent() || !m.VerifyReply(t.Context(), out, &turn.scope.Evidence) || !turn.scope.valid() || out["partial"] != true {
				t.Fatal(out)
			}
			hits := out["matches"].([]Hit)
			if len(hits) != 1 || hits[0].Source != "green" || m.hits[0] != (Hit{}) || len(turn.scope.References) != 1 || turn.scope.References[0].source.ID != "green" {
				t.Fatal(hits)
			}
		})
	}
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
			if !turn.scope.valid() || !turn.scope.reusable(r.Snapshot(t.Context(), "")) {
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
	notes := &Source{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root}}
	other := stationFiles(t, "other", "red bench")
	gitDirectory(t, other)
	r := g.openSources(memoryConfig(t, p, notes, other), map[string]string{p.ID: base, notes.ID: base, other.ID: independent})
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	// Snapshots may verify commits but may never resolve a newer branch
	// tip after registration, even when the files no longer match.
	snapshot := func() {
		g.Expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
		g.Expect(other.Root, 1, "commit\n", "cat-file", "-t", independent)
	}
	snapshot()
	g.enumerate(p.Root, base, true, guide)
	r.Limits.Millis = 60000
	lookup := r.lookup("")
	result := lookup.Read(t.Context(), Query{Operation: SearchDocuments, Source: "notes", Text: "bench"})
	turn := &checkedLookup{scope: &checkedEvidence{registry: r}, lookup: lookup}
	if !r.IsCurrent() || !lookup.VerifyReply(t.Context(), result, &turn.scope.Evidence) || len(lookup.hits) != 1 || len(turn.scope.References) != 1 {
		t.Fatal(result)
	}
	memoryWrite(t, filepath.Join(other.Root, "guide.md"), "unrelated")
	snapshot()
	if !turn.scope.reusable(r.Snapshot(t.Context(), "")) {
		t.Fatal("unrelated checkout invalidated result")
	}
	if err := os.Remove(filepath.Join(p.Root, "guide.md")); err != nil {
		t.Fatal(err)
	}
	snapshot()
	if !turn.scope.valid() || !turn.scope.reusable(r.Snapshot(t.Context(), "")) {
		t.Fatal("stale Secondary answer")
	}
	snapshot()
	g.enumerate(p.Root, base, false, guide)
	fresh := r.lookup("")
	fresh.Read(t.Context(), Query{Operation: SearchDocuments, Source: "notes", Text: "bench"})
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
	g.Repository(src.Root, 2)
	g.Expect(src.Root, 2, "commit\n", "cat-file", "-t", base)
	g.document(src.Root, base, guide)
	delayed := turn.lookup.Read(t.Context(), Query{Operation: ReadMatch, Match: 1})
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
	g.CheckTree(src.Root, base, clean, "")
	g.Tip(src.Root, "main", clean, 2)
	if err := src.reconcile(t.Context(), w, clean); err != nil {
		t.Fatal(err)
	}
	g.Check()
	// A rewound branch must not be consulted by the live registry.
	// A separate registration sees the old tip, never the old generation.
	g.Bind(src.Root, "main")
	g.Tip(src.Root, "main", base, 1)
	rewound, err := loadMemory(g.context(), r.Path())
	if err != nil || rewound.Sources[0].baseline.Load().commit != base {
		t.Fatal("rewind not observed", err)
	}
	g.Check()
	if turn.scope.valid() || turn.lookup.VerifyReply(t.Context(), delayed, nil) || turn.lookup.Read(t.Context(), Query{Operation: ReadMatch, Match: 1})["text"] != nil {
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
	g.Expect(p.Root, 1, guide.blob+"\n", "hash-object", "--stdin").Input = guide.text
	g.search(s.Root, base, true, guide)
	if hit := primarySearch(t, r, "bench", 1).lookup.hits[0]; hit.Source != s.ID || hit.Version != base {
		t.Fatal("wrong pending source", hit)
	}
	if err := os.Remove(filepath.Join(p.Root, "guide.md")); err != nil {
		t.Fatal(err)
	}
	g.CheckTree(p.Root, base, clean, "")
	g.Tip(p.Root, "main", clean, 2)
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
	g.Expect(s.Root, 1, filepath.Join(common, "worktrees", "other")+"\n"+common+"\n", "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir")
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
	g.Expect(p.Root, 1, "commit\n", "cat-file", "-t", clean)
	if _, err := r.Sources[1].revision(t.Context()); err == nil || turn.scope.reusable(r.Snapshot(t.Context(), "")) {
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
	if pairs := g.openSources(memoryConfig(t, p, s), nil).Overlaps; len(pairs) != 0 {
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
	if turn.scope.reusable(turn.scope.registry.Snapshot(t.Context(), "")) {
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
	ref := &Source{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root, Activity: "tour"}}
	r := g.openSources(memoryConfig(t, p, ref), map[string]string{p.ID: pin, ref.ID: pin})
	g.Expect(p.Root, 2, "commit\n", "cat-file", "-t", pin)
	m := r.lookup("tour")
	out := m.Read(t.Context(), Query{Operation: ListSources})
	if len(out["sources"].([]object)) != 2 {
		t.Fatal(out)
	}
	g.withdrawalInput(p.Root, pin, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
	if _, err := r.Sources[0].withdraw(t.Context(), pin, "guide.md", ""); err != nil {
		t.Fatal(err)
	}
	if !m.VerifyReply(t.Context(), out, nil) || out["partial"] != true || len(out["sources"].([]object)) != 0 {
		t.Fatal(out)
	}
	if after := m.Read(t.Context(), Query{Operation: ListSources}); after["partial"] != true || len(after["sources"].([]object)) != 0 {
		t.Fatal(after)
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
	g.Expect(p.Root, 1, "commit\n", "cat-file", "-t", base)
	g.Expect(other.Root, 1, "commit\n", "cat-file", "-t", pin)
	m := r.lookup("")
	list := m.Read(t.Context(), Query{Operation: ListSources})
	if sources := list["sources"].([]object); len(sources) != 2 || sources[1]["source"] != "other" {
		t.Error(list)
	}
	for _, query := range []string{"bench", "missing"} {
		g.enumerate(p.Root, base, false, guide)
		g.Expect(p.Root, 1, guide.blob+"\n", "hash-object", "--stdin").Input = guide.text
		g.enumerate(other.Root, pin, query == "bench", green)
		out := m.Read(t.Context(), Query{Operation: SearchDocuments, Text: query})
		if !m.VerifyReply(t.Context(), out, nil) || out["partial"] != true {
			t.Error(out)
		}
	}
	if len(m.hits) != 1 || m.hits[0].Source != "other" {
		t.Fatal("independent result lost", m.hits)
	}
	g.enumerate(other.Root, pin, false, green)
	out := m.Read(t.Context(), Query{Operation: SearchDocuments, Source: "other", Text: "bench"})
	if out["partial"] != nil || len(out["matches"].([]Hit)) != 1 {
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
	g.Tip(p.Root, "main", head, 2)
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
	g.Check()
	if err := os.Remove(filepath.Join(p.Root, "guide.md")); err != nil {
		t.Fatal(err)
	}
	if s.reconcile(t.Context(), w, confirmed) == nil || s.unblocked() {
		t.Fatal("retired registration removed pending withdrawal")
	}
	p.Disabled = false
	fresh := g.openSources(memoryConfig(t, p), map[string]string{p.ID: confirmed}).Sources[0]
	g.CheckTree(p.Root, head, confirmed, "")
	g.Tip(p.Root, "main", confirmed, 2)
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

func TestMemoryPrimaryGuard(t *testing.T) {
	base, head, last := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	t.Run("disabled offline", func(t *testing.T) {
		p := &Source{SourceRef: &sources.SourceRef{ID: "away", Root: filepath.Join(t.TempDir(), "offline"), Branch: "main", Kind: "primary", Disabled: true}}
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
		g.Expect(checkout, 2, admin+"\n"+admin+"\n", "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir")
		g.Expect(checkout, 2, checkout+"\n", "rev-parse", "--show-toplevel")
		g.Expect(checkout, 1, "", "check-ref-format", "refs/heads/main")
		g.Tip(checkout, "main", base, 1)
		r, err := loadMemory(g.context(), memoryConfig(t, p))
		if err != nil {
			t.Fatal(err)
		}
		g.Expect(checkout, 2, "commit\n", "cat-file", "-t", base)
		turn := initialGuideScope(t, r)
		other := stationFiles(t, "other", "red bench")
		gitDirectory(t, other)
		memoryWrite(t, filepath.Join(linked, ".git"), "gitdir: "+filepath.ToSlash(filepath.Join(other.Root, ".git"))+"\n")
		if turn.scope.reusable(turn.scope.registry.Snapshot(t.Context(), "")) {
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
		g.Tip(a.Root, "main", head, 1)
		if err == nil || b.primaryCurrent(head) {
			t.Fatal("concurrent reconciler cleared hold")
		}
		g.CheckTree(a.Root, base, head, "")
		g.Tip(a.Root, "main", head, 2)
		if err = a.reconcile(t.Context(), w, head); err != nil {
			t.Fatal(err)
		}
		later := gitDocument{"next.md", strings.Repeat("2", 40), "next"}
		memoryWrite(t, filepath.Join(a.Root, later.path), later.text)
		g.withdrawalInput(a.Root, last, later)
		next, err := a.withdraw(t.Context(), last, later.path, "")
		g.Tip(a.Root, "main", last, 1)
		if err != nil || b.reconcile(t.Context(), w, head) == nil || !a.canPublish(next) {
			t.Fatal("newer hold lost", err)
		}
	})
	t.Run("delayed list", func(t *testing.T) {
		g := newGitRequests(t)
		r := g.primary(base)
		root := r.Sources[0].Root
		g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
		m := r.lookup("")
		list := m.Read(t.Context(), Query{Operation: ListSources})
		turn := &checkedLookup{scope: &checkedEvidence{registry: r}, lookup: m}
		if !r.IsCurrent() || !m.VerifyReply(t.Context(), list, &turn.scope.Evidence) || len(list["sources"].([]object)) != 1 {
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
		g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
		if !turn.scope.valid() || !turn.scope.reusable(r.Snapshot(t.Context(), "")) {
			t.Fatal("replayed empty result")
		}
	})
}

const initialGuide = "# Station\n\n## Lobby\nred bench\n"

// Only the initial search uses fixed documents. Each active source gets
// its actual pin. Delivery and all subsequent reads use the live checkout.
func priorSearch(t *testing.T, r *Registry, query, path string, want int, docs ...guideInput) *checkedLookup {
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
	reply := prior.Read(t.Context(), Query{Operation: SearchDocuments, Text: query})
	prior.reader = nil
	turn := &checkedLookup{scope: &checkedEvidence{registry: r}, lookup: prior}
	if !r.IsCurrent() || !prior.VerifyReply(t.Context(), reply, &turn.scope.Evidence) || reply["partial"] == true || len(prior.hits) != want || !turn.scope.valid() {
		t.Fatal(reply)
	}
	for i, hit := range prior.hits {
		if hit.source != prior.sources[i] || hit.Path != path || hit.Version != inputs[hit.source].revision {
			t.Fatal(hit)
		}
	}
	return turn
}

func initialGuideScope(t *testing.T, r *Registry) *checkedLookup {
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
			start := func() *Registry {
				t.Helper()
				g.Bind(root, "main")
				g.Bind(secondary.Root, "main")
				g.Tip(root, "main", base, 1)
				g.Tip(secondary.Root, "main", pin, 1)
				r, err := loadMemory(g.context(), memoryConfig(t, p, secondary))
				if err != nil {
					t.Fatal(err)
				}
				g.Check()
				return r
			}
			r := start()
			src := r.Sources[0]
			g.search(root, base, true, guide)
			g.search(secondary.Root, pin, false, safe)
			turn := primarySearch(t, r, "red bench", 1)
			g.Repository(root, 1)
			g.Tip(root, "main", base, 6)
			g.document(root, base, guide)
			g.Expect(root, 1, guide.blob+"\n", "rev-parse", "--verify", base+":guide.md")
			w, err := src.withdraw(t.Context(), base, "guide.md", replacement)
			if err != nil || !src.canPublish(w) || turn.scope.valid() {
				t.Fatal("local suppression", err)
			}
			if src.reconcile(t.Context(), w, base) == nil || src.reconcile(t.Context(), w, "") == nil {
				t.Fatal("local receipt cleared pending state")
			}
			g.Check()
			restarted := start()
			src = restarted.Sources[0]
			if recovered, err := src.pending(); err != nil || recovered != w {
				t.Fatal(recovered, err)
			}
			masked := func() {
				g.search(root, base, false, guide)
				g.Expect(root, 1, guide.blob+"\n", "hash-object", "--stdin").Input = guide.text
				if !forget {
					g.Expect(root, 1, update.text, "cat-file", "blob", replacement)
				}
			}
			masked()
			g.search(secondary.Root, pin, true, safe)
			hit := primarySearch(t, restarted, "bench", 1).lookup.hits[0]
			if hit.source != restarted.Sources[1] || hit.Path != "guide.md" {
				t.Fatal("withdrawn Primary leaked or independent Secondary lost", hit)
			}
			if restarted.Sources[1].Maintainable() || src.canPublish(primaryWithdrawal{}) {
				t.Fatal("incorrect target")
			}
			g.Tip(root, "main", alias, 1)
			g.CheckTree(root, base, alias, "100644 blob "+guide.blob+"\talias.md\x00"+tree)
			if src.canPublish(w) || src.reconcile(t.Context(), w, alias) == nil {
				t.Fatal("accepted stale work or alias")
			}
			g.Tip(root, "main", head, 1)
			if src.reconcile(t.Context(), w, alias) == nil {
				t.Fatal("wrong receipt")
			}
			masked()
			g.search(secondary.Root, pin, false, safe)
			primarySearch(t, restarted, "red bench", 0)
			g.Check()
			g.CheckTree(root, base, head, tree)
			g.Tip(root, "main", head, 3)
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
		if r.Sources[0].Maintainable() || r.Sources[0].writeBound() {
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
	if old.canPublish(w) || disabled.lookup("") != nil || disabled.Sources[0].canPublish(w) || disabled.Sources[0].Maintainable() {
		t.Fatal("disabled")
	}
	p.Disabled = false
	p.Permission = "read_only"
	if g.openSources(memoryConfig(t, p), pins).Sources[0].canPublish(w) {
		t.Fatal("downgrade")
	}
	p.Permission = "read_write"
	retry := g.openSources(memoryConfig(t, p), pins)
	g.Tip(p.Root, "main", base, 1)
	if !retry.Sources[0].canPublish(w) {
		t.Fatal("retry")
	}
	memoryWrite(t, filepath.Join(old.common, pendingName), "{")
	corrupt := g.openSources(memoryConfig(t, p), pins).Sources[0]
	g.Tip(p.Root, "main", base, 1)
	if corrupt.canPublish(w) || corrupt.primaryCurrent(w.Base) {
		t.Fatal("corrupt recovery")
	}
	alias := &Source{SourceRef: &sources.SourceRef{Kind: "git", Branch: "main", ID: "alias", Root: p.Root}}
	if g.openSources(memoryConfig(t, alias), pins).lookup("") != nil {
		t.Fatal("registration bypassed pending suppression")
	}
	p.Branch = ""
	if _, err := loadMemory(g.context(), memoryConfig(t, p)); err == nil {
		t.Fatal("legacy reservation")
	}
}
