package voice

import (
	"context"
	"encoding/json"
	"fmt"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"testing/fstest"
	"testing/synctest"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
	bolt "go.etcd.io/bbolt"
)

// Share the initial commit but give every test a private checkout and
// object store. Origin and template tests build their own fresh primary.
var primarySeed struct {
	once  sync.Once
	files fstest.MapFS
}

func primaryFixture(t *testing.T) *memorySource {
	t.Helper()
	primarySeed.once.Do(func() {
		primarySeed.files = repositorySnapshot(t, os.DirFS(freshPrimaryFixture(t).Root))
	})
	if primarySeed.files == nil {
		return freshPrimaryFixture(t)
	}
	root := t.TempDir()
	if err := os.CopyFS(root, primarySeed.files); err != nil {
		t.Fatal(err)
	}
	return &memorySource{SourceRef: &sources.SourceRef{ID: "personal", Root: root, Kind: "primary", Branch: "main"}}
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
	parallelGitTest(t)
	p := primaryFixture(t)
	p.Permission = "read_write"
	other := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root, Activity: "tour", Permission: "read_write"}}
	r := memoryFixture(t, p, other)
	old := initialGuideScope(t, r)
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
	next, err := loadMemory(t.Context(), r.Path())
	if err != nil {
		t.Fatal(err)
	}
	if old.scope.valid() || old.lookup.verifyReply(t.Context(), delayed) || delayed["text"] != nil || old.lookup.call(t.Context(), "memory_read", `{"match":1}`)["text"] != nil {
		t.Fatal("old Primary result survived policy change")
	}
	if next.lookup("") != nil || !next.Sources[0].Disabled || next.Sources[0].Permission != "read_write" || next.Sources[1].maintainable() {
		t.Fatal("wrong grant")
	}
	next.Limits.Millis = 60000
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
	parallelGitTest(t)
	p := primaryFixture(t)
	p.Disabled = true
	path := filepath.Join(t.TempDir(), "linked")
	memoryGit(t, p.Root, "clone", "--no-local", p.Root, path)
	other := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: path}}
	r := memoryFixture(t, p, other)
	turn := primarySearch(t, r, "bench", 1)
	moved := filepath.Join(t.TempDir(), "moved")
	if err := os.Rename(path, moved); err != nil {
		t.Fatal(err)
	}
	if out := turn.lookup.call(t.Context(), "memory_read", `{"match":1}`); out["text"] != nil {
		t.Fatal("moved source reused")
	}
	other.Root = moved
	next := memoryFixture(t, p, other)
	primarySearch(t, next, "bench", 1)
}

func TestMemoryIndependentReconnect(t *testing.T) {
	parallelGitTest(t)
	s := primaryFixture(t)
	s.Kind, s.Branch = "git", "main"
	path := filepath.Join(t.TempDir(), "offline")
	p := &memorySource{SourceRef: &sources.SourceRef{ID: "away", Kind: "primary", Disabled: true, Root: path, Branch: "main"}}
	r := memoryFixture(t, p, s)
	if len(r.overlaps) != 0 {
		t.Fatal("unrelated offline warning")
	}
	turn := initialGuideScope(t, r)
	delayed := turn.lookup.call(t.Context(), "memory_read", `{"match":1}`)
	memoryGit(t, s.Root, "worktree", "add", "--detach", path)
	if !turn.scope.valid() || !turn.lookup.verifyReply(t.Context(), delayed) || delayed["text"] != "red bench" {
		t.Fatal("disabled root revoked independent read")
	}
	primarySearch(t, r, "bench", 1)
	if len(r.overlaps) != 0 || len(memoryFixture(t, p, s).overlaps) != 1 {
		t.Fatal("warning was not registration-only")
	}
	memoryGit(t, s.Root, "worktree", "move", path, filepath.Join(t.TempDir(), "away"))
	primarySearch(t, r, "bench", 1)
	if !turn.scope.valid() {
		t.Fatal("disabled move changed enabled grant")
	}
	if err := os.Symlink(s.Root, path); err != nil {
		t.Skip(err)
	}
	if len(memoryFixture(t, p, s).overlaps) != 1 {
		t.Fatal("alias not detected")
	}
	primarySearch(t, r, "bench", 1)
}

