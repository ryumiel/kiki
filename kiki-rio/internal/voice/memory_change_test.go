package voice

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"io/fs"
	"net"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"testing/fstest"
	"testing/synctest"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

const (
	addNote     = `{"action":"add","original":"","text":"Blue boat"}`
	correctNote = `{"action":"correct","original":"red bench","text":"blue bench"}`
	forgetNote  = `{"action":"forget","original":"red bench","text":""}`
)

func (j *memoryJob) apply(ctx context.Context, raw string) string {
	return j.executeChange(ctx, raw)["status"].(string)
}

// These integration tests own independent checkouts and origins. Cap
// concurrent Git workloads even on high-core hosts to avoid starving
// timeout-sensitive workers. Tests changing process state stay serial.
var gitTestSlots = make(chan struct{}, 5)

func parallelGitTest(t *testing.T) {
	t.Helper()
	t.Parallel()
	gitTestSlots <- struct{}{}
	t.Cleanup(func() { <-gitTestSlots })
}

func changeFixture(t *testing.T) (*memoryRegistry, string) {
	t.Helper()
	p, origin := changeRepositories(t)
	return memoryFixture(t, p), origin
}

// Only the snapshot survives the creating test. Each caller gets new files
// (including the index, refs and objects) and a private writable origin.
type changeRepositorySeed struct {
	once             sync.Once
	checkout, origin fstest.MapFS
}

func repositorySnapshot(t *testing.T, source fs.FS) fstest.MapFS {
	t.Helper()
	snapshot := fstest.MapFS{}
	err := fs.WalkDir(source, ".", func(name string, entry fs.DirEntry, err error) error {
		if err != nil || name == "." {
			return err
		}
		info, err := entry.Info()
		if err != nil {
			return err
		}
		file := &fstest.MapFile{Mode: info.Mode()}
		switch {
		case info.IsDir():
			// Preserve empty Git directories as well.
		case info.Mode().IsRegular():
			file.Data, err = fs.ReadFile(source, name)
			if err != nil {
				return err
			}
		default:
			// Let Git recreate template links without following them.
			return &fs.PathError{Op: "snapshot", Path: name, Err: fs.ErrInvalid}
		}
		snapshot[name] = file
		return nil
	})
	if err != nil {
		t.Logf("using fresh Git fixtures: %v", err)
		return nil
	}
	return snapshot
}

func freshChangeRepositories(t *testing.T) (*memorySource, string) {
	t.Helper()
	p := freshPrimaryFixture(t)
	origin := t.TempDir()
	memoryGit(t, origin, "init", "--bare", "-b", "main")
	memoryGit(t, p.Root, "remote", "add", "origin", origin)
	memoryGit(t, p.Root, "push", "origin", "main")
	p.Permission = "read_write"
	return p, origin
}

var changeSeed changeRepositorySeed

func changeRepositories(t *testing.T) (*memorySource, string) {
	t.Helper()
	return changeSeed.repositories(t)
}

func (seed *changeRepositorySeed) repositories(t *testing.T) (*memorySource, string) {
	t.Helper()
	seed.once.Do(func() {
		p, origin := freshChangeRepositories(t)
		seed.checkout = repositorySnapshot(t, os.DirFS(p.Root))
		if seed.checkout != nil {
			seed.origin = repositorySnapshot(t, os.DirFS(origin))
		}
	})
	if seed.origin == nil {
		return freshChangeRepositories(t)
	}
	root, origin := t.TempDir(), t.TempDir()
	if err := os.CopyFS(root, seed.checkout); err != nil {
		t.Fatal(err)
	}
	if err := os.CopyFS(origin, seed.origin); err != nil {
		t.Fatal(err)
	}
	memoryGit(t, root, "remote", "set-url", "origin", origin)
	return &memorySource{SourceRef: &sources.SourceRef{ID: "personal", Root: root, Kind: "primary", Branch: "main", Permission: "read_write"}}, origin
}

func TestRepositorySnapshot(t *testing.T) {
	// A backslash is part of a POSIX filename, even on a Windows test host.
	const name = "info/proof\\note"
	const contents = "example\x00\xff"
	src := fstest.MapFS{name: {Data: []byte(contents), Mode: 0755}, "empty": {Mode: fs.ModeDir | 0755}}
	snapshot := repositorySnapshot(t, src)
	if snapshot == nil {
		t.Fatal("regular template not reusable")
	}
	src[name].Data[0] = 'x'
	data, err := fs.ReadFile(snapshot, name)
	if err != nil || string(data) != contents {
		t.Fatalf("template contents = %q, %v", data, err)
	}
	info, err := fs.Stat(snapshot, name)
	if err != nil || info.Mode().Perm() != 0755 {
		t.Fatal("lost template mode", err)
	}
	empty, err := fs.Stat(snapshot, "empty")
	if err != nil || !empty.IsDir() {
		t.Fatal("lost empty directory", err)
	}
}

func TestChangeRepositoryTemplateLink(t *testing.T) {
	template := t.TempDir()
	memoryWrite(t, filepath.Join(template, "note"), "example")
	if err := os.Symlink("note", filepath.Join(template, "example")); err != nil {
		t.Skipf("symlinks unavailable: %v", err)
	}
	t.Setenv("GIT_TEMPLATE_DIR", template)
	var seed changeRepositorySeed
	for range 2 {
		p, origin := seed.repositories(t)
		for _, dir := range []string{filepath.Join(p.Root, ".git"), origin} {
			target, err := os.Readlink(filepath.Join(dir, "example"))
			if err != nil || target != "note" {
				t.Fatalf("template link = %q, %v", target, err)
			}
		}
		if memoryGit(t, p.Root, "rev-parse", "HEAD") != memoryGit(t, origin, "rev-parse", "main") {
			t.Fatal("missing initial push")
		}
	}
}

func TestChangeRepositoriesIsolated(t *testing.T) {
	a, remote := changeRepositories(t)
	b, other := changeRepositories(t)
	// Fresh fixtures may have different commit timestamps. Compare trees.
	base := memoryGit(t, b.Root, "rev-parse", "HEAD^{tree}")
	memoryWrite(t, filepath.Join(a.Root, "guide.md"), "private")
	memoryGit(t, a.Root, "commit", "-qam", "private")
	memoryGit(t, a.Root, "push", "origin", "main")
	if memoryGit(t, remote, "rev-parse", "main^{tree}") == base {
		t.Fatal("private push missing")
	}
	check := func(p *memorySource, origin string) {
		t.Helper()
		if memoryGit(t, p.Root, "rev-parse", "HEAD^{tree}") != base || memoryGit(t, origin, "rev-parse", "main^{tree}") != base || memoryGit(t, p.Root, "status", "--porcelain") != "" {
			t.Fatal("fixture mutation leaked")
		}
	}
	check(b, other)
	check(changeRepositories(t))
}

func admittedJob(t *testing.T, r *memoryRegistry, id string) *memoryJob {
	t.Helper()
	j := r.lookup("").changeJob("operation", id)
	if j == nil {
		t.Fatal("no job")
	}
	return j
}

// Recovery and transfer tests start from the single red-bench guide in
// freshPrimaryFixture. Only the initial search input is supplied. The patch
// still checks the base blob and mode before publishing.
func initialGuideJob(t *testing.T, r *memoryRegistry, id string) *memoryJob {
	t.Helper()
	j := admittedJob(t, r, id)
	if j.base == "" {
		t.Fatal("missing initial commit")
	}
	j.lookup.reader = guideInputs{j.source: {revision: j.base, body: initialGuide}}
	return j
}

// Only reuse the input before any transition, for the same registered
// Primary and the revision witnessed by the earlier search.
func priorGuideJob(t *testing.T, r *memoryRegistry, id string, prior *memoryTurn, doc guideInput) *memoryJob {
	t.Helper()
	j := admittedJob(t, r, id)
	hit := prior.lookup.hits[0]
	if hit.source != j.source || hit.Source != j.source.ID || hit.Path != "guide.md" || hit.Generation != j.source.generation || hit.Version != j.base {
		t.Fatal("initial citation belongs to another registration or commit")
	}
	ref, ok := prior.lookup.refs[j.source]
	if !ok || ref.source != j.source || !ref.valid() || ref.revision != j.base ||
		ref.generation != j.generation || ref.repository != j.repository || !prior.scope.valid() {
		t.Fatal("initial recovery generation or repository changed")
	}
	doc.revision = j.base
	j.lookup.reader = guideInputs{j.source: doc}
	return j
}

func requestSync(t *testing.T, r *memoryRegistry, action, want string) {
	t.Helper()
	if got := admittedJob(t, r, action).synchronize(t.Context(), `{"action":"`+action+`"}`); got != want {
		t.Fatalf("%s got %s want %s", action, got, want)
	}
}

func TestExplicitMemoryLocalTurn(t *testing.T) {
	g := newGitRequests(t)
	base, corrected, forgotten := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	r := g.primary(base)
	s := r.Sources[0]
	root := s.Root
	red := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	blue := gitDocument{"guide.md", strings.Repeat("3", 40), "# Station\n\n## Lobby\nblue bench\n"}
	empty := editedGuide()
	g.search(root, base, true, red)
	prior := primarySearch(t, r, "red bench", 1)
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "correct")
	g.enumerate(root, base, true, red)
	g.publication(j, memoryEdit{Action: "correct", Original: "red bench", Text: "blue bench"}, red, blue, corrected, blue.entry())
	if got := j.apply(t.Context(), correctNote); got != changeCommitted || prior.scope.valid() || s.baseline.Load().commit != corrected {
		t.Fatal(got)
	}
	g.check()
	g.search(root, corrected, true, blue)
	fresh := primarySearch(t, r, "blue bench", 1)
	g.expect(root, 1, "commit\n", "cat-file", "-t", corrected)
	j = admittedJob(t, r, "forget")
	g.enumerate(root, corrected, true, blue)
	g.publication(j, memoryEdit{Action: "forget", Original: "blue bench"}, blue, empty, forgotten, empty.entry())
	if got := j.apply(t.Context(), strings.ReplaceAll(forgetNote, "red bench", "blue bench")); got != changeCommitted || fresh.scope.valid() || s.baseline.Load().commit != forgotten {
		t.Fatal(got)
	}
	g.check()
	g.search(root, forgotten, false, empty)
	primarySearch(t, r, "bench", 0)
	g.expect(root, 1, "commit\n", "cat-file", "-t", forgotten)
	g.tip(root, "main", forgotten, 2)
	g.clean(root, 1)
	g.expect(root, 1, "", "remote", "get-url", "--all", "origin").result.exitCode = 2
	requestSync(t, r, "sync", "origin_unavailable")
	g.check()
	g.bind(root, "main")
	g.tip(root, "main", forgotten, 1)
	r, err := loadMemory(g.context(), r.Path())
	if err != nil || !s.unblocked() || r.Sources[0].baseline.Load().commit != forgotten {
		t.Fatal("wrong history after restart", err)
	}
	g.search(root, forgotten, false, empty)
	primarySearch(t, r, "bench", 0)
}

func TestExplicitMemorySync(t *testing.T) {
	parallelGitTest(t)
	// Start ahead of origin. TestExplicitMemoryPrune checks the local add.
	r, remote, _ := aheadFixture(t)
	root := r.Sources[0].Root
	// Only an independent receiver and checkout can show that the objects
	// survived disposal of Rio's temporary transport directory.
	requestSync(t, r, "push", "pushed")
	if memoryGit(t, remote, "rev-parse", "main") != memoryGit(t, root, "rev-parse", "HEAD") {
		t.Fatal("receiver did not advance")
	}
	other := t.TempDir()
	memoryGit(t, other, "clone", remote, ".")
	memoryWrite(t, filepath.Join(other, "guide.md"), "external push")
	memoryGit(t, other, "commit", "-am", "user edit")
	memoryGit(t, other, "push", "origin", "main")
	requestSync(t, r, "pull", "pulled")
	primarySearch(t, r, "external", 1)
	if memoryGit(t, remote, "rev-parse", "main") != memoryGit(t, root, "rev-parse", "HEAD") || memoryGit(t, root, "status", "--porcelain") != "" {
		t.Fatal("local checkout not current")
	}
}