func TestMemorySharedPending(t *testing.T) {
	parallelGitTest(t)
	p := primaryFixture(t)
	p.Permission = "read_write"
	ref := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root}}
	r := memoryFixture(t, p, ref)
	r.Limits.Millis = 60000
	m := r.lookup("")
	notes := r.Sources[1]
	m.reader = guideInputs{notes: {revision: m.refs[notes].revision, body: initialGuide}}
	out := m.call(t.Context(), "memory_search", `{"query":"bench","source":"notes"}`)
	m.reader = nil
	turn := &memoryTurn{scope: &memoryScope{registry: r}, lookup: m}
	if !turn.bindSources() || !m.verifyReply(t.Context(), out) || len(m.hits) != 1 || m.hits[0].Source != "notes" {
		t.Fatal(out)
	}
	delayed := m.call(t.Context(), "memory_read", `{"match":1}`)
	if delayed["text"] != "red bench" || delayed["citation"] == nil {
		t.Fatal("missing original reply", delayed)
	}
	base := memoryGit(t, p.Root, "rev-parse", "HEAD")
	if _, err := r.Sources[0].withdraw(t.Context(), base, "guide.md", ""); err != nil {
		t.Fatal(err)
	}
	p.Disabled = true
	if turn.scope.valid() || m.verifyReply(t.Context(), delayed) || delayed["text"] != nil {
		t.Fatal("pending withdrawal replayed through shared checkout")
	}
	primarySearch(t, memoryFixture(t, p, ref), "bench", 0)
}

func TestMemoryInterruptedGeneration(t *testing.T) {
	parallelGitTest(t)
	t.Run("cancel", func(t *testing.T) { checkInterruptedGeneration(t, "cancel") })
	t.Run("disable", func(t *testing.T) { checkInterruptedGeneration(t, "disable") })
	t.Run("write-failure", func(t *testing.T) { checkInterruptedGeneration(t, "write-failure") })
}

func checkInterruptedGeneration(t *testing.T, mode string) {
	disable := mode == "disable"
	fail := mode == "write-failure"
	p := primaryFixture(t)
	p.Permission = "read_write"
	memoryWrite(t, filepath.Join(p.Root, "park.md"), "park bench")
	memoryGit(t, p.Root, "add", "park.md")
	memoryGit(t, p.Root, "commit", "-qm", "park")
	ref := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root, Activity: "tour"}}
	r := memoryFixture(t, p, ref)
	s := r.Sources[0]
	r.Limits.Millis = 60000
	docs := guideInput{body: initialGuide, extra: map[string]string{"park.md": "park bench"}}
	before := priorSearch(t, r, "red bench", "guide.md", 1, docs)
	old := r.lookup("tour")
	old.call(t.Context(), "memory_search", `{"source":"notes","query":"red bench"}`)
	if len(old.hits) != 1 {
		t.Fatal("missing initial Secondary result")
	}
	original := r.Sources[1].baseline.Load().commit
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	check := func(reg *memoryRegistry, disabled bool) {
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
	s.primary.checkpoint = func(step string) {
		if step == "committed" && fail {
			pin, ok := r.snapshot(t.Context(), "tour")[r.Sources[1]]
			if !ok {
				t.Fatal("missing Secondary before generation change")
			}
			scope.retainReference(pin)
		}
		if step == "generation-prepared" && fail {
			// A directory at the destination makes the generation rename fail.
			if err := os.Mkdir(generationPath, 0700); err != nil {
				t.Fatal(err)
			}
		}
		if step == "generation-written" {
			check(r, false)
			if disable {
				sourceCommand(t, r.Path(), true, "", "disable", s.ID)
			}

			cancel()
		}
	}
	if got := priorGuideJob(t, r, "interrupted", before, docs).apply(ctx, forgetNote); got != "committed_reconciliation_pending" || !fail && ctx.Err() == nil {
		t.Fatalf("missed interruption: %s", got)
	}
	if fail {
		if err := os.Remove(generationPath); err != nil {
			t.Fatal(err)
		}
		check(r, false)
		if scope.references.Load() == nil || !scope.reusable(r.snapshot(t.Context(), "tour")) {
			t.Fatal("failed generation write discarded unchanged Secondary scope")
		}
		return
	}
	if disable {
		next, err := reloadMemory(t.Context(), r.Path(), r)
		if err != nil {
			t.Fatal(err)
		}
		check(next, true)
		return
	}
	check(r, false)
	if r.Sources[1].baseline.Load().commit != original {
		t.Fatal("advanced a retained Secondary")
	}
	check(sourceSnapshot(t, r.Path()), false)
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
	pending, ok := r.snapshot(t.Context(), "tour")[r.Sources[1]]
	if !ok || !pending.valid() {
		t.Fatal("missing pending reference")
	}
	other := w
	other.Path = "other.md"
	replace(other)
	if pending.valid() || len(r.snapshot(t.Context(), "tour")) != 0 {
		t.Fatal("binding reused under a different path")
	}
	other = w
	other.Branch = "other"
	replace(other)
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
	parallelGitTest(t)
	p := primaryFixture(t)
	p.Permission = "read_write"
	ref := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root, Activity: "tour"}}
	memoryWrite(t, filepath.Join(p.Root, "park.md"), "park")
	memoryGit(t, p.Root, "add", "park.md")
	memoryGit(t, p.Root, "commit", "-qm", "park")
	r := memoryFixture(t, p, ref)
	r.Limits.Millis = 60000
	service := &voiceService{memory: r}
	service.config.mode = "general"
	service.activities.selection.ID = "tour"
	turn := service.admitMemory(&inputLease{})
	m := turn.lookup
	notes := r.Sources[1]
	m.reader = guideInputs{notes: {revision: m.refs[notes].revision, body: initialGuide, extra: map[string]string{"park.md": "park"}}}
	out := m.call(t.Context(), "memory_search", `{"source":"notes","query":"bench"}`)
	m.reader = nil
	if !turn.bindSources() || !m.verifyReply(t.Context(), out) || out["partial"] == true || len(m.hits) != 1 || m.hits[0].source != notes || m.hits[0].Path != "guide.md" {
		t.Fatal(out)
	}
	delayed := m.call(t.Context(), "memory_read", `{"match":1}`)
	provider := providerAction{dispatch: &providerDispatch{inherited: turn.scope}}
	if !provider.memoryValid() || delayed["text"] == nil {
		t.Fatal("initial answer")
	}
	src := r.Sources[0]
	w, err := src.withdraw(t.Context(), memoryGit(t, p.Root, "rev-parse", "HEAD"), "guide.md", "")
	if err != nil {
		t.Fatal(err)
	}
	memoryGit(t, p.Root, "rm", "guide.md")
	memoryGit(t, p.Root, "commit", "-qm", "forget")
	if err := src.reconcile(t.Context(), w, memoryGit(t, p.Root, "rev-parse", "HEAD")); err != nil {
		t.Fatal(err)
	}
	// No scope or lookup check occurred during the entire hold.
	if provider.memoryValid() || turn.scope.valid() || m.verifyReply(t.Context(), delayed) || delayed["text"] != nil {
		t.Fatal("old answer revived")
	}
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
	parallelGitTest(t)
	p := primaryFixture(t)
	root := filepath.Join(t.TempDir(), "linked")
	memorySeparateClone(t, p.Root, root)
	memoryGit(t, root, "update-ref", "refs/worktree/memory", "HEAD")
	memoryGit(t, root, "symbolic-ref", "HEAD", "refs/worktree/memory")
	r := memoryFixture(t, &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: root}})
	turn := primarySearch(t, r, "bench", 1)
	out := turn.lookup.call(t.Context(), "memory_read", `{"match":1}`)
	if !turn.lookup.verifyReply(t.Context(), out) || out["text"] == nil || len(*turn.scope.references.Load()) != 1 {
		t.Fatal("repeated read lost or duplicated dependency", out)
	}
	memoryGit(t, root, "commit", "--allow-empty", "-qm", "advance")
	if !turn.scope.valid() || !turn.scope.reusable(r.snapshot(t.Context(), "")) {
		t.Fatal("worktree ref refresh")
	}
	primarySearch(t, r, "bench", 1)
}

func TestMemoryRecoveryStoreIdentity(t *testing.T) {
	parallelGitTest(t)
	p := primaryFixture(t)
	r := memoryFixture(t, p)
	turn := primarySearch(t, r, "bench", 1)
	other := initialGuideScope(t, r)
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
			parallelGitTest(t)
			p := primaryFixture(t)
			r := memoryFixture(t, p, memoryStation(t, "green", "green bench"))
			r.Limits.Millis = 60000
			m := r.lookup("")
			a, b := r.Sources[0], r.Sources[1]
			m.reader = guideInputs{
				a: {revision: m.refs[a].revision, body: initialGuide},
				b: {revision: m.refs[b].revision, body: "# Station\n\n## Lobby\ngreen bench\n"},
			}
			out := m.call(t.Context(), "memory_search", `{"query":"bench"}`)
			m.reader = nil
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
				memoryWrite(t, filepath.Join(p.Root, ".git", "objects", "info", "alternates"), "")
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
	parallelGitTest(t)
	p := primaryFixture(t)
	notes := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root}}
	r := memoryFixture(t, p, notes)
	r.Limits.Millis = 60000
	base := memoryGit(t, p.Root, "rev-parse", "HEAD")
	pins := r.snapshot(t.Context(), "")
	update := func(text string) {
		memoryWrite(t, filepath.Join(p.Root, "guide.md"), text)
		memoryGit(t, p.Root, "commit", "-qam", text)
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
		read := m.call(t.Context(), "memory_read", fmt.Sprintf(`{"match":%d}`, i+1))
		update(fmt.Sprintf("advance %d", i))
		if !m.verifyReply(t.Context(), read) || read["text"] != "red bench" {
			t.Fatal(read)
		}
	}
	action := providerAction{dispatch: &providerDispatch{inherited: turn.scope}}
	update("queued")
	if !action.memoryValid() || !turn.scope.valid() || !turn.scope.reusable(r.snapshot(t.Context(), "")) {
		t.Fatal("wrong delivery or next-turn eligibility")
	}
	primarySearch(t, r, "bench", 2)
	primarySearch(t, memoryFixture(t, p, notes), "queued", 2)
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
	parallelGitTest(t)
	p := primaryFixture(t)
	notes := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root}}
	other := primaryFixture(t)
	other.Kind, other.ID, other.Branch = "git", "other", "main"
	r := memoryFixture(t, p, notes, other)
	r.Limits.Millis = 60000
	lookup := r.lookup("")
	result := lookup.call(t.Context(), "memory_search", `{"source":"notes","query":"bench"}`)
	turn := &memoryTurn{scope: &memoryScope{registry: r}, lookup: lookup}
	if !turn.bindSources() || !lookup.verifyReply(t.Context(), result) || len(lookup.hits) != 1 || len(*turn.scope.references.Load()) != 1 {
		t.Fatal(result)
	}
	memoryGit(t, other.Root, "commit", "--allow-empty", "-qm", "unrelated")
	if !turn.scope.reusable(r.snapshot(t.Context(), "")) {
		t.Fatal("unrelated checkout invalidated result")
	}
	memoryGit(t, p.Root, "rm", "guide.md")
	memoryGit(t, p.Root, "commit", "-qm", "external deletion")
	if !turn.scope.valid() || !turn.scope.reusable(r.snapshot(t.Context(), "")) {
		t.Fatal("stale Secondary answer")
	}
	fresh := r.lookup("")
	fresh.call(t.Context(), "memory_search", `{"source":"notes","query":"bench"}`)
	if len(fresh.hits) != 1 {
		t.Fatal("external deletion changed the pinned revision")
	}
}