func TestExplicitMemorySyncDirection(t *testing.T) {
	g := newGitRequests(t)
	base, local, remote := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	const dest = "https://example.invalid/notes"
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	g.tip(root, "main", base, 3)
	g.clean(root, 2)
	g.origin(root, dest, 3)
	done := g.transfers(r.Sources[0], listOrigin(dest, base))
	requestSync(t, r, "sync", "up_to_date")
	done()

	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "sync")
	note := gitDocument{"memories/" + j.id + ".md", strings.Repeat("d", 40), "Blue boat\n"}
	g.publication(j, memoryEdit{Action: "add", Text: "Blue boat"}, gitDocument{}, note, local, "")
	if got := j.apply(t.Context(), addNote); got != changeCommitted {
		t.Fatal(got)
	}
	g.check()
	done = g.fetchOnly(r, dest, local, base, base)
	g.expect(root, 1, "", "merge-base", "--is-ancestor", local, base).result.exitCode = 1
	g.expect(root, 1, "", "merge-base", "--is-ancestor", base, local)
	requestSync(t, r, "pull", "local_ahead")
	done()
	g.push(r, "sync", dest, local, local, base)
	done = g.fetchOnly(r, dest, local, remote, remote)
	g.expect(root, 1, "", "merge-base", "--is-ancestor", local, remote)
	requestSync(t, r, "push", "pull_required")
	done()
	g.fastForward(r, "sync", dest, local, remote)
	g.search(root, remote, true, gitDocument{"guide.md", strings.Repeat("e", 40), "external sync"}, note)
	primarySearch(t, r, "external", 1)
}

func TestExplicitMemoryDirtyCheckout(t *testing.T) {
	for _, kind := range []string{"dirty", "staged", "merge", "wrong-branch"} {
		t.Run(kind, func(t *testing.T) {
			g := newGitRequests(t)
			base := strings.Repeat("a", 40)
			r := g.primary(base)
			root := r.Sources[0].Root
			g.expect(root, 2, "commit\n", "cat-file", "-t", base)
			j := admittedJob(t, r, kind)
			g.tip(root, "main", base, 2)
			g.expect(root, 1, "", "ls-tree", "-z", base, "--", "memories/"+j.id+".md")
			before := initialGuide
			switch kind {
			case "dirty", "staged":
				before = "operator edit"
				memoryWrite(t, filepath.Join(root, "guide.md"), before)
				status := " M guide.md\n"
				if kind == "staged" {
					status = "M  guide.md\n"
				}
				g.expect(root, 2, "refs/heads/main\n", "symbolic-ref", "--quiet", "HEAD")
				g.expect(root, 2, status, "status", "--porcelain=v1", "--untracked-files=normal", "--ignore-submodules=none")
			case "merge":
				memoryWrite(t, filepath.Join(root, ".git", "MERGE_HEAD"), j.base+"\n")
			case "wrong-branch":
				g.expect(root, 2, "refs/heads/elsewhere\n", "symbolic-ref", "--quiet", "HEAD")
			}
			if got := j.apply(t.Context(), addNote); got != "checkout_blocked" {
				t.Fatal(got)
			}
			requestSync(t, r, "sync", "checkout_blocked")
			if data, err := os.ReadFile(filepath.Join(root, "guide.md")); err != nil || string(data) != before || j.source.baseline.Load().commit != base {
				t.Fatal("changed checkout")
			}
		})
	}
	g := newGitRequests(t)
	base := strings.Repeat("a", 40)
	r := g.primary(base)
	g.expect(r.Sources[0].Root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "retired")
	r.Retire()
	if j.synchronize(t.Context(), "{\"action\":\"push\"}") != changeHeld {
		t.Fatal("revoked grant")
	}
}

func (g *gitRequests) changeGuide(r *memoryRegistry, id, action, base, next string) *memoryJob {
	t := g.t
	t.Helper()
	g.expect(r.Sources[0].Root, 1, "commit\n", "cat-file", "-t", base)
	j := initialGuideJob(t, r, id)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	edited, args := editedGuide(), forgetNote
	e := memoryEdit{Action: action, Original: "red bench"}
	if action == "correct" {
		args, e.Text = correctNote, "blue bench"
		edited.text = "# Station\n\n## Lobby\nblue bench\n"
	}
	g.publication(j, e, guide, edited, next, edited.entry())
	if got := j.apply(t.Context(), args); got != changeCommitted || j.source.baseline.Load().commit != next {
		t.Fatal(got)
	}
	g.check()
	return j
}

func TestExplicitMemoryEdit(t *testing.T) {
	t.Parallel()
	for _, tc := range []struct{ name, args string }{{"correct", correctNote}, {"forget", forgetNote}} {
		t.Run(tc.name, func(t *testing.T) {
			g := newGitRequests(t)
			base, next := strings.Repeat("a", 40), strings.Repeat("c", 40)
			r := g.primary(base)
			// Check the exact replacement, parent, mode, pending ref and
			// reconciliation. Neither request is allowed to contact origin.
			j := g.changeGuide(r, "1", tc.name, base, next)
			if !j.source.unblocked() {
				t.Fatal("local withdrawal not reconciled")
			}
			j.lookup.reader = nil
			if got := j.apply(t.Context(), strings.ReplaceAll(tc.args, "bench", "chair")); got != changeHeld {
				t.Fatal(got)
			}
		})
	}
	t.Run("add", func(t *testing.T) {
		g := newGitRequests(t)
		base, next := strings.Repeat("a", 40), strings.Repeat("c", 40)
		r := g.primary(base)
		g.expect(r.Sources[0].Root, 1, "commit\n", "cat-file", "-t", base)
		j := admittedJob(t, r, "1")
		note := gitDocument{"memories/" + j.id + ".md", strings.Repeat("d", 40), "Blue boat\n"}
		g.publication(j, memoryEdit{Action: "add", Text: "Blue boat"}, gitDocument{}, note, next, "")
		if got := j.apply(t.Context(), addNote); got != changeCommitted || j.source.baseline.Load().commit != next {
			t.Fatal(got)
		}
		g.check()
		if got := j.apply(t.Context(), strings.ReplaceAll(addNote, "boat", "cat")); got != changeHeld {
			t.Fatal(got)
		}
	})
}

func TestExplicitMemoryGuards(t *testing.T) {
	g := newGitRequests(t)
	base, advanced := strings.Repeat("a", 40), strings.Repeat("b", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	g.tip(root, "main", base, 1)
	j := initialGuideJob(t, r, "1")
	s := j.source
	if got := j.apply(t.Context(), strings.Replace(correctNote, "red bench", "zebra", 1)); got != changeClarify {
		t.Fatal(got)
	}
	j.lookup.reader = nil
	g.check()
	g.tip(root, "main", advanced, 1)
	if got := j.apply(t.Context(), correctNote); got != changeHeld {
		t.Fatal(got)
	}
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	j = admittedJob(t, r, "2")
	if err := s.advanceRecoveryGeneration(newConversationID()); err != nil {
		t.Fatal(err)
	}
	if got := j.apply(t.Context(), addNote); got != changeHeld {
		t.Fatal(got)
	}
	r = g.openSources(memoryConfig(t, s), map[string]string{s.ID: advanced})
	g.expect(root, 1, "commit\n", "cat-file", "-t", advanced)
	j = admittedJob(t, r, "3")
	if err := os.Rename(r.Path(), filepath.Join(filepath.Dir(r.Path()), "old")); err != nil {
		t.Fatal(err)
	}
	if got := j.apply(t.Context(), forgetNote); got != changeHeld {
		t.Fatal(got)
	}
	g.check()
	secondary := stationFiles(t, "secondary", "blue")
	gitDirectory(t, secondary)
	other := g.openSources(memoryConfig(t, secondary), map[string]string{secondary.ID: base})
	g.expect(secondary.Root, 1, "commit\n", "cat-file", "-t", base)
	if other.lookup("").changeJob("operation", "1") != nil {
		t.Fatal("secondary offered write")
	}
}

func TestExplicitMemoryLostReply(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := initialGuideJob(t, r, "lost")
	original := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	updated := gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\nblue bench\n"}
	g.throughMerge(j, memoryEdit{Action: "correct", Original: "red bench", Text: "blue bench"}, original, updated, next)
	j.source.primary.checkpoint = func(step string) {
		if step == "committed" {
			runtime.Goexit()
		}
	}
	done := make(chan struct{})
	go func() { defer close(done); j.apply(t.Context(), correctNote) }()
	<-done
	if j.source.unblocked() {
		t.Fatal("missing hold before recovery")
	}
	g.check()
	g.bind(root, "main")
	g.tip(root, "main", next, 2)
	g.expect(root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+j.id, next)
	g.checkTree(root, base, next, updated.entry())
	g.tip(root, "main", next, 2)
	restarted, err := loadMemory(g.context(), r.Path())
	if err != nil || !restarted.Sources[0].unblocked() || restarted.Sources[0].baseline.Load().commit != next {
		t.Fatal("missing recovery", err)
	}
	g.search(root, next, true, updated)
	primarySearch(t, restarted, "blue bench", 1)
}

func TestExplicitMemoryFirstCreation(t *testing.T) {
	parallelGitTest(t)
	remote := t.TempDir()
	memoryGit(t, remote, "init", "--bare", "-b", "main")
	var jobs []*memoryJob
	for _, id := range []string{"a", "b"} {
		p := &memorySource{SourceRef: &sources.SourceRef{ID: id, Kind: "primary", Permission: "read_write", Branch: "main", Root: t.TempDir()}}
		memoryGit(t, p.Root, "init", "-b", "main")
		memoryGit(t, p.Root, "remote", "add", "origin", remote)
		jobs = append(jobs, admittedJob(t, memoryFixture(t, p), id))
	}
	start := make(chan struct{})
	done := make(chan string, 2)
	for _, j := range jobs {
		go func() { <-start; done <- j.apply(t.Context(), addNote) }()
	}
	close(start)
	a, b := <-done, <-done
	if a != changeCommitted || b != changeCommitted || memoryGit(t, remote, "for-each-ref") != "" {
		t.Fatal(a, b)
	}
	requestSync(t, jobs[0].source.registry, "push", "pushed")
	requestSync(t, jobs[1].source.registry, "sync", "diverged")
}

// General realtime tests keep a single five-second connection deadline
// across lookup, publication and transcript delivery. Run them serially
// so other Git integrations cannot consume that budget.
func TestExplicitMemoryRealtime(t *testing.T) {
	for _, tc := range []struct{ name, args, want string }{
		{"add", addNote, changeCommitted}, {"correct", correctNote, changeCommitted}, {"forget", forgetNote, changeCommitted},
	} {
		t.Run(tc.name, func(t *testing.T) { testChangeRealtime(t, tc.args, tc.want) })
	}
}

func TestBlockedMemoryEditClock(t *testing.T) {
	t.Run("General", func(t *testing.T) { runChangeRealtime(t, "forget", "checkout_blocked", false) })
	t.Run("DCS", func(t *testing.T) { runChangeRealtime(t, "forget", "checkout_blocked", true) })
}

func TestMemoryEditAfterLookup(t *testing.T) {
	for _, action := range []string{"correct", "forget"} {
		t.Run(action, func(t *testing.T) { testChangeRealtime(t, action, changeCommitted) })
	}
}

func TestMemoryEditPartialAtDelivery(t *testing.T) {
	t.Parallel()
	primary := stationFiles(t, "personal", "red bench")
	primary.Kind, primary.Permission = "primary", "read_write"
	r := decisionRegistry(t, primary, stationFiles(t, "other", "garden"))
	m, _ := guideLookup(t, r, "", "red bench", "garden")
	turn := memoryTurn{lookup: m, scope: &memoryScope{registry: r}, change: m.changeJob("op", "1"), intent: "forget"}
	m.scope = turn.scope
	result := m.call(t.Context(), "memory_search", `{"query":"bench"}`)
	turn.trackEdit("memory_search", result)
	if turn.editMatch != 1 || len(m.negative) != 1 {
		t.Fatal(result)
	}
	otherRoot := r.Sources[1].Root
	if err := os.Rename(otherRoot, filepath.Join(t.TempDir(), "away")); err != nil {
		t.Fatal(err)
	}
	if !m.verifyReply(t.Context(), result) || result["partial"] != true {
		t.Fatal(result)
	}
	read := m.call(t.Context(), "memory_read", `{"match":1}`)
	turn.trackEdit("memory_read", read)
	if read["text"] != "red bench" || turn.editTarget != "" {
		t.Fatal("partial coverage must permit reading only", read)
	}
}

func TestMemoryEditRetiredPreamble(t *testing.T) {
	ctx, retire := context.WithCancel(t.Context())
	author := &baseAuthor{ctx: ctx, retire: retire, peer: &voiceAttachment{}}
	p := &voiceAttachment{attachment: &attachment{session: &conversation{}, send: func(object) error { return nil }}, epoch: &deliveryEpoch{}}
	g := &generation{origin: p, epoch: p.epoch, base: &baseDefinition{general: true, author: author}, stop: func() {}}
	s := &voiceService{current: p, generation: g, operation: &voiceOperation{ctx: t.Context()}, events: make(chan any, 1)}
	ref := maintenancePin(t)
	r := ref.source.registry
	m := r.lookupAt("", memorySnapshot{ref.source: ref})
	g.memory = &memoryTurn{scope: &memoryScope{registry: r}, lookup: m, change: m.changeJob("op", "1")}
	if g.memory.change == nil {
		t.Fatal("missing write grant before retirement")
	}
	g.tools.memoryAfterAudio = &calls.Call{Name: "memory_change", Arguments: addNote}
	retire()
	s.resumeToolAfterAudio(p)
	s.workers.Wait()
	if s.generation != nil || g.memory.pending != nil || len(s.events) != 0 {
		t.Fatal("retired proposal dispatched")
	}
}

func TestMemoryEditIntentBoundary(t *testing.T) {
	src := &memorySource{}
	h := memoryHit{Match: 1, Target: "current", source: src}
	for _, tc := range []struct {
		name   string
		result object
	}{
		{"partial", object{"matches": []memoryHit{h}, "partial": true}},
		{"ambiguous", object{"matches": []memoryHit{h, h}}},
		{"other", object{"matches": []memoryHit{{Match: 1, Target: "other", source: &memorySource{}}}}},
	} {
		turn := memoryTurn{lookup: &memoryLookup{}, scope: &memoryScope{}, change: &memoryJob{source: src}, intent: "forget"}
		turn.trackEdit("memory_search", tc.result)
		if turn.intent != "" {
			t.Fatal(tc.name)
		}
	}
	turn := memoryTurn{lookup: &memoryLookup{}, scope: &memoryScope{}, change: &memoryJob{source: src}}
	if turn.searchArgs(`{"query":"bench","intent":"lookup"}`) != `{"query":"bench"}` || turn.intent != "" {
		t.Fatal("ordinary lookup enabled a change")
	}
	turn.calls = 1
	turn.searchArgs(`{"query":"bench","intent":"forget"}`)
	if turn.intent != "" {
		t.Fatal("late intent")
	}
	turn.scope.rememberTargets([]memoryHit{h})
	turn.intent, turn.editTarget = "forget", "current"
	for _, args := range []string{correctNote, addNote, forgetNote, `{"action":"forget","original":"red bench","target":"old","text":""}`, `{"action":"correct","original":"red bench","target":"current","text":"changed"}`} {
		if turn.bindEdit(args) {
			t.Fatal(args)
		}
	}
}

func TestExplicitMemorySyncRealtime(t *testing.T) {
	testChangeRealtime(t, `{"action":"push"}`, "pushed")
}

func testChangeRealtime(t *testing.T, args, want string) {
	t.Helper()
	runChangeRealtime(t, args, want, false)
}

func expectMemoryRequest(t *testing.T, c *serviceConfig, r *memoryRegistry, requests *atomic.Int32, toolName, expected, want string) {
	t.Helper()
	c.memoryRequest = func(job *memoryJob, ctx context.Context, name, raw string) object {
		pin, ok := job.lookup.refs[job.source]
		if requests.Add(1) != 1 || ctx.Err() != nil ||
			!ok || !pin.valid() || job.source != r.Sources[0] || job.id == "" ||
			job.base != pin.revision || job.repository != pin.repository || job.generation != pin.generation ||
			name != toolName || raw != expected {
			t.Errorf("unexpected memory request %q %q", name, raw)
			return object{"status": changeHeld}
		}
		reply := object{"status": want}
		if expected == recordFeedback {
			reply["sync_status"] = "pushed"
			if want == changeHeld {
				reply["sync_status"] = "skipped"
			}
		}
		return reply
	}
}

// ExplicitMemoryPrune covers adding an ordinary note. For tests which
// start from a local commit, prepare that history before opening the turn.
func commitOrdinaryNote(t *testing.T, root, text string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Join(root, "memories"), 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(root, "memories", "ordinary.md"), text+"\n")
	memoryGit(t, root, "add", "memories/ordinary.md")
	memoryGit(t, root, "commit", "-qm", "Ordinary note")
}