func TestMemoryReconciledRewind(t *testing.T) {
	parallelGitTest(t)
	p := primaryFixture(t)
	p.Permission = "read_write"
	r := memoryFixture(t, p)
	src := r.Sources[0]
	turn := initialGuideScope(t, r)
	base := turn.lookup.hits[0].Version
	delayed := turn.lookup.call(t.Context(), "memory_read", `{"match":1}`)
	w, err := src.withdraw(t.Context(), base, "guide.md", "")
	if err != nil {
		t.Fatal(err)
	}
	memoryGit(t, p.Root, "rm", "guide.md")
	memoryGit(t, p.Root, "commit", "-qm", "forget")
	if err := src.reconcile(t.Context(), w, memoryGit(t, p.Root, "rev-parse", "HEAD")); err != nil {
		t.Fatal(err)
	}
	memoryGit(t, p.Root, "update-ref", "refs/heads/main", base)
	if turn.scope.valid() || turn.lookup.verifyReply(t.Context(), delayed) || turn.lookup.call(t.Context(), "memory_read", `{"match":1}`)["text"] != nil {
		t.Fatal("old handle or context revived")
	}
	primarySearch(t, r, "bench", 0)
}

func TestMemoryDetachedSecondary(t *testing.T) {
	parallelGitTest(t)
	p := primaryFixture(t)
	p.Permission = "read_write"
	linked := filepath.Join(t.TempDir(), "linked")
	memorySeparateClone(t, p.Root, linked)
	memoryGit(t, linked, "switch", "--detach")
	s := &memorySource{SourceRef: &sources.SourceRef{ID: "independent", Kind: "git", Branch: "main", Root: linked}}
	r := memoryFixture(t, p, s)
	base := memoryGit(t, p.Root, "rev-parse", "HEAD")
	w, err := r.Sources[0].withdraw(t.Context(), base, "guide.md", "")
	if err != nil {
		t.Fatal(err)
	}
	primarySearch(t, r, "bench", 1)
	memoryGit(t, p.Root, "rm", "guide.md")
	memoryGit(t, p.Root, "commit", "-qm", "forget")
	if err := r.Sources[0].reconcile(t.Context(), w, memoryGit(t, p.Root, "rev-parse", "HEAD")); err != nil {
		t.Fatal(err)
	}
	turn := primarySearch(t, r, "bench", 1)
	if hit := turn.lookup.hits[0]; hit.Source != s.ID || hit.Version != base {
		t.Fatal("incorrect detached provenance")
	}
	another := filepath.Join(t.TempDir(), "another")
	memoryGit(t, p.Root, "worktree", "add", "--detach", another)
	pointer, err := os.ReadFile(filepath.Join(another, ".git"))
	if err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(linked, ".git"), string(pointer))
	if _, err := r.Sources[1].revision(t.Context()); err == nil || turn.scope.reusable(r.snapshot(t.Context(), "")) {
		t.Fatal("retargeted clone to linked worktree")
	}
}

func TestMemorySecondaryPointer(t *testing.T) {
	parallelGitTest(t)
	p := primaryFixture(t)
	linked := filepath.Join(t.TempDir(), "linked")
	memorySeparateClone(t, p.Root, linked)
	s := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: linked, Disabled: true}}
	p.Disabled = true
	if pairs := memoryFixture(t, p, s).overlaps; len(pairs) != 0 {
		t.Errorf("independent clone warning %v", pairs)
	}
	s.Disabled = false
	turn := primarySearch(t, memoryFixture(t, s), "bench", 1)
	other := primaryFixture(t)
	memoryWrite(t, filepath.Join(linked, ".git"), "gitdir: "+filepath.ToSlash(filepath.Join(other.Root, ".git"))+"\n")
	if turn.scope.reusable(turn.scope.registry.snapshot(t.Context(), "")) {
		t.Fatal("retargeted checkout retained")
	}
}

func TestMemorySecondaryListHold(t *testing.T) {
	parallelGitTest(t)
	p := primaryFixture(t)
	p.Permission = "read_write"
	ref := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root, Activity: "tour"}}
	r := memoryFixture(t, p, ref)
	m := r.lookup("tour")
	out := m.call(t.Context(), "memory_list", "{}")
	if len(out["sources"].([]object)) != 2 {
		t.Fatal(out)
	}
	if _, err := r.Sources[0].withdraw(t.Context(), memoryGit(t, p.Root, "rev-parse", "HEAD"), "guide.md", ""); err != nil {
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
	parallelGitTest(t)
	p := primaryFixture(t)
	r := memoryFixture(t, p)
	turn := initialGuideScope(t, r)
	memoryGit(t, p.Root, "commit", "--allow-empty", "-qm", "ordinary advance")
	if !turn.scope.valid() {
		t.Fatal("lost pinned delivery")
	}
	p.Disabled = true
	config := memoryConfig(t, p)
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
	parallelGitTest(t)
	p := primaryFixture(t)
	main := p.Root
	linked, other := filepath.Join(t.TempDir(), "linked"), filepath.Join(t.TempDir(), "other")
	memorySeparateClone(t, main, linked)
	memoryGit(t, main, "worktree", "add", "--detach", other)
	p.Root = linked
	notes := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: main, Activity: "tour"}}
	r := memoryFixture(t, p, notes)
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
	memoryGit(t, linked, "commit", "--allow-empty", "-qm", "ordinary update")
	if !continuation.memoryValid() || !audio.state.memory.valid() {
		t.Fatal("moving the branch interrupted pinned delivery")
	}

	// Retarget the clone to an unsupported checkout during delivery.
	pointer, err := os.ReadFile(filepath.Join(other, ".git"))
	if err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(linked, ".git"), string(pointer))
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
	parallelGitTest(t)
	p := primaryFixture(t)
	p.Permission = "read_write"
	r := memoryFixture(t, p, memoryStation(t, "other", "green bench"))
	if _, err := r.Sources[0].withdraw(t.Context(), memoryGit(t, p.Root, "rev-parse", "HEAD"), "guide.md", ""); err != nil {
		t.Fatal(err)
	}
	m := r.lookup("")
	list := m.call(t.Context(), "memory_list", "{}")
	if sources := list["sources"].([]object); len(sources) != 2 || sources[1]["source"] != "other" {
		t.Error(list)
	}
	for _, query := range []string{"bench", "missing"} {
		out := m.call(t.Context(), "memory_search", `{"query":"`+query+`"}`)
		if !m.verifyReply(t.Context(), out) || out["partial"] != true {
			t.Error(out)
		}
	}
	if len(m.hits) != 1 || m.hits[0].Source != "other" {
		t.Fatal("independent result lost", m.hits)
	}
	out := m.call(t.Context(), "memory_search", `{"source":"other","query":"bench"}`)
	if out["partial"] != nil || len(out["matches"].([]memoryHit)) != 1 {
		t.Fatal(out)
	}
}

func TestMemoryGrantDuringResolution(t *testing.T) {
	parallelGitTest(t)
	p := primaryFixture(t)
	p.Permission = "read_write"
	r := memoryFixture(t, p)
	s := r.Sources[0]
	head := memoryGit(t, p.Root, "rev-parse", "HEAD")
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
	memoryGit(t, p.Root, "rm", "guide.md")
	memoryGit(t, p.Root, "commit", "-qm", "forget")
	confirmed := memoryGit(t, p.Root, "rev-parse", "HEAD")
	if s.reconcile(t.Context(), w, confirmed) == nil || s.unblocked() {
		t.Fatal("retired registration removed pending withdrawal")
	}
	p.Disabled = false
	fresh := memoryFixture(t, p).Sources[0]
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
	parallelGitTest(t)
	t.Run("queued", func(t *testing.T) { checkMemoryCompletion(t, false, false) })
	t.Run("during transcript", func(t *testing.T) { checkMemoryCompletion(t, true, false) })
	t.Run("ordinary update", func(t *testing.T) { checkMemoryCompletion(t, true, true) })
}