// Use a real local commit ahead of a private origin when only the push
// is under test. ExplicitMemorySync exercises publication before sync.
func aheadFixture(t *testing.T) (*memoryRegistry, string, string) {
	t.Helper()
	primary, origin := changeRepositories(t)
	base := memoryGit(t, origin, "rev-parse", "main")
	commitOrdinaryNote(t, primary.Root, "Blue boat")
	if memoryGit(t, primary.Root, "rev-parse", "HEAD") == base {
		t.Fatal("missing local commit ahead of origin")
	}
	return memoryFixture(t, primary), origin, base
}

func runChangeRealtime(t *testing.T, args, want string, dcs bool) {
	blockedEdit := want == "checkout_blocked"
	deviceTime := !dcs && (args == recordFeedback || blockedEdit)
	// For edits of a live citation, exercise lookup, delivery and publication
	// against exact command responses. ExplicitMemoryPrune checks the checkout.
	controlled := args == recordFeedback || args == addNote || args == correctNote || args == forgetNote || dcs && want == "pushed"
	var r *memoryRegistry
	lookup := args == "correct" || args == "forget"
	var g *gitRequests
	base, nextOID := strings.Repeat("a", 40), strings.Repeat("b", 40)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	if controlled {
		r = maintenancePin(t).source.registry
	} else if want == "pushed" {
		g = newGitRequests(t)
		r = g.primary(nextOID)
		g.expect(r.Sources[0].Root, 2, "commit\n", "cat-file", "-t", nextOID)
		t.Cleanup(g.expectPush(r.Sources[0], "https://example.invalid/turn", nextOID, base))
	} else if lookup {
		g = newGitRequests(t)
		r = g.primary(base)
		root := r.Sources[0].Root
		g.expect(root, 1, "commit\n", "cat-file", "-t", base)
		g.search(root, base, true, guide)
		g.read(root, base, guide)
	} else {
		t.Fatal("unexpected realtime scenario")
	}
	toolName := "memory_change"
	if want == "pushed" {
		toolName = "memory_sync"
	}
	var requests atomic.Int32
	expected := args
	f := newRealtimeTransportFixture(t, func(ln net.Listener) net.Listener {
		if dcs || deviceTime {
			return &capabilityFixtureListener{Listener: ln}
		}
		return &sharedFixtureListener{Listener: ln}
	}, nil, func(c *serviceConfig) {
		c.fixtureMemory = r
		if controlled {
			expectMemoryRequest(t, c, r, &requests, toolName, expected, want)
		}
		if dcs {
			c.coreRelayGrant = func(e capabilityEnrollment) (coreRelayGrant, bool) {
				return coreRelayGrant{coreRef: fixtureCoreRef, name: "Fixture"}, e.device == ([16]byte{1})
			}
		}
	}, realtimeTestTransport{eventDriven: true})
	var p peer
	var snap object
	if dcs {
		p, snap = joinMemoryActivity(t, f.ln)
	} else if deviceTime {
		p, snap = capabilityPeer(t, f.ln)
		expectSharedFrame(p, "conversation_ready", snap, "0")
		p.read("capability_availability")
		if got := publishClock(p, 20, true); got["result"] != "ok" {
			t.Fatal(got)
		}
		p.read("capability_availability")
	} else {
		p, snap = joinShared(t, f.ln, object{"type": "hello", "request_id": 1, "version": 3})
		expectSharedFrame(p, "conversation_ready", snap, "0")
	}
	p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	p.reply(2)
	p.status(nil, false, false)
	p.send(object{"type": "start", "request_id": 3})
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	expectSharedEvent(p, "conversation_event", snap, "1", "state")
	f.watch(f.peers)
	pcm := testPCM(4, 1)
	sendTurn(p, op, 4, 1, pcm)
	f.commit(pcm)
	f.provider(f.committed("pilot-1"))
	response := f.wsCommand("response.create")["response"].(object)
	offers := make(map[string]int)
	for _, tool := range response["tools"].([]any) {
		offers[tool.(object)["name"].(string)]++
	}
	if offers[reportProblemName] != 0 || dcs && offers["memory_observe"] != 0 {
		t.Fatal(offers)
	}
	for _, name := range []string{toolName, "memory_sync"} {
		if offers[name] != 1 {
			t.Fatalf("initial response offered %s %d times, want exactly once", name, offers[name])
		}
	}
	mixed := deviceTime || dcs && (args == recordFeedback || args == addNote || blockedEdit)
	if blockedEdit {
		question := "What is the real-world time?"
		if dcs {
			question = "What is the mission time?"
		}
		f.provider(pilotFinal("pilot-1", question+" Forget the red bench."))
	} else if deviceTime {
		if offers[deviceClockCapability] != 1 {
			t.Fatal(offers)
		}
		f.provider(pilotFinal("pilot-1", "What is the real-world time? Record that units were missing and sync it."))
	} else if mixed {
		request := "What is the mission time? Record that units were missing and sync it."
		if args == addNote {
			request = "What is the mission time? Remember Blue boat."
		}
		f.provider(pilotFinal("pilot-1", request))
	} else if want == changeHeld {
		f.provider(pilotFinal("pilot-1", "What is two plus two? Record that units were missing and sync it."))
	}
	if lookup {
		for i, name := range []string{"memory_search", "memory_read"} {
			arg := `{"match":1}`
			if i == 0 {
				arg = `{"query":"bench","intent":"` + args + `"}`
			}
			f.provider(object{"type": "response.created", "response": object{"id": name, "metadata": response["metadata"]}})
			f.provider(object{"type": "response.done", "response": object{"id": name, "status": "completed", "output": []object{{"id": "item-" + name, "type": "function_call", "status": "completed", "call_id": "call-" + name, "name": name, "arguments": arg}}}})
			item := f.wsCommand("conversation.item.create")["item"].(object)
			response = f.wsCommand("response.create")["response"].(object)
			edit := false
			for _, tool := range response["tools"].([]any) {
				n := tool.(object)["name"].(string)
				if n == "memory_change" {
					edit = true
				}
				if !memoryName(n) || n == "memory_observe" || n == "memory_sync" {
					t.Fatal(n)
				}
			}
			if edit != (i == 1) {
				t.Fatal(item, response)
			}
			if i == 1 {
				var read struct {
					Citation memoryHit
					Text     string
				}
				if json.Unmarshal([]byte(item["output"].(string)), &read) != nil || read.Citation.Target == "" || read.Text != "red bench" {
					t.Fatal(item)
				}
				text := ""
				if args == "correct" {
					text = "blue bench"
				}
				e := memoryEdit{Action: args, Target: read.Citation.Target, Original: read.Text, Text: text}
				raw, _ := json.Marshal(e)
				g.check()
				root := r.Sources[0].Root
				if blockedEdit {
					g.tip(root, "main", base, 1)
					g.document(root, base, guide)
					g.expect(root, 1, guide.entry(), "ls-tree", "-z", base, "--", guide.path)
					g.expect(root, 1, "refs/heads/main\n", "symbolic-ref", "--quiet", "HEAD")
					g.expect(root, 1, " M guide.md\n", "status", "--porcelain=v1", "--untracked-files=normal", "--ignore-submodules=none")
				} else {
					g.expect(root, 1, "commit\n", "cat-file", "-t", base)
					job := r.lookup("").changeJob(op.(string), "1")
					if job == nil {
						t.Fatal("missing turn pin")
					}
					edited := editedGuide()
					if args == "correct" {
						edited.text = "# Station\n\n## Lobby\nblue bench\n"
					}
					g.publication(job, e, guide, edited, nextOID, edited.entry())
				}
				args = string(raw)
			}
		}
	}
	if blockedEdit {
		memoryWrite(t, filepath.Join(r.Sources[0].Root, "guide.md"), "operator edit")
	}
	f.provider(object{"type": "response.created", "response": object{"id": "explicit", "metadata": response["metadata"]}})
	f.provider(object{"type": "response.done", "response": object{"id": "explicit", "status": "completed", "output": []object{{"id": "item", "type": "function_call", "status": "completed", "call_id": "call", "name": toolName, "arguments": args}}}})
	if lookup && !blockedEdit {
		p.reply(5)
		msg := expectSharedEvent(p, "conversation_event", snap, "2", "transcript")
		if status := p.read("status"); status["reason"] != "operation_ended" || status["operation_id"] != nil {
			t.Fatal(status)
		}
		if !strings.Contains(msg["text"].(string), want) || r.Sources[0].baseline.Load().commit != nextOID {
			t.Fatal(msg)
		}
		return
	}
	item := f.wsCommand("conversation.item.create")["item"].(object)
	if !strings.Contains(item["output"].(string), want) {
		t.Fatal(item)
	}
	next := f.wsCommand("response.create")["response"].(object)
	if deviceTime {
		tools, _ := next["tools"].([]any)
		if len(tools) != 1 || tools[0].(object)["name"] != deviceClockCapability || next["tool_choice"] != "auto" {
			t.Fatal("expected only the device clock", tools)
		}
		p.reply(5)
		expectSharedEvent(p, "conversation_event", snap, "2", "transcript")
		f.provider(object{"type": "response.created", "response": object{"id": "device-clock", "metadata": next["metadata"]}})
		f.provider(clockTerminal("device-clock"))
		call := p.read("capability_invoke")
		if call["capability_id"] != deviceClockCapability || call["read_only"] != true {
			t.Fatal(call)
		}
		p.send(object{"type": capabilityResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"], "call_id": call["call_id"], "conversation_id": call["conversation_id"], "result": "executed", "output": object{"local_time": "2026-12-12T01:01:01Z"}})
		if event := expectSharedEvent(p, "conversation_event", snap, "3", "outcome"); event["record"].(object)["result"] != "executed" {
			t.Fatal(event)
		}
		read := f.wsCommand("conversation.item.create")["item"].(object)
		if !strings.Contains(read["output"].(string), "01:01:01") {
			t.Fatal(read)
		}
		next = f.wsCommand("response.create")["response"].(object)
	} else if mixed {
		tools, _ := next["tools"].([]any)
		if len(tools) != 1 || tools[0].(object)["name"] != "read_simulator_clock" || next["tool_choice"] != "auto" {
			t.Fatal("expected only the authorized clock read", tools)
		}
		p.reply(5)
		expectSharedEvent(p, "conversation_event", snap, "2", "transcript")
		f.provider(object{"type": "response.created", "response": object{"id": "first-clock", "metadata": next["metadata"]}})
		f.provider(dcsToolTerminal("clock", "read_simulator_clock", "{}"))
		call := p.read("core_relay_invoke")
		if call["capability_id"] != "fixture-clock" || call["read_only"] != true {
			t.Fatal(call)
		}
		clock := object{"status": "current", "data": object{
			"local_date": "2026-12-12", "local": "01:01:01",
			"zulu_date": "2026-12-12", "zulu": "01:01:01", "elapsed": 3661,
		}}
		p.send(object{"type": coreRelayResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"], "call_id": call["call_id"], "conversation_id": call["conversation_id"], "result": "executed", "output": object{"data": clock, "observation": object{"binding": memoryClockBinding(), "scopes": object{"test": "v1"}}}})
		read := f.wsCommand("conversation.item.create")["item"].(object)
		if !strings.Contains(read["output"].(string), "01:01:01") {
			t.Fatal(read)
		}
		next = f.wsCommand("response.create")["response"].(object)
		if event := expectSharedEvent(p, "conversation_event", snap, "3", "outcome"); event["record"].(object)["result"] != "executed" {
			t.Fatal(event)
		}
	}
	if tools, _ := next["tools"].([]any); len(tools) > 0 {
		t.Fatal("reopened tools", tools)
	}
	if want == changeHeld || mixed {
		if want == changeHeld && !strings.Contains(item["output"].(string), "skipped") {
			t.Fatal(item)
		}
		if !mixed {
			p.reply(5)
			expectSharedEvent(p, "conversation_event", snap, "2", "transcript")
		}
		f.provider(object{"type": "response.created", "response": object{"id": "answer", "metadata": next["metadata"]}})
		f.provider(responsePCM("answer", pcm))
		p.status(op, false, true)
		p.read("output_audio")
		f.provider(responsePartDone("answer"))
		terminal := responseTerminal("answer")
		answer := "Four. The note was not saved."
		seq := "3"
		if mixed {
			seq = "4"
			answer = "01:01:01. The note was not saved."
			if want == changeCommitted {
				answer = "01:01:01. Saved and synchronized."
				if args == addNote {
					answer = "01:01:01. Saved locally."
				}
			}
		}
		terminal["response"].(object)["output"].([]object)[0]["content"].([]object)[0]["transcript"] = answer
		f.provider(terminal)
		p.read("output_done")
		if event := expectSharedEvent(p, "conversation_event", snap, seq, "transcript"); event["text"] != answer {
			t.Fatal(event)
		}
		f.noCreate()
	}
	if args == recordFeedback && want == changeCommitted {
		var result object
		if json.Unmarshal([]byte(item["output"].(string)), &result) != nil || result["sync_status"] != "pushed" {
			t.Fatal(item)
		}
	}
	if controlled {
		if requests.Load() != 1 {
			t.Fatal("expected exactly one memory request")
		}
		return
	}
	if blockedEdit {
		body, err := os.ReadFile(filepath.Join(r.Sources[0].Root, "guide.md"))
		if err != nil || string(body) != "operator edit" || r.Sources[0].baseline.Load().commit != base {
			t.Fatal("overwrote operator edit", err)
		}
		return
	}
	if want != "pushed" || r.Sources[0].baseline.Load().commit != nextOID {
		t.Fatal("wrong synchronized revision")
	}
}

func TestExplicitMemoryOfflineGrant(t *testing.T) {
	g := newGitRequests(t)
	base, clean, next := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	g.changeGuide(r, "offline", "forget", base, clean)
	const dest = "https://example.invalid/offline"
	g.expect(root, 1, "commit\n", "cat-file", "-t", clean)
	g.tip(root, "main", clean, 2)
	g.clean(root, 1)
	g.origin(root, dest, 2)
	list := listOrigin(dest, "")
	list.output, list.exitCode = "", 128
	done := g.transfers(r.Sources[0], list)
	requestSync(t, r, "sync", "sync_failed")
	done()
	g.search(root, clean, false, editedGuide())
	primarySearch(t, r, "bench", 0)
	g.expect(root, 1, "commit\n", "cat-file", "-t", clean)
	j := admittedJob(t, r, "after")
	note := gitDocument{"memories/" + j.id + ".md", strings.Repeat("3", 40), "Blue boat\n"}
	g.publication(j, memoryEdit{Action: "add", Text: "Blue boat"}, gitDocument{}, note, next, "")
	if got := j.apply(t.Context(), addNote); got != changeCommitted || j.source.baseline.Load().commit != next {
		t.Fatal(got)
	}
}

func TestExplicitMemoryMovedDuringFetch(t *testing.T) {
	g := newGitRequests(t)
	base, advertised, moved := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	const dest = "https://example.invalid/notes"
	r := g.primary(base)
	root := r.Sources[0].Root
	before := 0
	r.Sources[0].primary.checkpoint = func(step string) {
		if step == "before-fetch" {
			before++
		}
	}
	done := g.fetchOnly(r, dest, base, advertised, moved)
	requestSync(t, r, "pull", "sync_failed")
	done()
	if before != 1 || r.Sources[0].baseline.Load().commit != base {
		t.Fatal("advanced to a superseded tip")
	}
	done = g.fetchOnly(r, dest, base, moved, moved)
	g.expect(root, 1, "", "merge-base", "--is-ancestor", base, moved)
	g.expect(root, 1, "refs/heads/other\n", "symbolic-ref", "--quiet", "HEAD")
	requestSync(t, r, "pull", "checkout_blocked")
	done()
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	if got := primaryReference(r.snapshot(t.Context(), "")); before != 2 || got.revision != base {
		t.Fatal("failed sync changed baseline")
	}
	r.Sources[0].primary.checkpoint = nil
	g.fastForward(r, "pull", dest, base, moved)
}

func TestExplicitMemoryRemoteConflict(t *testing.T) {
	g := newGitRequests(t)
	base, local, remote, merged := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40), strings.Repeat("d", 40)
	const dest = "https://example.invalid/notes"
	r := g.primary(base)
	root := r.Sources[0].Root
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "1")
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	update := gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\nblue bench\n"}
	g.enumerate(root, base, true, guide)
	g.publication(j, memoryEdit{Action: "correct", Original: "red bench", Text: "blue bench"}, guide, update, local, update.entry())
	if got := j.apply(t.Context(), correctNote); got != changeCommitted || !j.source.unblocked() {
		t.Fatal(got)
	}
	g.check()
	for _, direction := range []string{"sync", "pull", "push"} {
		done := g.fetchOnly(r, dest, local, remote, remote)
		g.expect(root, 1, "", "merge-base", "--is-ancestor", local, remote).result.exitCode = 1
		g.expect(root, 1, "", "merge-base", "--is-ancestor", remote, local).result.exitCode = 1
		requestSync(t, r, direction, "diverged")
		done() // Neither a merge nor a push is allowed on divergence.
		if j.source.baseline.Load().commit != local {
			t.Fatal("divergence changed the adopted pin")
		}
	}
	// Only a manually resolved descendant may advance the checkout.
	g.fastForward(r, "pull", dest, local, merged)
}

func TestExplicitMemoryRetarget(t *testing.T) {
	t.Parallel()
	for _, linked := range []bool{false, true} {
		name := "direct"
		if linked {
			name = "configured link"
		}
		t.Run(name, func(t *testing.T) {
			g := newGitRequests(t)
			base := strings.Repeat("a", 40)
			r := g.primary(base)
			source := r.Sources[0]
			root := source.Root
			if linked {
				alias := filepath.Join(t.TempDir(), "configured")
				if err := os.Symlink(root, alias); err != nil {
					t.Skipf("directory links unavailable: %v", err)
				}
				registration := *source
				ref := *source.SourceRef
				registration.SourceRef = &ref
				registration.Root = alias
				g.bind(root, "main")
				g.tip(root, "main", base, 1)
				var err error
				r, err = loadMemory(g.context(), memoryConfig(t, &registration))
				if err != nil {
					t.Fatal(err)
				}
				root = alias
			}
			g.expect(source.Root, 1, "commit\n", "cat-file", "-t", base)
			j := admittedJob(t, r, "link")
			if !j.source.writeBound() {
				t.Fatal("valid registration declined")
			}
			prior := filepath.Join(t.TempDir(), "original")
			if err := os.Rename(root, prior); err != nil {
				t.Fatal(err)
			}
			target := prior
			if linked {
				target = t.TempDir()
			}
			if err := os.Symlink(target, root); err != nil {
				t.Skipf("directory links unavailable: %v", err)
			}
			if j.source.writeBound() || j.apply(t.Context(), addNote) != changeHeld || j.source.baseline.Load().commit != j.base {
				t.Fatal("accepted a retargeted registration")
			}
		})
	}
}

func TestExplicitMemoryOriginOnce(t *testing.T) {
	parallelGitTest(t)
	r, remote, before := aheadFixture(t)
	s := r.Sources[0]
	other := t.TempDir()
	memoryGit(t, other, "clone", "--bare", remote, ".")
	if memoryGit(t, other, "rev-parse", "main") != before {
		t.Fatal("unexpected initial destination")
	}
	// A named origin expands once. Reusing the result as an argument would
	// send the update to a different repository with the same branch tip.
	memoryGit(t, s.Root, "remote", "set-url", "origin", "fixture:memory")
	memoryGit(t, s.Root, "config", "url."+remote+".insteadOf", "fixture:memory")
	memoryGit(t, s.Root, "config", "url."+other+".insteadOf", remote)
	tip := memoryGit(t, s.Root, "rev-parse", "HEAD")
	requestSync(t, r, "push", "pushed")
	if memoryGit(t, other, "rev-parse", "main") != before || tip == before || memoryGit(t, remote, "rev-parse", "main") != tip {
		t.Fatal("publication did not use configured origin")
	}
}

func TestExplicitMemoryInterruptedWithdrawal(t *testing.T) {
	interruptedCorrection(t, "marker-synced")
}

// Marker creation exercises actual GC reachability in InterruptedStage.
// At the other two cuts, observe the exact staging and recovery commands
// separately so a premature merge or repeated candidate build fails.
func interruptedCorrection(t *testing.T, step string) {
	t.Helper()
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("c", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := initialGuideJob(t, r, "interrupt")
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	edited := gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\nblue bench\n"}
	g.document(root, base, guide)
	g.expect(root, 1, guide.entry(), "ls-tree", "-z", base, "--", guide.path)
	g.expect(root, 1, guide.blob+"\n", "rev-parse", "--verify", base+":"+guide.path)
	g.tip(root, "main", base, 2)
	g.clean(root, 1)
	c := memoryCandidate{Job: j.id, Grant: j.source.writeGrant(), Repository: j.repository, Branch: "main", Base: base, Generation: j.generation, Path: edited.path, Blob: edited.blob, Evidence: memoryDigest(j.id, "correct", "red bench", "blue bench", "", "")}
	pin := g.stagedIndex(root, c, edited, next)
	marker := step == "marker-synced"
	if marker {
		g.tip(root, "main", base, 6)
		g.clean(root, 1)
		g.repository(root, 1)
		g.document(root, base, guide)
		g.expect(root, 1, guide.blob+"\n", "rev-parse", "--verify", base+":"+guide.path)
	}
	reached := false
	j.source.primary.checkpoint = func(at string) {
		if at == step {
			reached = true
			runtime.Goexit()
		}
	}
	done := make(chan struct{})
	go func() { defer close(done); j.apply(t.Context(), correctNote) }()
	<-done
	g.check()
	if !reached || j.source.unblocked() == marker || j.source.baseline.Load().commit != base {
		t.Fatal("wrong interruption state", step)
	}
	g.bind(root, "main")
	g.tip(root, "main", base, 6)
	g.clean(root, 2)
	if !marker {
		g.withdrawalInput(root, base, guide)
	}
	merge := g.mergeCandidate(root, next, pin)
	g.expect(root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+j.id, next).after = merge
	g.checkTree(root, base, next, edited.entry())
	g.tip(root, "main", next, 3)
	restarted, err := loadMemory(g.context(), r.Path())
	if err != nil {
		t.Fatal(err)
	}
	if !restarted.Sources[0].unblocked() || restarted.Sources[0].baseline.Load().commit != next {
		t.Fatal("stranded withdrawal")
	}
	g.check()
}

func TestExplicitMemoryPrune(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	s := r.Sources[0]
	offline := filepath.Join(t.TempDir(), "offline")
	if err := os.Rename(remote, offline); err != nil {
		t.Fatal(err)
	}
	j := admittedJob(t, r, "retained")
	if got := j.apply(t.Context(), addNote); got != changeCommitted {
		t.Fatal(got)
	}
	memoryGit(t, s.Root, "gc", "--prune=now")
	if err := os.Rename(offline, remote); err != nil {
		t.Fatal(err)
	}
	if _, err := loadMemory(t.Context(), r.Path()); err != nil {
		t.Fatal(err)
	}
	if memoryGit(t, s.Root, "rev-parse", "main") == j.base {
		t.Fatal("pending object lost")
	}
	if memoryGit(t, s.Root, "for-each-ref", "refs/rio/pending/") != "" {
		t.Fatal("retained settled object")
	}
	// Check the real add and private index on the same settled checkout.
	path := "memories/" + j.id + ".md"
	if s := memoryGit(t, j.source.Root, "show", "main:"+path); !strings.Contains(s, "Blue boat") || strings.Contains(s, "red bench") {
		t.Fatal(s)
	}
	if memoryGit(t, remote, "rev-parse", "main") != j.base || memoryGit(t, j.source.Root, "rev-parse", "main^") != j.base || memoryGit(t, j.source.Root, "status", "--porcelain") != "" {
		t.Fatal("overwrote history or working tree")
	}
	// A real private index must remove only the selected file. An
	// accepted flag with no effect would pass a command-only check.
	root := j.source.Root
	c := memoryCandidate{Base: memoryGit(t, root, "rev-parse", "main"), Job: "remove", Branch: "main"}
	if err := c.build(t.Context(), j.source, memoryPatch{path: path}); err != nil {
		t.Fatal(err)
	}
	if got := memoryGit(t, root, "ls-tree", "-r", "--name-only", c.Commit); got != "guide.md" || memoryGit(t, root, "show", c.Commit+":guide.md") != strings.TrimSpace(initialGuide) {
		t.Fatal("wrong files after removal", got)
	}
	if memoryGit(t, root, "rev-parse", "main") != c.Base || memoryGit(t, root, "status", "--porcelain") != "" {
		t.Fatal("private index changed checkout")
	}
}

func TestExplicitMemoryDispatchDestination(t *testing.T) {
	g := newGitRequests(t)
	local, remote := strings.Repeat("a", 40), strings.Repeat("b", 40)
	const origin = "https://example.invalid/registered"
	const replacement = "https://example.invalid/other"
	r := g.primary(local)
	src := r.Sources[0]
	root := src.Root
	g.expect(root, 1, "commit\n", "cat-file", "-t", local)
	g.tip(root, "main", local, 5)
	g.clean(root, 2)
	g.origin(root, origin, 4)
	g.expect(root, 1, "", "merge-base", "--is-ancestor", local, remote).result.exitCode = 1
	g.expect(root, 1, "", "merge-base", "--is-ancestor", remote, local)
	// The local candidate is ahead. Build the push environment, but
	// neither destination may receive a push after the origin changes.
	done := g.transfers(src, listOrigin(origin, remote), fetchOrigin(origin, remote), gitTransfer{})
	dispatched := false
	src.primary.checkpoint = func(step string) {
		if step == "dispatch" {
			g.check()
			dispatched = true
			g.clean(root, 1)
			g.tip(root, "main", local, 2)
			g.origin(root, replacement, 1)
		}
	}
	requestSync(t, r, "push", "sync_failed")
	done()
	if !dispatched || src.baseline.Load().commit != local {
		t.Fatal("missed destination check")
	}
}

func TestExplicitMemoryInterruptedStage(t *testing.T) {
	t.Parallel()
	for _, step := range []string{"marker-created", "journaled"} {
		t.Run(step, func(t *testing.T) {
			if step == "journaled" {
				interruptedCorrection(t, step)
				return
			}
			parallelGitTest(t)
			r, remote := changeFixture(t)
			j := initialGuideJob(t, r, "stage")
			reached := false
			j.source.primary.checkpoint = func(at string) {
				if at == step {
					reached = true
					runtime.Goexit()
				}
			}
			done := make(chan struct{})
			go func() { defer close(done); j.apply(t.Context(), correctNote) }()
			<-done
			if !reached || memoryGit(t, remote, "rev-parse", "main") != j.base {
				t.Fatal("missed cut point")
			}
			memoryGit(t, j.source.Root, "gc", "--prune=now")
			restarted, err := loadMemory(t.Context(), r.Path())
			if err != nil {
				t.Fatal(err)
			}
			if !restarted.Sources[0].unblocked() || !strings.Contains(memoryGit(t, j.source.Root, "show", "main:guide.md"), "blue bench") {
				t.Fatal("did not recover staged correction")
			}
		})
	}
}

func TestExplicitMemoryReceiverPolicy(t *testing.T) {
	r, remote, base := aheadFixture(t)
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("XDG_CONFIG_HOME", home)
	memoryGit(t, remote, "config", "--file", filepath.Join(home, ".gitconfig"), "core.hooksPath", filepath.ToSlash(home))
	if err := os.WriteFile(filepath.Join(home, "pre-receive"), []byte("#!/bin/sh\ntouch receiver-checked\nexit 1\n"), 0700); err != nil {
		t.Fatal(err)
	}
	requestSync(t, r, "push", "sync_failed")
	if _, err := os.Stat(filepath.Join(remote, "receiver-checked")); err != nil {
		t.Fatal(err)
	}
	if memoryGit(t, remote, "rev-parse", "main") != base {
		t.Fatal("receiver rejected the change but main advanced")
	}
}

func TestExplicitMemoryObjectStore(t *testing.T) {
	g := newGitRequests(t)
	base := strings.Repeat("a", 40)
	r := g.primary(base)
	g.expect(r.Sources[0].Root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "store")
	s := j.source
	objects := filepath.Join(s.common, "objects")
	moved := filepath.Join(t.TempDir(), "moved")
	memoryWrite(t, filepath.Join(objects, "sentinel"), "original")
	if err := os.Rename(objects, moved); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(moved, objects); err != nil {
		t.Skipf("directory links unavailable: %v", err)
	}
	got := j.apply(t.Context(), addNote)
	entries, err := os.ReadDir(moved)
	data, readErr := os.ReadFile(filepath.Join(moved, "sentinel"))
	if got != changeHeld || err != nil || len(entries) != 1 || readErr != nil || string(data) != "original" || s.baseline.Load().commit != j.base {
		t.Fatalf("object store changed after admission, result %s", got)
	}
}

func TestExplicitMemoryDispatchPermission(t *testing.T) {
	g := newGitRequests(t)
	j, _ := g.stagedAdd("grant", strings.Repeat("b", 40))
	s := j.source
	r := s.registry
	dispatched := false
	s.primary.checkpoint = func(step string) {
		if step == "dispatch" {
			g.check()
			sourceCommandContext(t, g.context(), r.Path(), true, "", "permission", s.ID, "read_only")
			dispatched = true
		}
	}
	if got := j.apply(t.Context(), addNote); !dispatched || got != changeHeld || s.baseline.Load().commit != j.base {
		t.Fatalf("publication after permission change: %s", got)
	}
	fresh := g.openSources(r.Path(), map[string]string{s.ID: j.base})
	g.expect(s.Root, 1, "commit\n", "cat-file", "-t", j.base)
	if !fresh.Sources[0].readable() || fresh.lookup("").changeJob("operation", "next") != nil {
		t.Fatal("read-only grant must retain lookup without offering a change")
	}
}

func TestExplicitMemoryDispatchTip(t *testing.T) {
	g := newGitRequests(t)
	j, _ := g.stagedAdd("local-tip", strings.Repeat("b", 40))
	dispatched := false
	j.source.primary.checkpoint = func(step string) {
		if step == "dispatch" {
			g.check()
			dispatched = true
			g.clean(j.source.Root, 1)
			g.tip(j.source.Root, "main", strings.Repeat("c", 40), 1)
		}
	}
	if got := j.apply(t.Context(), addNote); !dispatched || got != changeHeld || j.source.baseline.Load().commit != j.base {
		t.Fatalf("local tip advanced before dispatch: %s", got)
	}
}

func TestExplicitMemoryCommittedMatches(t *testing.T) {
	g := newGitRequests(t)
	base := strings.Repeat("a", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	duplicate := filepath.Join(root, "duplicate.md")
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "duplicate")
	if err := os.Symlink(filepath.Join(root, "guide.md"), duplicate); err != nil {
		t.Skipf("file links unavailable: %v", err)
	}
	g.tip(root, "main", base, 1)
	g.enumerate(root, base, true, gitDocument{"duplicate.md", strings.Repeat("2", 40), "red bench"}, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
	if got := j.apply(t.Context(), forgetNote); got != changeClarify || j.source.baseline.Load().commit != base {
		t.Fatalf("ambiguous committed excerpt: %s", got)
	}
}

func TestExplicitMemoryCancelSync(t *testing.T) {
	r, _ := changeFixture(t)
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	s := r.Sources[0]
	memoryGit(t, s.Root, "remote", "set-url", "origin", "git://"+ln.Addr().String()+"/memory")
	j := admittedJob(t, r, "cancel")
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	done := make(chan string, 1)
	go func() { done <- j.synchronize(ctx, `{"action":"pull"}`) }()
	accepted := make(chan net.Conn, 1)
	go func() {
		conn, _ := ln.Accept()
		accepted <- conn
	}()
	select {
	case err := <-done:
		t.Fatalf("sync finished before connecting: %v", err)
	case conn := <-accepted:
		if conn == nil {
			t.Fatal("accept failed")
		}
		defer conn.Close()
		cancel()
		<-done
	}
	db, err := s.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	if !s.unblocked() {
		t.Fatal("unexpected hold")
	}
}
func TestExplicitMemoryConversationTarget(t *testing.T) {
	t.Parallel()
	for _, tc := range []struct{ name, args, want string }{
		{"correct", correctNote, "blue bench"},
		{"forget", forgetNote, ""},
		{"stale", correctNote, ""},
		{"revoked", forgetNote, ""},
	} {
		t.Run(tc.name, func(t *testing.T) {
			g := newGitRequests(t)
			base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
			r := g.primary(base)
			s := r.Sources[0]
			const original = "# Park\n## East\nred bench\n## West\nnear red bench today\n"
			broken := gitDocument{"broken.md", strings.Repeat("1", 40), "\xff"}
			guide := gitDocument{"guide.md", strings.Repeat("2", 40), initialGuide}
			park := gitDocument{"park.md", strings.Repeat("3", 40), original}
			g.search(s.Root, base, true, broken, guide, park)
			service := &voiceService{memory: r, operation: &voiceOperation{state: conversation{id: "operation"}}}
			service.config.mode = "general"
			prior := service.admitMemory(&inputLease{utterance: 1})
			result := prior.lookup.call(t.Context(), "memory_search", `{"query":"red bench"}`)
			if !prior.bindSources() || !prior.lookup.verifyReply(t.Context(), result) || result["partial"] != true {
				t.Fatal(result)
			}
			var target string
			for _, h := range result["matches"].([]memoryHit) {
				if h.Section == "West" {
					target = h.Target
				}
			}
			if target == "" {
				t.Fatal("no verified West citation")
			}
			service.operation.generalMemory = prior.scope
			g.expect(s.Root, 1, "commit\n", "cat-file", "-t", base)
			job := service.admitMemory(&inputLease{utterance: 2}).change
			if job == nil || job.base != base {
				t.Fatal("missing original revision")
			}
			g.tip(s.Root, "main", base, 2)
			g.enumerate(s.Root, base, true, broken, guide, park)
			if job.apply(t.Context(), tc.args) != changeClarify {
				t.Fatal("guessed from partial results")
			}
			withTarget := func(id string) string {
				return strings.TrimSuffix(tc.args, "}") + `,"target":"` + id + `"}`
			}
			if job.apply(t.Context(), withTarget("park.md")) != changeClarify {
				t.Fatal("accepted a model path")
			}
			g.check()
			switch tc.name {
			case "stale":
				g.tip(s.Root, "main", next, 1)
			case "revoked":
				sourceCommand(t, r.Path(), true, "", "permission", s.ID, "read_only")
			default:
				updated := gitDocument{"park.md", strings.Repeat("4", 40), strings.Replace(original, "near red bench today", "near "+tc.want+" today", 1)}
				e := memoryEdit{Action: tc.name, Original: "red bench", Text: tc.want, Target: target}
				g.publication(job, e, park, updated, next, broken.entry()+guide.entry()+updated.entry())
			}
			got := job.apply(t.Context(), withTarget(target))
			if tc.name == "stale" || tc.name == "revoked" {
				if got != changeHeld || s.baseline.Load().commit != base {
					t.Fatal(got)
				}
				return
			}
			if got != changeCommitted || prior.scope.valid() || s.baseline.Load().commit != next {
				t.Fatal(got)
			}
		})
	}
}

// Use the ordinary proposal decoder, line matcher and edit planner against
// fixed text. ConversationTarget covers verified replies and publication.
type editDocument struct{ path, body string }

func planExcerpt(t *testing.T, raw string, limit int, cite bool, docs ...editDocument) (memoryPatch, error) {
	t.Helper()
	ref := maintenancePin(t)
	s := ref.source
	m := &memoryLookup{left: s.registry.Limits, sources: []*memorySource{s}}
	if limit > 0 {
		m.left.Hits = limit
	}
	j := memoryJob{source: s, base: ref.revision}
	search := func(args string) object {
		proposal, ok := m.proposal("memory_search", []byte(args))
		if !ok || proposal.target != s.ID {
			t.Fatalf("invalid search: %s", args)
		}
		remaining := m.left.Output - 48
		for _, d := range docs {
			if err := m.matchDocument(t.Context(), s, d.path, ref.revision, proposal.query, []byte(d.body), &remaining); err != nil {
				if limit != 1 || len(m.hits) != 1 {
					t.Fatal(err)
				}
				return object{"matches": m.hits, "partial": true}
			}
		}
		if limit == 1 {
			t.Fatal("expected a partial search")
		}
		return object{"matches": m.hits}
	}
	read := func(path string) ([]byte, string, error) {
		for _, d := range docs {
			if d.path == path {
				return []byte(d.body), ref.revision, nil
			}
		}
		t.Fatalf("unexpected document %s", path)
		return nil, "", errMemory
	}
	if cite {
		args, _ := json.Marshal(object{"source": s.ID, "query": "East gate"})
		search(string(args))
		if len(m.hits) != 2 || m.hits[0].Target == "" || m.hits[0].First != m.hits[0].Last {
			t.Fatal(m.hits)
		}
		j.targets = &m.hits
		raw = strings.TrimSuffix(raw, "}") + `,"target":"` + m.hits[0].Target + `"}`
		search = func(string) object { t.Fatal("searched again after citation"); return nil }
	}
	e, ok := parseMemoryEdit(raw)
	if !ok {
		t.Fatal(raw)
	}
	return j.editPassage(e, search, read, func(string) (string, error) { return "100644", nil })
}

func TestExplicitMemoryHeading(t *testing.T) {
	t.Parallel()
	docs := []editDocument{{"guide.md", "# Station\nred bench\n"}, {"park.md", "# Park\nred bench\n"}}
	if p, err := planExcerpt(t, correctNote, 0, false, docs...); err != errMemory || p.path != "" {
		t.Fatal(p, err)
	}
	p, err := planExcerpt(t, `{"action":"correct","original":"red bench","text":"green bench","heading":"Park"}`, 0, false, docs...)
	if err != nil || p.path != "park.md" || string(p.data) != "# Park\ngreen bench\n" {
		t.Fatal(p, err)
	}
}

func TestExplicitMemoryRestoredRead(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	const guide = "# Station\n## Lobby\nred bench\nred bench\n"
	original := gitDocument{"guide.md", strings.Repeat("1", 40), guide}
	g.search(root, base, true, original)
	g.read(root, base, original)
	turn := primarySearch(t, r, "Lobby", 1)
	searchID := turn.lookup.hits[0].Target
	reply := turn.lookup.call(t.Context(), "memory_read", `{"match":1,"first":4,"last":4}`)
	if !turn.lookup.verifyReply(t.Context(), reply) || reply["text"] != "red bench" {
		t.Fatal(reply)
	}
	h := reply["citation"].(memoryHit)
	if h.Target == "" || h.Target == searchID {
		t.Error("narrowed read reused section identity")
	}
	service := &voiceService{memory: r, config: serviceConfig{mode: "general"}}
	service.shared.Open()
	g.search(root, base, true, original)
	g.expect(root, 2, "commit\n", "cat-file", "-t", base)
	for i, scope := range []*memoryScope{primarySearch(t, r, "Station", 1).scope, turn.scope} {
		service.recordExchange(object{"type": "transcript", "speaker": "rio", "text": "Lobby seating", "final": true}, scope, uint64(i+1))
	}
	op := &voiceOperation{sharedID: service.shared.ID(), origin: &voiceAttachment{attachment: &attachment{shared: true}}, state: conversation{id: "replacement"}}
	history := service.workingHistory(op)
	if !strings.Contains(history.text, h.Target) || strings.Contains(history.text, "red bench") {
		t.Errorf("expected citation metadata only: %s", history.text)
	}
	op.generalMemory = history.scope
	service.operation = op
	job := service.admitMemory(&inputLease{utterance: 1}).change
	args := strings.TrimSuffix(correctNote, "}") + `,"target":"` + h.Target + `"}`
	updated := gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n## Lobby\nred bench\nblue bench\n"}
	g.publication(job, memoryEdit{Action: "correct", Original: "red bench", Text: "blue bench", Target: h.Target}, original, updated, next, updated.entry())
	if got := job.apply(t.Context(), args); got != changeCommitted {
		t.Fatal(got)
	}
	g.expect(root, 1, "commit\n", "cat-file", "-t", next)
	if history.scope.valid() || strings.Contains(service.workingHistory(op).text, h.Target) {
		t.Fatal("withdrawn citation survived")
	}
}

func TestExplicitMemoryMultiline(t *testing.T) {
	t.Parallel()
	const note = "# Trip\nEast gate\nGreen pass\nEast gate\nBlue pass\nKeep this\n"
	const args = `{"action":"forget","original":"East gate\nBlue pass","text":"","heading":"Trip"}`
	p, err := planExcerpt(t, args, 0, false, editDocument{"guide.md", note})
	if err != nil || p.path != "guide.md" || string(p.data) != "# Trip\nEast gate\nGreen pass\n\nKeep this\n" {
		t.Fatal(p, err)
	}
}

func TestExplicitMemorySingleLineSpace(t *testing.T) {
	t.Parallel()
	const note = "# Trip\nEast gate opens\nEast gateway stays closed\n"
	const args = `{"action":"correct","original":"East gate ","text":"West gate "}`
	p, err := planExcerpt(t, args, 0, false, editDocument{"guide.md", note})
	if err != nil || p.path != "guide.md" || string(p.data) != "# Trip\nWest gate opens\nEast gateway stays closed\n" {
		t.Fatal(p, err)
	}
}

func TestExplicitMemoryIndentedMultiline(t *testing.T) {
	t.Parallel()
	const original = "  East gate\n  Blue pass"
	const args = `{"action":"correct","original":"  East gate\n  Blue pass","text":"  West gate\n  Green pass"}`
	for _, tc := range []struct{ name, other string }{
		{"unique", "East gate\n  Blue pass"},
		{"ambiguous", original},
		{"partial", "  East gate\n  Red pass"},
		{"cited", "  East gate\n  Red pass"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			t.Parallel()
			note := "# Trip\n- Checklist\n" + original + "\n- Other\n" + tc.other + "\nKeep this\n"
			limit := 0
			if tc.name == "partial" {
				limit = 1
			}
			p, err := planExcerpt(t, args, limit, tc.name == "cited", editDocument{"guide.md", note})
			if tc.name != "unique" {
				if err != errMemory || p.path != "" {
					t.Fatalf("expected no patch: %+v %v", p, err)
				}
				return
			}
			want := strings.Replace(note, original, "  West gate\n  Green pass", 1)
			if err != nil || p.path != "guide.md" || string(p.data) != want {
				t.Fatalf("unexpected patch %q: %v", p.data, err)
			}
		})
	}
}

func TestExplicitMemoryPendingBaseSkipsLock(t *testing.T) {
	g := newGitRequests(t)
	base := strings.Repeat("a", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	g.withdrawalInput(root, base, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
	j := admittedJob(t, r, "pending")
	s := j.source
	db, err := s.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	if _, err := s.withdrawLocked(t.Context(), j.base, "guide.md", ""); err != nil {
		t.Fatal(err)
	}
	ref := memoryReference{source: s, revision: j.base}
	synctest.Test(t, func(t *testing.T) {
		ctx, cancel := context.WithTimeout(t.Context(), 100*time.Millisecond)
		defer cancel()
		ref.reconcileSynced(ctx)
		if ctx.Err() != nil {
			t.Fatal("waited on the active writer at the unchanged base")
		}
	})
}

func TestExplicitMemoryLostLegacyReceipt(t *testing.T) {
	g := newGitRequests(t)
	base, candidate, later := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	const remote = "https://example.invalid/legacy"
	r := g.primary(base)
	root := r.Sources[0].Root
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "legacy-lost")
	ctx, s := t.Context(), j.source
	c := memoryCandidate{Job: j.id, Base: j.base, Repository: s.repositoryKey(remote), Grant: s.writeGrant(), Generation: j.generation, Branch: s.Branch, Attempted: true}
	edited := gitDocument{"guide.md", strings.Repeat("2", 40), "blue bench"}
	expected := c
	expected.Path, expected.Blob = edited.path, edited.blob
	g.stagedIndex(root, expected, edited, candidate)
	g.withdrawalInput(root, base, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
	if err := c.build(ctx, s, memoryPatch{"guide.md", "100644", []byte("blue bench")}); err != nil {
		t.Fatal(err)
	}
	db, err := s.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	w, err := s.withdrawLocked(ctx, c.Base, c.Path, c.Blob)
	c.Withdrawal = &w
	if err != nil || !c.pin(ctx, s) || c.save(db) != nil {
		db.Close()
		t.Fatal("fixture", err)
	}
	db.Close()
	// A legacy receipt records an attempted remote publication. No
	// remote observation may substitute for local ancestry on restart.
	g.check()
	restarted := g.openSources(r.Path(), map[string]string{s.ID: base})
	if restarted.Sources[0].unblocked() {
		t.Fatal("remote alone cannot clear a local hold")
	}
	g.bind(root, "main")
	g.tip(root, "main", later, 1)
	g.expect(root, 1, "", "merge-base", "--is-ancestor", candidate, later)
	g.checkTree(root, base, later, edited.entry())
	g.tip(root, "main", later, 2)
	restarted, err = loadMemory(g.context(), r.Path())
	if err != nil || !restarted.Sources[0].unblocked() {
		t.Fatal("hold after local recovery", err)
	}
	g.check()
	g.search(root, later, true, edited)
	if hit := primarySearch(t, restarted, "blue bench", 1).lookup.hits[0]; hit.Version != later || hit.Path != edited.path {
		t.Fatal(hit)
	}

}

// Start at the durable receipt left by a committed withdrawal. Use the real
// marker, journal, registration and generation files throughout recovery.
func pendingWithdrawal(t *testing.T, src *memorySource, w primaryWithdrawal, commit string) {
	t.Helper()
	raw, err := json.Marshal(w.record())
	if err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(src.common, pendingName), string(raw))
	saveWithdrawal(t, src, w, commit)
}

func saveWithdrawal(t *testing.T, src *memorySource, w primaryWithdrawal, commit string) {
	t.Helper()
	db, err := src.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	c := memoryCandidate{Job: memoryDigest("forget"), Repository: src.repositoryKey(""), Branch: w.Branch, Base: w.Base, Path: w.Path, Blob: w.Replacement, Withdrawal: &w, Commit: commit, Attempted: true, Published: true, Grant: src.writeGrant()}
	c.Proposal = c.identity()
	if err := c.save(db); err != nil {
		t.Fatal(err)
	}
}

func TestMemoryWithdrawalStartupBindings(t *testing.T) {
	for _, mode := range []string{"disabled", "journal", "history", "deleted", "descendant", "moving"} {
		t.Run(mode, func(t *testing.T) {
			p := stationFiles(t, "personal", "")
			p.Kind, p.Permission = "primary", "read_write"
			gitDirectory(t, p)
			root := p.Root
			original, clean, blob := strings.Repeat("a", 40), strings.Repeat("c", 40), strings.Repeat("b", 40)
			ref := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "reference", Root: root}}
			if mode == "disabled" {
				ref.Disabled = true
				ref.Root = filepath.Join(t.TempDir(), "alias")
				if err := os.Symlink(root, ref.Root); err != nil {
					if runtime.GOOS != "windows" {
						t.Fatal(err)
					}
					ref.Root = strings.ToUpper(root)
					if _, err := os.Stat(ref.Root); err != nil || ref.Root == root {
						t.Skip("directory aliases unavailable")
					}
				}
			}
			name := memoryConfig(t, p, ref)
			g := newGitRequests(t)
			ctx := g.context()
			bind := func() *memoryRegistry {
				t.Helper()
				g.bind(root, "main")
				if !ref.Disabled {
					g.bind(root, "reference")
				}
				r, err := readRegistrations(name)
				if err != nil || r.bindSources(ctx, false) != nil {
					t.Fatal("bind failed", err)
				}
				return r
			}
			s := bind().Sources[0]
			edited := editedGuide()
			w := primaryWithdrawal{Branch: "main", Base: original, Path: "guide.md", Original: blob, Replacement: edited.blob}
			pendingWithdrawal(t, s, w, clean)
			aliasTree := "100644 blob " + blob + "\tguide.md\x00"
			// The registered alias still exposes the withdrawn blob.
			blocked := func() {
				g.tip(root, "main", clean, 1)
				g.expect(root, 1, "", "merge-base", "--is-ancestor", original, clean)
				g.expect(root, 1, edited.entry(), "ls-tree", "-rz", clean)
				g.tip(root, "reference", original, 1)
				g.expect(root, 1, aliasTree, "ls-tree", "-rz", original)
			}
			blocked()
			if s.reconcile(ctx, w, clean) == nil || s.unblocked() {
				t.Fatal("old alias released")
			}
			g.check()
			unpin := func() {
				g.expect(root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+memoryDigest("forget"), clean)
			}
			if mode == "disabled" {
				// Restart, first through the journal and then the baseline.
				for _, enabled := range []bool{false, true} {
					if enabled {
						g.bind(root, "reference")
						g.tip(root, "reference", original, 1)
						if err := sources.Manage(ctx, name, []string{"enable", ref.ID}, strings.NewReader(""), io.Discard, SourceStorage{}); err != nil {
							t.Fatal(err)
						}
						ref.Disabled = false
					}
					next := bind()
					g.tip(root, "main", clean, 2)
					unpin()
					blocked()
					g.expect(root, 1, "", "merge-base", "--is-ancestor", clean, clean)
					blocked()
					src := next.Sources[0]
					src.recoverChanges(ctx)
					if enabled {
						g.tip(root, "reference", original, 1)
					}
					next.initializeBaselines(ctx, nil)
					if src.unblocked() {
						t.Fatal("disabled alias released")
					}
					if enabled {
						g.search(root, clean, false, edited)
						g.repository(root, 2)
						g.expect(root, 3, "commit\n", "cat-file", "-t", original)
						g.guide(root, original, initialGuide, 1)
						g.masked(root, edited, gitDocument{"guide.md", blob, initialGuide})
						primarySearch(t, next, "red bench", 0)
					}
					g.check()
				}
				return
			}
			next := bind()
			src := next.Sources[0]
			head := clean
			if mode == "history" {
				head = strings.Repeat("e", 40)
				g.expect(root, 1, "", "merge-base", "--is-ancestor", clean, head)
			} else {
				unpin()
			}
			g.tip(root, "main", head, 2)
			g.expect(root, 1, "", "merge-base", "--is-ancestor", original, head)
			g.expect(root, 1, edited.entry(), "ls-tree", "-rz", head)
			if mode == "moving" {
				g.tip(root, "reference", clean, 1)
				g.expect(root, 1, edited.entry(), "ls-tree", "-rz", clean)
				g.tip(root, "reference", original, 1)
				src.recoverChanges(ctx)
				if hold, err := src.pending(); err != nil || hold != w {
					t.Fatal("changed tip released withdrawal")
				}
				if gen, ok := src.storeGeneration(); !ok || gen != "" {
					t.Fatal("changed tip advanced generation")
				}
				db, err := src.lockRecovery()
				if err != nil {
					t.Fatal(err)
				}
				defer db.Close()
				if ids, err := pendingJobs(ctx, db); err != nil || len(ids) != 1 || ids[0] != memoryDigest("forget") {
					t.Fatal("lost pending receipt", err)
				}
				return
			}
			g.tip(root, "main", head, 3)
			absent := mode == "deleted" || mode == "descendant"
			if absent {
				listing := ""
				if mode == "descendant" {
					listing = "refs/heads/reference/archive " + original + "\n"
				}
				for range 2 {
					g.branch(root, "reference", listing)
					g.expect(root, 1, "", "show-ref", "--exists", "refs/heads/reference").result.exitCode = 2
				}
			} else {
				g.tip(root, "reference", clean, 2)
				g.expect(root, 1, edited.entry(), "ls-tree", "-rz", clean)
			}
			verified := false
			src.primary.checkpoint = func(step string) {
				if step == "withdrawal-verified" {
					verified = true
				}
			}
			src.recoverChanges(ctx)
			next.initializeBaselines(ctx, nil)
			if !verified || !src.unblocked() {
				t.Fatal("missed recovery")
			}
			// No more branch responses. Re-resolving a moved or recreated ref
			// instead of retaining the verified pin must fail the test.
			g.check()
			if absent {
				g.expect(root, 1, "commit\n", "cat-file", "-t", head)
				if _, ok := next.snapshot(ctx, "")[next.Sources[1]]; ok {
					t.Fatal("absent branch was re-resolved")
				}
			} else {
				if base := next.Sources[1].baseline.Load(); base == nil || base.commit != clean {
					t.Fatal("startup replaced the verified pin", base)
				}
				g.search(root, clean, false, edited)
			}
			g.search(root, head, false, edited)
			primarySearch(t, next, "red bench", 0)
		})
	}
}

func replayWithdrawal(t *testing.T, ctx context.Context, src *memorySource, want string) {
	t.Helper()
	db, err := src.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	c, err := readCandidate(db, memoryDigest("forget"))
	if err != nil || c.Withdrawal == nil {
		t.Fatal("missing withdrawal receipt", err)
	}
	if got := c.commitLocal(ctx, src, db); got != want {
		t.Fatalf("withdrawal got %s want %s", got, want)
	}
	ids, err := pendingJobs(t.Context(), db)
	if err != nil || want == changeCommitted && len(ids) != 0 || want != changeCommitted && (len(ids) != 1 || ids[0] != c.Job) {
		t.Fatal("unexpected pending journal", ids, err)
	}
}

func TestMemoryWithdrawalAcrossBranches(t *testing.T) {
	for _, variant := range []string{"clean", "alias"} {
		t.Run(variant, func(t *testing.T) {
			p := stationFiles(t, "personal", "red bench")
			p.Kind, p.Permission = "primary", "read_write"
			gitDirectory(t, p)
			root := p.Root
			base, clean := strings.Repeat("a", 40), strings.Repeat("c", 40)
			pinned, advanced := strings.Repeat("d", 40), strings.Repeat("e", 40)
			guide := gitDocument{"guide.md", strings.Repeat("b", 40), initialGuide}
			park := gitDocument{"park.md", strings.Repeat("f", 40), "park bench"}
			freshGuide := gitDocument{"guide.md", strings.Repeat("1", 40), "fresh bench"}
			docs := []gitDocument{park}
			alias := variant == "alias"
			if alias {
				docs = []gitDocument{guide, park}
			}
			ref := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "reference", Root: root, Activity: "tour", Permission: "read_only"}}
			name := memoryConfig(t, p, ref)
			g := newGitRequests(t)
			start := func() *memoryRegistry {
				t.Helper()
				g.bind(root, "main")
				g.bind(root, "reference")
				reg, err := loadMemory(g.context(), name)
				if err != nil {
					t.Fatal(err)
				}
				g.check()
				return reg
			}
			g.tip(root, "main", base, 1)
			g.tip(root, "reference", pinned, 1)
			r := start()
			lookup := func(q string, want int) *memoryLookup {
				t.Helper()
				m := r.lookup("tour")
				result := m.call(t.Context(), "memory_search", "{\"query\":\""+q+"\"}")
				if len(m.hits) != want || !m.verifyReply(t.Context(), result) {
					t.Fatal(q, result)
				}
				g.check()
				return m
			}
			g.search(root, base, false, guide)
			g.search(root, pinned, true, docs...)
			old := lookup("park", 1)
			src := r.Sources[0]
			edited := editedGuide()
			g.withdrawGuide(src, base, clean, guide, edited)
			g.replayWithdrawal(root, base, clean, edited.entry())
			block := func() {
				g.tip(root, "reference", pinned, 1)
				g.expect(root, 1, guide.entry()+park.entry(), "ls-tree", "-rz", pinned)
			}
			allow := func(oid, tree string) {
				g.tip(root, "reference", oid, 2)
				g.expect(root, 1, tree, "ls-tree", "-rz", oid)
				g.tip(root, "main", clean, 2)
			}
			if alias {
				block()
			} else {
				allow(pinned, park.entry())
			}
			want := changeCommitted
			if alias {
				want = "committed_reconciliation_pending"
			}
			replayWithdrawal(t, t.Context(), src, want)
			if src.unblocked() == alias {
				t.Fatal("unexpected withdrawal state")
			}
			g.check()
			check := func() {
				t.Helper()
				g.search(root, clean, false, edited)
				g.search(root, pinned, true, docs...)
				if alias {
					g.masked(root, edited, guide, park)
				}
				hit := lookup("bench", 1).hits[0]
				if hit.source != r.Sources[1] || hit.Path != "park.md" || hit.Version != pinned || hit.source.Permission != "read_only" {
					t.Fatal("registration changed")
				}
				if old.call(t.Context(), "memory_read", "{\"match\":1}")["text"] != nil {
					t.Fatal("prior handle revived")
				}
			}
			check()
			if alias {
				g.replayWithdrawal(root, base, clean, edited.entry())
				block()
				g.expect(root, 1, "", "merge-base", "--is-ancestor", clean, clean)
				g.checkTree(root, base, clean, edited.entry())
				block()
			}
			g.tip(root, "main", clean, 1)
			g.tip(root, "reference", pinned, 1)
			r = start()
			check()
			if r.Sources[0].unblocked() == alias {
				t.Fatal("unexpected recovery state")
			}
			// The external advance is observable at the next startup only.
			// No branch lookup is permitted in the still-pinned conversation.
			check()
			g.tip(root, "main", clean, 1)
			if alias {
				g.replayWithdrawal(root, base, clean, edited.entry())
				allow(advanced, freshGuide.entry()+park.entry())
			} else {
				g.tip(root, "reference", advanced, 1)
			}
			r = start()
			if !r.Sources[0].unblocked() {
				t.Fatal("recovery did not finish")
			}
			g.search(root, clean, false, edited)
			g.search(root, advanced, true, freshGuide, park)
			m := lookup("bench", 2)
			first, fresh := m.hits[0], m.hits[1]
			if first.Path != "park.md" {
				first, fresh = fresh, first
			}
			g.read(root, advanced, freshGuide)
			read := m.call(t.Context(), "memory_read", fmt.Sprintf("{\"match\":%d}", fresh.Match))
			if !m.verifyReply(t.Context(), read) || read["text"] != "fresh bench" || read["citation"] == nil {
				t.Fatal(read)
			}
			if first.Path != "park.md" || fresh.Path != "guide.md" || first.source != r.Sources[1] || fresh.source != r.Sources[1] || first.Version != advanced || fresh.Version != advanced || r.Sources[1].Permission != "read_only" {
				t.Fatal(first, fresh)
			}
			g.search(root, clean, false, edited)
			g.search(root, advanced, false, freshGuide, park)
			lookup("red bench", 0)
		})
	}
}