func checkMemoryCompletion(t *testing.T, duringTranscript, advance bool) {
	var turn *memoryTurn
	if advance {
		turn = primarySearch(t, memoryFixture(t, primaryFixture(t)), "bench", 1)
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
				memoryGit(t, p.Root, "commit", "--allow-empty", "-qm", "ordinary update")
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
	parallelGitTest(t)
	t.Run("disabled offline", func(t *testing.T) {
		p := &memorySource{SourceRef: &sources.SourceRef{ID: "away", Root: filepath.Join(t.TempDir(), "offline"), Branch: "main", Kind: "primary", Disabled: true}}
		r := memoryFixture(t, p, memoryStation(t, "other", "safe"))
		primarySearch(t, r, "safe", 1)
	})
	t.Run("worktree pointer", func(t *testing.T) {
		p := primaryFixture(t)
		linked := filepath.Join(t.TempDir(), "linked")
		memorySeparateClone(t, p.Root, linked)
		p.Root = linked
		turn := primarySearch(t, memoryFixture(t, p), "bench", 1)
		other := primaryFixture(t)
		memoryWrite(t, filepath.Join(linked, ".git"), "gitdir: "+filepath.ToSlash(filepath.Join(other.Root, ".git"))+"\n")
		if turn.scope.reusable(turn.scope.registry.snapshot(t.Context(), "")) {
			t.Fatal("old checkout still eligible")
		}
	})
	t.Run("shared lock", func(t *testing.T) {
		p := primaryFixture(t)
		p.Permission = "read_write"
		a := memoryFixture(t, p).Sources[0]
		b := memoryFixture(t, p).Sources[0]
		base := memoryGit(t, p.Root, "rev-parse", "HEAD")
		w, err := a.withdraw(t.Context(), base, "guide.md", "")
		if err != nil {
			t.Fatal(err)
		}
		memoryGit(t, p.Root, "rm", "guide.md")
		memoryGit(t, p.Root, "commit", "-qm", "remove")
		head := memoryGit(t, p.Root, "rev-parse", "HEAD")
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
		if err == nil || b.primaryCurrent(head) {
			t.Fatal("concurrent reconciler cleared hold")
		}
		if err = a.reconcile(t.Context(), w, head); err != nil {
			t.Fatal(err)
		}
		memoryWrite(t, filepath.Join(p.Root, "next.md"), "next")
		memoryGit(t, p.Root, "add", ".")
		memoryGit(t, p.Root, "commit", "-qm", "next")
		next, err := a.withdraw(t.Context(), memoryGit(t, p.Root, "rev-parse", "HEAD"), "next.md", "")
		if err != nil || b.reconcile(t.Context(), w, head) == nil || !a.canPublish(next) {
			t.Fatal("newer hold lost", err)
		}
	})
	t.Run("delayed list", func(t *testing.T) {
		p := primaryFixture(t)
		p.Permission = "read_write"
		r := memoryFixture(t, p)
		m := r.lookup("")
		list := m.call(t.Context(), "memory_list", "{}")
		turn := &memoryTurn{scope: &memoryScope{registry: r}, lookup: m}
		if !turn.bindSources() || !m.verifyReply(t.Context(), list) || len(list["sources"].([]object)) != 1 {
			t.Fatal(list)
		}
		_, err := r.Sources[0].withdraw(t.Context(), memoryGit(t, p.Root, "rev-parse", "HEAD"), "guide.md", "")
		if err != nil || turn.scope.valid() {
			t.Fatal("withdrawn list", err)
		}
	})
	t.Run("empty search", func(t *testing.T) {
		p := primaryFixture(t)
		r := memoryFixture(t, p)
		turn := primarySearch(t, r, "added", 0)
		memoryWrite(t, filepath.Join(p.Root, "guide.md"), "added")
		memoryGit(t, p.Root, "commit", "-qam", "sync")
		if !turn.scope.valid() || !turn.scope.reusable(r.snapshot(t.Context(), "")) {
			t.Fatal("replayed empty result")
		}
	})
}

func TestMemoryPrimarySync(t *testing.T) {
	parallelGitTest(t)
	p, _ := changeRepositories(t)
	root := p.Root
	for _, dir := range []string{"inbox", ".rio", "drafts", "pending"} {
		if err := os.Mkdir(filepath.Join(root, dir), 0700); err != nil {
			t.Fatal(err)
		}
		memoryWrite(t, filepath.Join(root, dir, "private.md"), "hidden")
	}
	memoryGit(t, root, "add", ".")
	memoryGit(t, root, "commit", "-qm", "metadata")
	memoryGit(t, root, "pack-refs", "--all")
	r := memoryFixture(t, p)
	primarySearch(t, r, "hidden", 0)
	memoryWrite(t, filepath.Join(root, "guide.md"), "unpublished")
	primarySearch(t, r, "unpublished", 0)
	turn := primarySearch(t, r, "red bench", 1)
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
	history := s.workingHistory(op)
	if !strings.Contains(history.text, "red summary") || history.scope != turn.scope {
		t.Fatal(history)
	}
	memoryWrite(t, filepath.Join(root, "guide.md"), "green clock")
	memoryGit(t, root, "commit", "-qam", "user edit")
	primarySearch(t, r, "red bench", 1)
	requestSync(t, r, "push", "pushed")
	if history.scope.reusable(r.snapshot(t.Context(), "")) || !turn.scope.valid() || !turn.lookup.verifyReply(t.Context(), result) || result["text"] != "red bench" {
		t.Fatal("external edit changed the current turn or failed to retire history")
	}
	if h := s.workingHistory(op); strings.Contains(h.text, "red") || !strings.Contains(h.text, "other") {
		t.Fatal(h)
	}
	primarySearch(t, r, "green clock", 1)
	memoryGit(t, root, "switch", "-qc", "scratch")
	memoryWrite(t, filepath.Join(root, "guide.md"), "unrelated branch")
	memoryGit(t, root, "commit", "-qam", "scratch")
	primarySearch(t, r, "unrelated", 0)
	memoryGit(t, root, "switch", "-q", "main")
	memoryWrite(t, filepath.Join(root, "guide.md"), "silver lamp")
	memoryGit(t, root, "commit", "-qam", "external agent")
	s.shared.restart()
	op.sharedID = s.shared.ID()
	if s.workingHistory(op).text != "" {
		t.Fatal("old conversation reused")
	}
	primarySearch(t, r, "green clock", 1)
	requestSync(t, r, "sync", "pushed")
	freshTurn := s.admitMemory(&inputLease{})
	answer := freshTurn.lookup.call(t.Context(), "memory_search", `{"query":"silver lamp"}`)
	if !freshTurn.bindSources() || !freshTurn.lookup.verifyReply(t.Context(), answer) || freshTurn.scope.references.Load() == nil {
		t.Fatal("fresh lookup")
	}
	s.recordExchange(transcript("silver lamp"), freshTurn.scope, 1)
	replacement := s.workingHistory(op)
	if !strings.Contains(replacement.text, "silver lamp") || !replacement.scope.valid() {
		t.Fatal("provider replacement")
	}
	if !(providerAction{dispatch: &providerDispatch{inherited: replacement.scope}}).memoryValid() {
		t.Fatal("current provider dispatch denied")
	}
	clone := filepath.Join(t.TempDir(), "host")
	memoryGit(t, root, "clone", "--no-local", "-q", root, clone)
	second := *p
	ref := *p.SourceRef
	second.SourceRef = &ref
	second.Root = clone
	fresh := memoryFixture(t, &second)
	delayed := primarySearch(t, fresh, "silver lamp", 1)
	memoryGit(t, root, "rm", "guide.md")
	memoryGit(t, root, "commit", "-qm", "delete")
	memoryGit(t, clone, "pull", "--ff-only")
	requestSync(t, r, "sync", "pushed")
	if replacement.scope.reusable(r.snapshot(t.Context(), "")) {
		t.Fatal("stale provider dispatch")
	}
	if !delayed.scope.valid() || delayed.lookup.call(t.Context(), "memory_read", `{"match":1}`)["text"] != "silver lamp" {
		t.Fatal("stale match")
	}
	primarySearch(t, fresh, "silver lamp", 1)
	requestSync(t, fresh, "sync", "up_to_date")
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
	t.Parallel()
	for _, forget := range []bool{false, true} {
		t.Run(map[bool]string{true: "forget", false: "correct"}[forget], func(t *testing.T) {
			parallelGitTest(t)
			p := primaryFixture(t)
			p.Permission = "read_write"
			secondary := memoryStation(t, "other", "safe bench")
			secondary.Permission = "read_write"
			r := memoryFixture(t, p, secondary)
			src := r.Sources[0]
			base := memoryGit(t, p.Root, "rev-parse", "HEAD")
			turn := priorSearch(t, r, "red bench", "guide.md", 1, guideInput{body: initialGuide}, guideInput{body: "# Station\n\n## Lobby\nsafe bench\n"})
			replacement := ""
			if !forget {
				memoryWrite(t, filepath.Join(p.Root, "guide.md"), "new lamp")
				replacement = memoryGit(t, p.Root, "hash-object", "guide.md")
			}
			w, err := src.withdraw(t.Context(), base, "guide.md", replacement)
			if err != nil || !src.canPublish(w) || turn.scope.valid() {
				t.Fatal("local suppression", err)
			}
			if src.reconcile(t.Context(), w, base) == nil || src.reconcile(t.Context(), w, "") == nil {
				t.Fatal("local receipt cleared pending state")
			}
			restarted := memoryFixture(t, p, secondary)
			src = restarted.Sources[0]
			if recovered, err := src.pending(); err != nil || recovered != w {
				t.Fatal(recovered, err)
			}
			hit := primarySearch(t, restarted, "bench", 1).lookup.hits[0]
			if hit.source != restarted.Sources[1] || hit.Path != "guide.md" {
				t.Fatal("withdrawn Primary leaked or independent Secondary lost", hit)
			}
			if restarted.Sources[1].maintainable() || src.canPublish(primaryWithdrawal{}) {
				t.Fatal("incorrect target")
			}
			if forget {
				memoryGit(t, p.Root, "rm", "guide.md")
			}
			original := memoryGit(t, p.Root, "show", base+":guide.md")
			memoryWrite(t, filepath.Join(p.Root, "alias.md"), original+"\n")
			memoryGit(t, p.Root, "add", ".")
			memoryGit(t, p.Root, "commit", "-qm", "stale alias")
			alias := memoryGit(t, p.Root, "rev-parse", "HEAD")
			if src.canPublish(w) || src.reconcile(t.Context(), w, alias) == nil {
				t.Fatal("accepted stale work or alias")
			}
			memoryGit(t, p.Root, "rm", "alias.md")
			memoryGit(t, p.Root, "commit", "-qm", "apply")
			head := memoryGit(t, p.Root, "rev-parse", "HEAD")
			if src.reconcile(t.Context(), w, alias) == nil {
				t.Fatal("wrong receipt")
			}
			primarySearch(t, restarted, "red bench", 0)
			if err := src.reconcile(t.Context(), w, head); err != nil {
				t.Fatal(err)
			}
			if src.canPublish(w) || !src.primaryCurrent(head) || turn.scope.valid() {
				t.Fatal("stale retry")
			}
			primarySearch(t, restarted, "red bench", 0)
			if !forget {
				primarySearch(t, restarted, "new lamp", 1)
			}
			if memoryGit(t, p.Root, "show", base+":guide.md") != original {
				t.Fatal("history changed")
			}
			if data, err := os.ReadFile(filepath.Join(secondary.Root, "guide.md")); err != nil || string(data) != "# Station\n\n## Lobby\nsafe bench\n" {
				t.Fatal("secondary changed")
			}
		})
	}
}

func TestMemoryPrimaryAccess(t *testing.T) {
	parallelGitTest(t)
	p := primaryFixture(t)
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
	if _, err := loadMemory(t.Context(), memoryConfig(t, p)); err == nil {
		t.Fatal("unknown permission")
	}
	p.Permission = "read_write"
	r := memoryFixture(t, p)
	old := r.Sources[0]
	turn := primarySearch(t, r, "bench", 1)
	w, err := old.withdraw(t.Context(), turn.lookup.hits[0].Version, "guide.md", "")
	if err != nil {
		t.Fatal(err)
	}
	p.Disabled = true
	memoryWrite(t, r.Path(), "{}")
	disabled := memoryFixture(t, p)
	if old.canPublish(w) || disabled.lookup("") != nil || disabled.Sources[0].canPublish(w) || disabled.Sources[0].maintainable() {
		t.Fatal("disabled")
	}
	p.Disabled = false
	p.Permission = "read_only"
	if memoryFixture(t, p).Sources[0].canPublish(w) {
		t.Fatal("downgrade")
	}
	p.Permission = "read_write"
	if !memoryFixture(t, p).Sources[0].canPublish(w) {
		t.Fatal("retry")
	}
	memoryWrite(t, filepath.Join(old.common, pendingName), "{")
	corrupt := memoryFixture(t, p).Sources[0]
	if corrupt.canPublish(w) || corrupt.primaryCurrent(w.Base) {
		t.Fatal("corrupt recovery")
	}
	alias := &memorySource{SourceRef: &sources.SourceRef{Kind: "git", Branch: "main", ID: "alias", Root: p.Root}}
	if memoryFixture(t, alias).lookup("") != nil {
		t.Fatal("registration bypassed pending suppression")
	}
	p.Branch = ""
	if _, err := loadMemory(t.Context(), memoryConfig(t, p)); err == nil {
		t.Fatal("legacy reservation")
	}
}