func TestExplicitMemoryIndependentAfterCorrection(t *testing.T) {
	g := newGitRequests(t)
	base, next, added := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	original := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	alias := gitDocument{"copy.txt", original.blob, initialGuide}
	updated := gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\nblue bench\n"}
	tree := alias.entry() + updated.entry()
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "correct")
	// The same blob participates in withdrawal, but .txt must never be read.
	excluded := gitDocument{path: alias.path}
	g.enumerate(root, base, true, excluded, original)
	g.throughMerge(j, memoryEdit{Action: "correct", Original: "red bench", Text: "blue bench"}, original, updated, next)
	ref := "refs/rio/pending/" + j.id
	g.expect(root, 1, "", "update-ref", "--no-deref", "-d", ref, next)
	g.checkTree(root, base, next, tree)
	if got := j.apply(t.Context(), correctNote); got != "committed_reconciliation_pending" {
		t.Fatal(got)
	}
	g.check()
	g.bind(root, "main")
	g.tip(root, "main", next, 1)
	g.expect(root, 1, "", "update-ref", "--no-deref", "-d", ref, next)
	g.checkTree(root, base, next, tree)
	g.tip(root, "main", next, 1)
	g.expect(root, 1, "", "merge-base", "--is-ancestor", next, next)
	g.checkTree(root, base, next, tree)
	r, err := loadMemory(g.context(), r.Path())
	if err != nil || r.Sources[0].unblocked() {
		t.Fatal("alias hold lost", err)
	}
	g.check()
	g.expect(root, 1, "commit\n", "cat-file", "-t", next)
	independent := admittedJob(t, r, "independent")
	boat := gitDocument{"memories/" + independent.id + ".md", strings.Repeat("3", 40), "Blue boat\n"}
	g.expect(root, 1, "", "merge-base", "--is-ancestor", next, next)
	g.publication(independent, memoryEdit{Action: "add", Text: "Blue boat"}, gitDocument{}, boat, added, "")
	if got := independent.apply(t.Context(), addNote); got != changeCommitted {
		t.Fatal(got)
	}
	g.check()
	for i, query := range []string{"red bench", "Blue boat"} {
		g.search(root, added, i == 1, excluded, updated, boat)
		for _, doc := range []gitDocument{updated, boat} {
			g.expect(root, 1, doc.blob+"\n", "hash-object", "--stdin").input = doc.text
		}
		primarySearch(t, r, query, i)
	}
}

func TestExplicitMemoryLegacyRecovery(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("c", 40)
	r, remote := g.primary(base), t.TempDir()
	g.expect(r.Sources[0].Root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "legacy")
	ctx, s := t.Context(), j.source
	c := memoryCandidate{Job: j.id, Base: j.base, Repository: s.repositoryKey(remote), Grant: s.writeGrant(), Generation: j.generation, Branch: s.Branch}
	expected := c
	expected.Path, expected.Blob = "legacy.md", strings.Repeat("2", 40)
	g.stagedIndex(s.Root, expected, gitDocument{expected.Path, expected.Blob, "old pending task"}, next)
	if err := c.build(ctx, s, memoryPatch{"legacy.md", "100644", []byte("old pending task")}); err != nil {
		t.Fatal(err)
	}
	db, err := s.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	if !c.pin(ctx, s) || c.save(db) != nil {
		db.Close()
		t.Fatal("fixture")
	}
	db.Close()
	g.check()
	// A legacy destination is not a local publication. Restart may inspect
	// the tip but must not merge, push, or delete the pending ref.
	restarted := g.openSources(r.Path(), map[string]string{s.ID: base})
	db, err = restarted.Sources[0].lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	saved, err := readCandidate(db, c.Job)
	if err != nil || saved.Commit != next || saved.Repository != c.Repository || saved.Published || restarted.Sources[0].baseline.Load().commit != base {
		t.Fatal("legacy job was replayed or lost", err)
	}
}

func TestExplicitMemorySyncArguments(t *testing.T) {
	// Invalid requests must be rejected before any checkout access.
	j := &memoryJob{}
	for _, raw := range []string{`{"action":"merge"}`, `{"action":"push","force":true}`, `{"action":"pull","origin":"other"}`, `{"action":"push","action":"pull"}`} {
		if j.synchronize(t.Context(), raw) != changeClarify {
			t.Fatal(raw)
		}
	}
}

func TestExplicitMemoryAdoptExternalTip(t *testing.T) {
	g := newGitRequests(t)
	base, external := strings.Repeat("a", 40), strings.Repeat("b", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	original := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	changed := gitDocument{"guide.md", strings.Repeat("2", 40), "external change"}
	g.search(root, base, true, original)
	before := primarySearch(t, r, "bench", 1)
	memoryWrite(t, filepath.Join(root, "guide.md"), changed.text)
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	g.tip(root, "main", external, 2)
	g.clean(root, 1)
	g.expect(root, 1, "", "remote", "get-url", "--all", "origin").result.exitCode = 2
	requestSync(t, r, "sync", "origin_unavailable")
	g.search(root, base, true, original)
	primarySearch(t, r, "bench", 1)
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	g.tip(root, "main", external, 1)
	if got := admittedJob(t, r, "stale-write").apply(t.Context(), addNote); got != changeHeld {
		t.Fatal(got)
	}
	g.check()
	g.acceptExternal(r, base, external)
	g.search(root, external, true, changed)
	primarySearch(t, r, "external change", 1)
	g.expect(root, 1, "commit\n", "cat-file", "-t", external)
	if !before.scope.valid() || before.scope.reusable(r.snapshot(t.Context(), "")) {
		t.Fatal("turn lifetime")
	}
	g.expect(root, 1, "", "cat-file", "-t", external).result.exitCode = 128
	if got := r.lookup("").changeJob("operation", "unreadable"); got != nil {
		t.Fatal("unreadable commit admitted for first save")
	}
	g.search(root, external, true, changed)
	primarySearch(t, r, "external change", 1)
}

func (g *gitRequests) stagedAdd(id, tip string) (*memoryJob, gitDocument) {
	t := g.t
	base := strings.Repeat("a", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, id)
	note := gitDocument{"memories/" + j.id + ".md", strings.Repeat("3", 40), "Blue boat\n"}
	g.expect(root, 1, "", "ls-tree", "-z", base, "--", note.path)
	g.tip(root, "main", base, 4)
	g.clean(root, 2)
	c := memoryCandidate{Job: j.id, Grant: j.source.writeGrant(), Repository: j.repository, Branch: "main", Base: base, Generation: j.generation, Path: note.path, Blob: note.blob, Evidence: memoryDigest(j.id, "add", "", "Blue boat", "", "")}
	g.stagedIndex(root, c, note, tip)
	return j, note
}

// The branch advances independently at dispatch. Cancellation must leave
// the staged candidate recoverable without a second merge on retry.
func (g *gitRequests) interruptedAdd(id, tip string) (*memoryJob, gitDocument) {
	t := g.t
	j, note := g.stagedAdd(id, tip)
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	j.source.primary.checkpoint = func(step string) {
		if step == "dispatch" {
			g.check()
			cancel()
		}
	}
	if got := j.apply(ctx, addNote); got != changeHeld || ctx.Err() == nil {
		t.Fatalf("initial status: %s, cancellation: %v", got, ctx.Err())
	}
	j.source.primary.checkpoint = nil
	g.check()
	return j, note
}

func TestExplicitMemoryRecoveredAddRetry(t *testing.T) {
	g := newGitRequests(t)
	tip, newer := strings.Repeat("b", 40), strings.Repeat("c", 40)
	j, boat := g.interruptedAdd("recovered-add", tip)
	s := j.source
	r := s.registry
	retry := func() {
		g.tip(s.Root, "main", tip, 1)
		g.expect(s.Root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+j.id, tip)
	}
	retry()
	if got := j.apply(t.Context(), addNote); got != changeCommitted {
		t.Fatalf("retry: %s", got)
	}
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	g.search(s.Root, tip, true, guide, boat)
	primarySearch(t, r, "Blue boat", 1)
	g.check()
	retry()
	if got := j.apply(t.Context(), addNote); got != changeCommitted {
		t.Fatalf("receipt retry: %s", got)
	}
	g.check()
	if s.baseline.Load().commit != tip {
		t.Fatal("duplicate publication")
	}
	g.expect(s.Root, 1, "commit\n", "cat-file", "-t", tip)
	second := admittedJob(t, r, "second-add")
	plane := gitDocument{"memories/" + second.id + ".md", strings.Repeat("4", 40), "Green plane\n"}
	g.publication(second, memoryEdit{Action: "add", Text: "Green plane"}, gitDocument{}, plane, newer, "")
	if got := second.apply(t.Context(), `{"action":"add","original":"","text":"Green plane"}`); got != changeCommitted {
		t.Fatalf("subsequent save: %s", got)
	}
	g.search(s.Root, newer, true, guide, boat, plane)
	primarySearch(t, r, "Green plane", 1)
	g.check()
	retry()
	if got := j.apply(t.Context(), addNote); got != changeCommitted {
		t.Fatalf("acknowledged retry: %s", got)
	}
	if got := s.baseline.Load().commit; got != newer {
		t.Fatalf("acknowledged retry changed baseline: %s", got)
	}
}

func TestExplicitMemoryRecoveredAddPreservesNewerBaseline(t *testing.T) {
	g := newGitRequests(t)
	tip, newer := strings.Repeat("b", 40), strings.Repeat("c", 40)
	j, _ := g.interruptedAdd("rewound-add", tip)
	s := j.source
	if !s.adopt(newer) {
		t.Fatal("adopt newer baseline")
	}
	g.tip(s.Root, "main", tip, 1)
	if got := j.apply(t.Context(), addNote); got != changeHeld {
		t.Fatalf("rewound retry: %s", got)
	}
	if got := s.baseline.Load().commit; got != newer {
		t.Fatalf("baseline = %s, want %s", got, newer)
	}
}
