package memory

import (
	"context"
	"encoding/json"
	"io"
	"io/fs"
	"net"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"testing/fstest"
	"testing/synctest"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
	"github.com/ryumiel/kiki/kiki-rio/internal/testgit"
)

const (
	addNote     = `{"action":"add","original":"","text":"Blue boat"}`
	correctNote = `{"action":"correct","original":"red bench","text":"blue bench"}`
	forgetNote  = `{"action":"forget","original":"red bench","text":""}`
)

func (j *Job) apply(ctx context.Context, raw string) string {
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

func changeFixture(t *testing.T) (*Registry, string) {
	t.Helper()
	p, origin := changeRepositories(t)
	return memoryFixture(t, p), origin
}

func freshChangeRepositories(t *testing.T) (*Source, string) {
	t.Helper()
	p := freshPrimaryFixture(t)
	origin := t.TempDir()
	memoryGit(t, origin, "init", "--bare", "-b", "main")
	memoryGit(t, p.Root, "remote", "add", "origin", origin)
	memoryGit(t, p.Root, "push", "origin", "main")
	p.Permission = "read_write"
	return p, origin
}

var changeSeed testgit.Seed

func changeRepositories(t *testing.T) (*Source, string) {
	t.Helper()
	return repositories(t, &changeSeed)
}

func repositories(t *testing.T, seed *testgit.Seed) (*Source, string) {
	t.Helper()
	root, origin := seed.Repositories(t, func(t *testing.T) (string, string) {
		p, remote := freshChangeRepositories(t)
		return p.Root, remote
	})
	return &Source{SourceRef: &sources.SourceRef{ID: "personal", Root: root, Kind: "primary", Branch: "main", Permission: "read_write"}}, origin
}

func TestRepositorySnapshot(t *testing.T) {
	// A backslash is part of a POSIX filename, even on a Windows test host.
	const name = "info/proof\\note"
	const contents = "example\x00\xff"
	src := fstest.MapFS{name: {Data: []byte(contents), Mode: 0755}, "empty": {Mode: fs.ModeDir | 0755}}
	snapshot := testgit.Snapshot(t, src)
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
	var seed testgit.Seed
	for range 2 {
		p, origin := repositories(t, &seed)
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
	check := func(p *Source, origin string) {
		t.Helper()
		if memoryGit(t, p.Root, "rev-parse", "HEAD^{tree}") != base || memoryGit(t, origin, "rev-parse", "main^{tree}") != base || memoryGit(t, p.Root, "status", "--porcelain") != "" {
			t.Fatal("fixture mutation leaked")
		}
	}
	check(b, other)
	check(changeRepositories(t))
}

func admittedJob(t *testing.T, r *Registry, id string) *Job {
	t.Helper()
	j := r.lookup("").ChangeJob("operation", id)
	if j == nil {
		t.Fatal("no job")
	}
	return j
}

// Recovery and transfer tests start from the single red-bench guide in
// freshPrimaryFixture. Only the initial search input is supplied. The patch
// still checks the base blob and mode before publishing.
func initialGuideJob(t *testing.T, r *Registry, id string) *Job {
	t.Helper()
	j := admittedJob(t, r, id)
	if j.base == "" {
		t.Fatal("missing initial commit")
	}
	j.lookup.reader = guideInputs{j.source: {revision: j.base, body: initialGuide}}
	return j
}

func requestSync(t *testing.T, r *Registry, action, want string) {
	t.Helper()
	if got := admittedJob(t, r, action).Sync(t.Context(), action); got != want {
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
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "correct")
	g.enumerate(root, base, true, red)
	g.publication(j, Edit{Action: "correct", Original: "red bench", Text: "blue bench"}, red, blue, corrected, blue.entry())
	if got := j.apply(t.Context(), correctNote); got != Committed || prior.scope.valid() || s.baseline.Load().commit != corrected {
		t.Fatal(got)
	}
	g.Check()
	g.search(root, corrected, true, blue)
	fresh := primarySearch(t, r, "blue bench", 1)
	g.Expect(root, 1, "commit\n", "cat-file", "-t", corrected)
	j = admittedJob(t, r, "forget")
	g.enumerate(root, corrected, true, blue)
	g.publication(j, Edit{Action: "forget", Original: "blue bench"}, blue, empty, forgotten, empty.entry())
	if got := j.apply(t.Context(), strings.ReplaceAll(forgetNote, "red bench", "blue bench")); got != Committed || fresh.scope.valid() || s.baseline.Load().commit != forgotten {
		t.Fatal(got)
	}
	g.Check()
	g.search(root, forgotten, false, empty)
	primarySearch(t, r, "bench", 0)
	g.Expect(root, 1, "commit\n", "cat-file", "-t", forgotten)
	g.Tip(root, "main", forgotten, 1)
	g.Clean(root, 1)
	g.Expect(root, 1, "", "remote", "get-url", "--all", "origin").Result.ExitCode = 2
	requestSync(t, r, "sync", "local_only")
	g.Check()
	g.Bind(root, "main")
	g.Tip(root, "main", forgotten, 1)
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
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	g.Tip(root, "main", base, 1)
	g.Clean(root, 1)
	g.Origin(root, dest, 1)
	done := g.transfers(r.Sources[0], listOrigin(dest, base))
	requestSync(t, r, "sync", "up_to_date")
	done()

	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "sync")
	note := gitDocument{"memories/" + j.id + ".md", strings.Repeat("d", 40), "Blue boat\n"}
	g.publication(j, Edit{Action: "add", Text: "Blue boat"}, gitDocument{}, note, local, "")
	if got := j.apply(t.Context(), addNote); got != Committed {
		t.Fatal(got)
	}
	g.Check()
	done = g.fetchOnly(r, dest, local, base, base)
	g.Expect(root, 1, "", "merge-base", "--is-ancestor", local, base).Result.ExitCode = 1
	g.Expect(root, 1, "", "merge-base", "--is-ancestor", base, local)
	requestSync(t, r, "pull", "local_ahead")
	done()
	g.push(r, "sync", dest, local, local, base)
	done = g.fetchOnly(r, dest, local, remote, remote)
	g.Expect(root, 1, "", "merge-base", "--is-ancestor", local, remote)
	requestSync(t, r, "push", "pull_required")
	done()
	g.fastForward(r, "sync", dest, local, remote)
	g.search(root, remote, true, gitDocument{"guide.md", strings.Repeat("e", 40), "external sync"}, note)
	primarySearch(t, r, "external", 1)
}

func TestExplicitMemoryCheckoutIdentity(t *testing.T) {
	for _, tc := range []struct {
		name string
		exit int
		want string
	}{
		{"unverified branch", 128, "checkout_blocked"},
		{"detached", 1, "branch_mismatch"},
		{"different worktree", 0, "checkout_blocked"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			g := newGitRequests(t)
			s := g.primary(strings.Repeat("a", 40)).Sources[0]
			head := ""
			if tc.exit == 0 {
				head = "refs/heads/main\n"
				g.Expect(s.Root, 1, t.TempDir()+"\n", "rev-parse", "--show-toplevel")
			}
			g.Expect(s.Root, 1, head, "symbolic-ref", "--quiet", "HEAD").Result.ExitCode = tc.exit
			// No status query is allowed against an unidentified checkout.
			if got := s.checkoutIssue(g.context()); got != tc.want {
				t.Fatalf("got %s, want %s", got, tc.want)
			}
			g.Check()
		})
	}
}

func TestExplicitMemoryDirtyCheckout(t *testing.T) {
	for _, kind := range []string{"dirty", "staged", "merge", "wrong-branch"} {
		t.Run(kind, func(t *testing.T) {
			g := newGitRequests(t)
			base := strings.Repeat("a", 40)
			r := g.primary(base)
			root := r.Sources[0].Root
			g.Expect(root, 2, "commit\n", "cat-file", "-t", base)
			j := admittedJob(t, r, kind)
			g.Tip(root, "main", base, 2)
			g.Expect(root, 1, "", "ls-tree", "-z", base, "--", "memories/"+j.id+".md")
			before := initialGuide
			switch kind {
			case "dirty", "staged":
				before = "operator edit"
				memoryWrite(t, filepath.Join(root, "guide.md"), before)
				status := " M guide.md\n"
				if kind == "staged" {
					status = "M  guide.md\n"
				}
				g.Expect(root, 2, "refs/heads/main\n", "symbolic-ref", "--quiet", "HEAD")
				g.Expect(root, 2, root+"\n", "rev-parse", "--show-toplevel")
				g.Expect(root, 2, status, "status", "--porcelain=v1", "--untracked-files=normal", "--ignore-submodules=none")
			case "merge":
				memoryWrite(t, filepath.Join(root, ".git", "MERGE_HEAD"), j.base+"\n")
			case "wrong-branch":
				g.Expect(root, 2, "refs/heads/elsewhere\n", "symbolic-ref", "--quiet", "HEAD")
			}
			if got := j.apply(t.Context(), addNote); got != "checkout_blocked" {
				t.Fatal(got)
			}
			requestSync(t, r, "sync", map[string]string{"dirty": "dirty_checkout", "staged": "dirty_checkout", "merge": "checkout_blocked", "wrong-branch": "branch_mismatch"}[kind])
			if data, err := os.ReadFile(filepath.Join(root, "guide.md")); err != nil || string(data) != before || j.source.baseline.Load().commit != base {
				t.Fatal("changed checkout")
			}
		})
	}
	g := newGitRequests(t)
	base := strings.Repeat("a", 40)
	r := g.primary(base)
	g.Expect(r.Sources[0].Root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "retired")
	r.Retire()
	if j.Sync(t.Context(), "push") != Held {
		t.Fatal("revoked grant")
	}
}

func (g *gitRequests) changeGuide(r *Registry, id, action, base, next string) *Job {
	t := g.t
	t.Helper()
	g.Expect(r.Sources[0].Root, 1, "commit\n", "cat-file", "-t", base)
	j := initialGuideJob(t, r, id)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	edited, args := editedGuide(), forgetNote
	e := Edit{Action: action, Original: "red bench"}
	if action == "correct" {
		args, e.Text = correctNote, "blue bench"
		edited.text = "# Station\n\n## Lobby\nblue bench\n"
	}
	g.publication(j, e, guide, edited, next, edited.entry())
	if got := j.apply(t.Context(), args); got != Committed || j.source.baseline.Load().commit != next {
		t.Fatal(got)
	}
	g.Check()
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
			if got := j.apply(t.Context(), strings.ReplaceAll(tc.args, "bench", "chair")); got != Held {
				t.Fatal(got)
			}
		})
	}
	t.Run("add", func(t *testing.T) {
		g := newGitRequests(t)
		base, next := strings.Repeat("a", 40), strings.Repeat("c", 40)
		r := g.primary(base)
		g.Expect(r.Sources[0].Root, 1, "commit\n", "cat-file", "-t", base)
		j := admittedJob(t, r, "1")
		note := gitDocument{"memories/" + j.id + ".md", strings.Repeat("d", 40), "Blue boat\n"}
		g.publication(j, Edit{Action: "add", Text: "Blue boat"}, gitDocument{}, note, next, "")
		if got := j.apply(t.Context(), addNote); got != Committed || j.source.baseline.Load().commit != next {
			t.Fatal(got)
		}
		g.Check()
		if got := j.apply(t.Context(), strings.ReplaceAll(addNote, "boat", "cat")); got != Held {
			t.Fatal(got)
		}
	})
}

func TestExplicitMemoryGuards(t *testing.T) {
	g := newGitRequests(t)
	base, advanced := strings.Repeat("a", 40), strings.Repeat("b", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	g.Tip(root, "main", base, 1)
	j := initialGuideJob(t, r, "1")
	s := j.source
	if got := j.apply(t.Context(), strings.Replace(correctNote, "red bench", "zebra", 1)); got != Clarify {
		t.Fatal(got)
	}
	j.lookup.reader = nil
	g.Check()
	g.Tip(root, "main", advanced, 1)
	if got := j.apply(t.Context(), correctNote); got != Held {
		t.Fatal(got)
	}
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	j = admittedJob(t, r, "2")
	if err := s.advanceRecoveryGeneration(newID()); err != nil {
		t.Fatal(err)
	}
	if got := j.apply(t.Context(), addNote); got != Held {
		t.Fatal(got)
	}
	r = g.openSources(memoryConfig(t, s), map[string]string{s.ID: advanced})
	g.Expect(root, 1, "commit\n", "cat-file", "-t", advanced)
	j = admittedJob(t, r, "3")
	if err := os.Rename(r.Path(), filepath.Join(filepath.Dir(r.Path()), "old")); err != nil {
		t.Fatal(err)
	}
	if got := j.apply(t.Context(), forgetNote); got != Held {
		t.Fatal(got)
	}
	g.Check()
	secondary := stationFiles(t, "secondary", "blue")
	gitDirectory(t, secondary)
	other := g.openSources(memoryConfig(t, secondary), map[string]string{secondary.ID: base})
	g.Expect(secondary.Root, 1, "commit\n", "cat-file", "-t", base)
	if other.lookup("").ChangeJob("operation", "1") != nil {
		t.Fatal("secondary offered write")
	}
}

func TestExplicitMemoryLostReply(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := initialGuideJob(t, r, "lost")
	original := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	updated := gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\nblue bench\n"}
	g.throughMerge(j, Edit{Action: "correct", Original: "red bench", Text: "blue bench"}, original, updated, next)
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
	g.Check()
	g.Bind(root, "main")
	g.Tip(root, "main", next, 2)
	g.Expect(root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+j.id, next)
	g.CheckTree(root, base, next, updated.entry())
	g.Tip(root, "main", next, 2)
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
	var jobs []*Job
	for _, id := range []string{"a", "b"} {
		p := &Source{SourceRef: &sources.SourceRef{ID: id, Kind: "primary", Permission: "read_write", Branch: "main", Root: t.TempDir()}}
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
	if a != Committed || b != Committed || memoryGit(t, remote, "for-each-ref") != "" {
		t.Fatal(a, b)
	}
	requestSync(t, jobs[0].source.registry, "push", "pushed")
	requestSync(t, jobs[1].source.registry, "sync", "diverged")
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
func aheadFixture(t *testing.T) (*Registry, string, string) {
	t.Helper()
	primary, origin := changeRepositories(t)
	base := memoryGit(t, origin, "rev-parse", "main")
	commitOrdinaryNote(t, primary.Root, "Blue boat")
	if memoryGit(t, primary.Root, "rev-parse", "HEAD") == base {
		t.Fatal("missing local commit ahead of origin")
	}
	return memoryFixture(t, primary), origin, base
}

func TestExplicitMemoryOfflineGrant(t *testing.T) {
	g := newGitRequests(t)
	base, clean, next := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	g.changeGuide(r, "offline", "forget", base, clean)
	const dest = "https://example.invalid/offline"
	g.Expect(root, 1, "commit\n", "cat-file", "-t", clean)
	g.Tip(root, "main", clean, 1)
	g.Clean(root, 1)
	g.Origin(root, dest, 1)
	list := listOrigin(dest, "")
	list.Output, list.ExitCode = "", 128
	done := g.transfers(r.Sources[0], list)
	requestSync(t, r, "sync", "sync_failed")
	done()
	g.search(root, clean, false, editedGuide())
	primarySearch(t, r, "bench", 0)
	g.Expect(root, 1, "commit\n", "cat-file", "-t", clean)
	j := admittedJob(t, r, "after")
	note := gitDocument{"memories/" + j.id + ".md", strings.Repeat("3", 40), "Blue boat\n"}
	g.publication(j, Edit{Action: "add", Text: "Blue boat"}, gitDocument{}, note, next, "")
	if got := j.apply(t.Context(), addNote); got != Committed || j.source.baseline.Load().commit != next {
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
	g.Expect(root, 1, "", "merge-base", "--is-ancestor", base, moved)
	g.Origin(root, dest, 1)
	g.Expect(root, 1, "refs/heads/other\n", "symbolic-ref", "--quiet", "HEAD")
	requestSync(t, r, "pull", "branch_mismatch")
	done()
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	if got := PrimaryReference(r.Snapshot(t.Context(), "")); before != 2 || got.revision != base {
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
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "1")
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	update := gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\nblue bench\n"}
	g.enumerate(root, base, true, guide)
	g.publication(j, Edit{Action: "correct", Original: "red bench", Text: "blue bench"}, guide, update, local, update.entry())
	if got := j.apply(t.Context(), correctNote); got != Committed || !j.source.unblocked() {
		t.Fatal(got)
	}
	g.Check()
	for _, direction := range []string{"sync", "pull", "push"} {
		done := g.fetchOnly(r, dest, local, remote, remote)
		g.Expect(root, 1, "", "merge-base", "--is-ancestor", local, remote).Result.ExitCode = 1
		g.Expect(root, 1, "", "merge-base", "--is-ancestor", remote, local).Result.ExitCode = 1
		requestSync(t, r, direction, "diverged")
		done() // Neither a merge nor a push is allowed on divergence.
		if j.source.baseline.Load().commit != local {
			t.Fatal("divergence changed the adopted pin")
		}
	}
	done := g.fetchOnly(r, dest, local, remote, remote)
	g.Expect(root, 1, "", "merge-base", "--is-ancestor", local, remote).Result.ExitCode = 128
	requestSync(t, r, "sync", "sync_failed")
	done()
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
				g.Bind(root, "main")
				g.Tip(root, "main", base, 1)
				var err error
				r, err = loadMemory(g.context(), memoryConfig(t, &registration))
				if err != nil {
					t.Fatal(err)
				}
				root = alias
			}
			g.Expect(source.Root, 1, "commit\n", "cat-file", "-t", base)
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
			if j.source.writeBound() || j.apply(t.Context(), addNote) != Held || j.source.baseline.Load().commit != j.base {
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
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := initialGuideJob(t, r, "interrupt")
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	edited := gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\nblue bench\n"}
	g.document(root, base, guide)
	g.Expect(root, 1, guide.entry(), "ls-tree", "-z", base, "--", guide.path)
	g.Expect(root, 1, guide.blob+"\n", "rev-parse", "--verify", base+":"+guide.path)
	g.Tip(root, "main", base, 2)
	g.Clean(root, 1)
	c := memoryCandidate{Job: j.id, Grant: j.source.writeGrant(), Repository: j.repository, Branch: "main", Base: base, Generation: j.generation, Path: edited.path, Blob: edited.blob, Evidence: Digest(j.id, "correct", "red bench", "blue bench", "", "")}
	pin := g.stagedIndex(root, c, edited, next)
	marker := step == "marker-synced"
	if marker {
		g.Tip(root, "main", base, 6)
		g.Clean(root, 1)
		g.Repository(root, 1)
		g.document(root, base, guide)
		g.Expect(root, 1, guide.blob+"\n", "rev-parse", "--verify", base+":"+guide.path)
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
	g.Check()
	if !reached || j.source.unblocked() == marker || j.source.baseline.Load().commit != base {
		t.Fatal("wrong interruption state", step)
	}
	g.Bind(root, "main")
	g.Tip(root, "main", base, 6)
	g.Clean(root, 2)
	if !marker {
		g.withdrawalInput(root, base, guide)
	}
	merge := g.MergeCandidate(root, next, pin)
	g.Expect(root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+j.id, next).After = merge
	g.CheckTree(root, base, next, edited.entry())
	g.Tip(root, "main", next, 3)
	restarted, err := loadMemory(g.context(), r.Path())
	if err != nil {
		t.Fatal(err)
	}
	if !restarted.Sources[0].unblocked() || restarted.Sources[0].baseline.Load().commit != next {
		t.Fatal("stranded withdrawal")
	}
	g.Check()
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
	if got := j.apply(t.Context(), addNote); got != Committed {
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
	if err := c.build(t.Context(), j.source, Patch{path: path}); err != nil {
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
	for _, want := range []string{Held, "dirty_checkout", "branch_mismatch"} {
		t.Run(want, func(t *testing.T) {

			g := newGitRequests(t)
			local, remote := strings.Repeat("a", 40), strings.Repeat("b", 40)
			const origin = "https://example.invalid/registered"
			const replacement = "https://example.invalid/other"
			r := g.primary(local)
			src := r.Sources[0]
			root := src.Root
			g.Expect(root, 1, "commit\n", "cat-file", "-t", local)
			g.Tip(root, "main", local, 1)
			g.Clean(root, 1)
			g.Origin(root, origin, 2)
			g.Expect(root, 1, "", "merge-base", "--is-ancestor", local, remote).Result.ExitCode = 1
			g.Expect(root, 1, "", "merge-base", "--is-ancestor", remote, local)
			// The local candidate is ahead. Build the push environment, but
			// the final check must block the push and report the reason.
			done := g.transfers(src, listOrigin(origin, remote), fetchOrigin(origin, remote), gitTransfer{})
			dispatched := false
			src.primary.checkpoint = func(step string) {
				if step == "dispatch" {
					g.Check()
					dispatched = true
					if want == Held {
						g.Origin(root, replacement, 1)
						return
					}
					g.Origin(root, origin, 1)
					if want == "branch_mismatch" {
						g.Expect(root, 1, "refs/heads/other\n", "symbolic-ref", "--quiet", "HEAD")
						return
					}
					g.Expect(root, 1, "refs/heads/main\n", "symbolic-ref", "--quiet", "HEAD")
					g.Expect(root, 1, root+"\n", "rev-parse", "--show-toplevel")
					g.Expect(root, 1, " M guide.md\n", "status", "--porcelain=v1", "--untracked-files=normal", "--ignore-submodules=none")
				}
			}
			requestSync(t, r, "push", want)
			done()
			if !dispatched || src.baseline.Load().commit != local {
				t.Fatal("missed destination check")
			}
		})
	}
}

func TestExplicitMemoryCompletedTransferWithoutPin(t *testing.T) {
	g := newGitRequests(t)
	base := strings.Repeat("a", 40)
	s := g.primary(base).Sources[0]
	memoryWrite(t, filepath.Join(s.common, recoveryGenerationName), "")
	for _, result := range []string{"pushed", "pulled"} {
		if got := s.finishSync(strings.Repeat("b", 40), result); got != result+"_pin_unavailable" || s.baseline.Load().commit != base {
			t.Fatal(got)
		}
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

func TestExplicitMemoryReplacedRepository(t *testing.T) {
	g := newGitRequests(t)
	base := strings.Repeat("a", 40)
	r := g.primary(base)
	g.Expect(r.Sources[0].Root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "store")
	s := j.source
	if err := os.Rename(s.common, s.common+"-old"); err != nil {
		t.Fatal(err)
	}
	gitDirectory(t, s)
	if got := j.apply(t.Context(), addNote); got != Held || s.baseline.Load().commit != j.base {
		t.Fatalf("repository replaced after admission, result %s", got)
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
			g.Check()
			sourceCommandContext(t, g.context(), r.Path(), true, "", "permission", s.ID, "read_only")
			dispatched = true
		}
	}
	if got := j.apply(t.Context(), addNote); !dispatched || got != Held || s.baseline.Load().commit != j.base {
		t.Fatalf("publication after permission change: %s", got)
	}
	fresh := g.openSources(r.Path(), map[string]string{s.ID: j.base})
	g.Expect(s.Root, 1, "commit\n", "cat-file", "-t", j.base)
	if !fresh.Sources[0].readable() || fresh.lookup("").ChangeJob("operation", "next") != nil {
		t.Fatal("read-only grant must retain lookup without offering a change")
	}
}

func TestExplicitMemoryDispatchTip(t *testing.T) {
	g := newGitRequests(t)
	j, _ := g.stagedAdd("local-tip", strings.Repeat("b", 40))
	dispatched := false
	j.source.primary.checkpoint = func(step string) {
		if step == "dispatch" {
			g.Check()
			dispatched = true
			g.Tip(j.source.Root, "main", strings.Repeat("c", 40), 1)
		}
	}
	if got := j.apply(t.Context(), addNote); !dispatched || got != Held || j.source.baseline.Load().commit != j.base {
		t.Fatalf("local tip advanced before dispatch: %s", got)
	}
}

func TestExplicitMemoryCommittedMatches(t *testing.T) {
	g := newGitRequests(t)
	base := strings.Repeat("a", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	duplicate := filepath.Join(root, "duplicate.md")
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "duplicate")
	if err := os.Symlink(filepath.Join(root, "guide.md"), duplicate); err != nil {
		t.Skipf("file links unavailable: %v", err)
	}
	g.Tip(root, "main", base, 1)
	g.enumerate(root, base, true, gitDocument{"duplicate.md", strings.Repeat("2", 40), "red bench"}, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
	if got := j.apply(t.Context(), forgetNote); got != Clarify || j.source.baseline.Load().commit != base {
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
	go func() { done <- j.Sync(ctx, "pull") }()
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

// Use the ordinary proposal decoder, line matcher and edit planner against
// fixed text. ConversationTarget covers verified replies and publication.
type editDocument struct{ path, body string }

func planExcerpt(t *testing.T, raw string, limit int, cite bool, docs ...editDocument) (Patch, error) {
	t.Helper()
	ref := maintenancePin(t)
	s := ref.source
	m := &Lookup{left: s.registry.Limits, sources: []*Source{s}}
	if limit > 0 {
		m.left.Hits = limit
	}
	j := Job{source: s, base: ref.revision}
	search := func(q Query) object {
		query, ok := m.resolveSearch(q)
		if !ok || q.Source != s.ID {
			t.Fatalf("invalid search: %+v", q)
		}
		remaining := m.left.Output - 48
		for _, d := range docs {
			if err := m.matchDocument(t.Context(), s, d.path, ref.revision, query, []byte(d.body), &remaining); err != nil {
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
		search(Query{Operation: SearchDocuments, Source: s.ID, Text: "East gate"})
		if len(m.hits) != 2 || m.hits[0].Target == "" || m.hits[0].First != m.hits[0].Last {
			t.Fatal(m.hits)
		}
		j.SetTargets(m.hits)
		raw = strings.TrimSuffix(raw, "}") + `,"target":"` + m.hits[0].Target + `"}`
		search = func(Query) object { t.Fatal("searched again after citation"); return nil }
	}
	e, ok := fixtureEdit(raw)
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
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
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
	ref := Reference{source: s, revision: j.base}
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
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "legacy-lost")
	ctx, s := t.Context(), j.source
	c := memoryCandidate{Job: j.id, Base: j.base, Repository: s.repositoryKey(remote), Grant: s.writeGrant(), Generation: j.generation, Branch: s.Branch, Attempted: true}
	edited := gitDocument{"guide.md", strings.Repeat("2", 40), "blue bench"}
	expected := c
	expected.Path, expected.Blob = edited.path, edited.blob
	g.stagedIndex(root, expected, edited, candidate)
	g.withdrawalInput(root, base, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
	if err := c.build(ctx, s, Patch{"guide.md", "100644", []byte("blue bench")}); err != nil {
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
	g.Check()
	restarted := g.openSources(r.Path(), map[string]string{s.ID: base})
	if restarted.Sources[0].unblocked() {
		t.Fatal("remote alone cannot clear a local hold")
	}
	g.Bind(root, "main")
	g.Tip(root, "main", later, 1)
	g.Expect(root, 1, "", "merge-base", "--is-ancestor", candidate, later)
	g.CheckTree(root, base, later, edited.entry())
	g.Tip(root, "main", later, 2)
	restarted, err = loadMemory(g.context(), r.Path())
	if err != nil || !restarted.Sources[0].unblocked() {
		t.Fatal("hold after local recovery", err)
	}
	g.Check()
	g.search(root, later, true, edited)
	if hit := primarySearch(t, restarted, "blue bench", 1).lookup.hits[0]; hit.Version != later || hit.Path != edited.path {
		t.Fatal(hit)
	}

}

// Start at the durable receipt left by a committed withdrawal. Use the real
// marker, journal, registration and generation files throughout recovery.
func pendingWithdrawal(t *testing.T, src *Source, w primaryWithdrawal, commit string) {
	t.Helper()
	raw, err := json.Marshal(w.record())
	if err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(src.common, pendingName), string(raw))
	saveWithdrawal(t, src, w, commit)
}

func saveWithdrawal(t *testing.T, src *Source, w primaryWithdrawal, commit string) {
	t.Helper()
	db, err := src.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	c := memoryCandidate{Job: Digest("forget"), Repository: src.repositoryKey(""), Branch: w.Branch, Base: w.Base, Path: w.Path, Blob: w.Replacement, Withdrawal: &w, Commit: commit, Attempted: true, Published: true, Grant: src.writeGrant()}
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
			ref := &Source{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "reference", Root: root}}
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
			bind := func() *Registry {
				t.Helper()
				g.Bind(root, "main")
				if !ref.Disabled {
					g.Bind(root, "reference")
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
				g.Tip(root, "main", clean, 1)
				g.Expect(root, 1, "", "merge-base", "--is-ancestor", original, clean)
				g.Expect(root, 1, edited.entry(), "ls-tree", "-rz", clean)
				g.Tip(root, "reference", original, 1)
				g.Expect(root, 1, aliasTree, "ls-tree", "-rz", original)
			}
			blocked()
			if s.reconcile(ctx, w, clean) == nil || s.unblocked() {
				t.Fatal("old alias released")
			}
			g.Check()
			unpin := func() {
				g.Expect(root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+Digest("forget"), clean)
			}
			if mode == "disabled" {
				// Restart, first through the journal and then the baseline.
				for _, enabled := range []bool{false, true} {
					if enabled {
						g.Bind(root, "reference")
						g.Tip(root, "reference", original, 1)
						if err := sources.Manage(ctx, name, []string{"enable", ref.ID}, strings.NewReader(""), io.Discard, Storage{}); err != nil {
							t.Fatal(err)
						}
						ref.Disabled = false
					}
					next := bind()
					g.Tip(root, "main", clean, 2)
					unpin()
					blocked()
					g.Expect(root, 1, "", "merge-base", "--is-ancestor", clean, clean)
					blocked()
					src := next.Sources[0]
					src.recoverChanges(ctx)
					if enabled {
						g.Tip(root, "reference", original, 1)
					}
					next.initializeBaselines(ctx, nil)
					if src.unblocked() {
						t.Fatal("disabled alias released")
					}
					if enabled {
						g.search(root, clean, false, edited)
						g.Repository(root, 2)
						g.Expect(root, 3, "commit\n", "cat-file", "-t", original)
						g.Guide(root, original, initialGuide, 1)
						g.masked(root, edited, gitDocument{"guide.md", blob, initialGuide})
						primarySearch(t, next, "red bench", 0)
					}
					g.Check()
				}
				return
			}
			next := bind()
			src := next.Sources[0]
			head := clean
			if mode == "history" {
				head = strings.Repeat("e", 40)
				g.Expect(root, 1, "", "merge-base", "--is-ancestor", clean, head)
			} else {
				unpin()
			}
			g.Tip(root, "main", head, 2)
			g.Expect(root, 1, "", "merge-base", "--is-ancestor", original, head)
			g.Expect(root, 1, edited.entry(), "ls-tree", "-rz", head)
			if mode == "moving" {
				g.Tip(root, "reference", clean, 1)
				g.Expect(root, 1, edited.entry(), "ls-tree", "-rz", clean)
				g.Tip(root, "reference", original, 1)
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
				if ids, err := pendingJobs(ctx, db); err != nil || len(ids) != 1 || ids[0] != Digest("forget") {
					t.Fatal("lost pending receipt", err)
				}
				return
			}
			g.Tip(root, "main", head, 3)
			absent := mode == "deleted" || mode == "descendant"
			if absent {
				listing := ""
				if mode == "descendant" {
					listing = "refs/heads/reference/archive " + original + "\n"
				}
				for range 2 {
					g.Branch(root, "reference", listing)
					g.Expect(root, 1, "", "show-ref", "--exists", "refs/heads/reference").Result.ExitCode = 2
				}
			} else {
				g.Tip(root, "reference", clean, 2)
				g.Expect(root, 1, edited.entry(), "ls-tree", "-rz", clean)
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
			g.Check()
			if absent {
				g.Expect(root, 1, "commit\n", "cat-file", "-t", head)
				if _, ok := next.Snapshot(ctx, "")[next.Sources[1]]; ok {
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

func replayWithdrawal(t *testing.T, ctx context.Context, src *Source, want string) {
	t.Helper()
	db, err := src.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	c, err := readCandidate(db, Digest("forget"))
	if err != nil || c.Withdrawal == nil {
		t.Fatal("missing withdrawal receipt", err)
	}
	if got := c.commitLocal(ctx, src, db); got != want {
		t.Fatalf("withdrawal got %s want %s", got, want)
	}
	ids, err := pendingJobs(t.Context(), db)
	if err != nil || want == Committed && len(ids) != 0 || want != Committed && (len(ids) != 1 || ids[0] != c.Job) {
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
			ref := &Source{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "reference", Root: root, Activity: "tour", Permission: "read_only"}}
			name := memoryConfig(t, p, ref)
			g := newGitRequests(t)
			start := func() *Registry {
				t.Helper()
				g.Bind(root, "main")
				g.Bind(root, "reference")
				reg, err := loadMemory(g.context(), name)
				if err != nil {
					t.Fatal(err)
				}
				g.Check()
				return reg
			}
			g.Tip(root, "main", base, 1)
			g.Tip(root, "reference", pinned, 1)
			r := start()
			lookup := func(q string, want int) *Lookup {
				t.Helper()
				m := r.lookup("tour")
				result := m.Read(t.Context(), Query{Operation: SearchDocuments, Text: q})
				if len(m.hits) != want || !m.VerifyReply(t.Context(), result, nil) {
					t.Fatal(q, result)
				}
				g.Check()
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
				g.Tip(root, "reference", pinned, 1)
				g.Expect(root, 1, guide.entry()+park.entry(), "ls-tree", "-rz", pinned)
			}
			allow := func(oid, tree string) {
				g.Tip(root, "reference", oid, 2)
				g.Expect(root, 1, tree, "ls-tree", "-rz", oid)
				g.Tip(root, "main", clean, 2)
			}
			if alias {
				block()
			} else {
				allow(pinned, park.entry())
			}
			want := Committed
			if alias {
				want = "committed_reconciliation_pending"
			}
			replayWithdrawal(t, t.Context(), src, want)
			if src.unblocked() == alias {
				t.Fatal("unexpected withdrawal state")
			}
			g.Check()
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
				if old.Read(t.Context(), Query{Operation: ReadMatch, Match: 1})["text"] != nil {
					t.Fatal("prior handle revived")
				}
			}
			check()
			if alias {
				g.replayWithdrawal(root, base, clean, edited.entry())
				block()
				g.Expect(root, 1, "", "merge-base", "--is-ancestor", clean, clean)
				g.CheckTree(root, base, clean, edited.entry())
				block()
			}
			g.Tip(root, "main", clean, 1)
			g.Tip(root, "reference", pinned, 1)
			r = start()
			check()
			if r.Sources[0].unblocked() == alias {
				t.Fatal("unexpected recovery state")
			}
			if alias {
				// A pending withdrawal holds transport for both registrations.
				// The lookup above still reads park.md from the Secondary.
				results := r.StartupCheck()(t.Context())
				if results[r.Sources[1].ID] != "unverified" {
					t.Fatal("usable local source hidden by transfer hold", results)
				}
			}
			// The external advance is observable at the next startup only.
			// No branch lookup is permitted in the still-pinned conversation.
			check()
			g.Tip(root, "main", clean, 1)
			if alias {
				g.replayWithdrawal(root, base, clean, edited.entry())
				allow(advanced, freshGuide.entry()+park.entry())
			} else {
				g.Tip(root, "reference", advanced, 1)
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
			read := m.Read(t.Context(), Query{Operation: ReadMatch, Match: fresh.Match})
			if !m.VerifyReply(t.Context(), read, nil) || read["text"] != "fresh bench" || read["citation"] == nil {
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
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "correct")
	// The same blob participates in withdrawal, but .txt must never be read.
	excluded := gitDocument{path: alias.path}
	g.enumerate(root, base, true, excluded, original)
	g.throughMerge(j, Edit{Action: "correct", Original: "red bench", Text: "blue bench"}, original, updated, next)
	ref := "refs/rio/pending/" + j.id
	g.Expect(root, 1, "", "update-ref", "--no-deref", "-d", ref, next)
	g.CheckTree(root, base, next, tree)
	if got := j.apply(t.Context(), correctNote); got != "committed_reconciliation_pending" {
		t.Fatal(got)
	}
	g.Check()
	g.Bind(root, "main")
	g.Tip(root, "main", next, 1)
	g.Expect(root, 1, "", "update-ref", "--no-deref", "-d", ref, next)
	g.CheckTree(root, base, next, tree)
	g.Tip(root, "main", next, 1)
	g.Expect(root, 1, "", "merge-base", "--is-ancestor", next, next)
	g.CheckTree(root, base, next, tree)
	r, err := loadMemory(g.context(), r.Path())
	if err != nil || r.Sources[0].unblocked() {
		t.Fatal("alias hold lost", err)
	}
	g.Check()
	g.Expect(root, 1, "commit\n", "cat-file", "-t", next)
	independent := admittedJob(t, r, "independent")
	boat := gitDocument{"memories/" + independent.id + ".md", strings.Repeat("3", 40), "Blue boat\n"}
	g.Expect(root, 1, "", "merge-base", "--is-ancestor", next, next)
	g.publication(independent, Edit{Action: "add", Text: "Blue boat"}, gitDocument{}, boat, added, "")
	if got := independent.apply(t.Context(), addNote); got != Committed {
		t.Fatal(got)
	}
	g.Check()
	for i, query := range []string{"red bench", "Blue boat"} {
		g.search(root, added, i == 1, excluded, updated, boat)
		for _, doc := range []gitDocument{updated, boat} {
			g.Expect(root, 1, doc.blob+"\n", "hash-object", "--stdin").Input = doc.text
		}
		primarySearch(t, r, query, i)
	}
}

func TestExplicitMemoryLegacyRecovery(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("c", 40)
	r, remote := g.primary(base), t.TempDir()
	g.Expect(r.Sources[0].Root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, "legacy")
	ctx, s := t.Context(), j.source
	c := memoryCandidate{Job: j.id, Base: j.base, Repository: s.repositoryKey(remote), Grant: s.writeGrant(), Generation: j.generation, Branch: s.Branch}
	expected := c
	expected.Path, expected.Blob = "legacy.md", strings.Repeat("2", 40)
	g.stagedIndex(s.Root, expected, gitDocument{expected.Path, expected.Blob, "old pending task"}, next)
	if err := c.build(ctx, s, Patch{"legacy.md", "100644", []byte("old pending task")}); err != nil {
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
	g.Check()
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
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	g.Tip(root, "main", external, 1)
	g.Clean(root, 1)
	g.Expect(root, 1, "", "remote", "get-url", "--all", "origin").Result.ExitCode = 2
	requestSync(t, r, "sync", "local_only")
	if r.Sources[0].baseline.Load().commit != external {
		t.Fatal("local-only sync retained stale tip")
	}
	g.search(root, external, true, changed)
	primarySearch(t, r, "external change", 1)
	g.Expect(root, 1, "commit\n", "cat-file", "-t", external)
	if !before.scope.valid() || before.scope.reusable(r.Snapshot(t.Context(), "")) {
		t.Fatal("turn lifetime")
	}
	g.Expect(root, 1, "", "cat-file", "-t", external).Result.ExitCode = 128
	if got := r.lookup("").ChangeJob("operation", "unreadable"); got != nil {
		t.Fatal("unreadable commit admitted for first save")
	}
	g.search(root, external, true, changed)
	primarySearch(t, r, "external change", 1)
}

func (g *gitRequests) stagedAdd(id, tip string) (*Job, gitDocument) {
	t := g.t
	base := strings.Repeat("a", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(t, r, id)
	note := gitDocument{"memories/" + j.id + ".md", strings.Repeat("3", 40), "Blue boat\n"}
	g.Expect(root, 1, "", "ls-tree", "-z", base, "--", note.path)
	g.Tip(root, "main", base, 4)
	g.Clean(root, 2)
	c := memoryCandidate{Job: j.id, Grant: j.source.writeGrant(), Repository: j.repository, Branch: "main", Base: base, Generation: j.generation, Path: note.path, Blob: note.blob, Evidence: Digest(j.id, "add", "", "Blue boat", "", "")}
	g.stagedIndex(root, c, note, tip)
	return j, note
}

// The branch advances independently at dispatch. Cancellation must leave
// the staged candidate recoverable without a second merge on retry.
func (g *gitRequests) interruptedAdd(id, tip string) (*Job, gitDocument) {
	t := g.t
	j, note := g.stagedAdd(id, tip)
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	j.source.primary.checkpoint = func(step string) {
		if step == "dispatch" {
			g.Check()
			cancel()
		}
	}
	if got := j.apply(ctx, addNote); got != Held || ctx.Err() == nil {
		t.Fatalf("initial status: %s, cancellation: %v", got, ctx.Err())
	}
	j.source.primary.checkpoint = nil
	g.Check()
	return j, note
}

func TestExplicitMemoryRecoveredAddRetry(t *testing.T) {
	g := newGitRequests(t)
	tip, newer := strings.Repeat("b", 40), strings.Repeat("c", 40)
	j, boat := g.interruptedAdd("recovered-add", tip)
	s := j.source
	r := s.registry
	retry := func() {
		g.Tip(s.Root, "main", tip, 1)
		g.Expect(s.Root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+j.id, tip)
	}
	retry()
	if got := j.apply(t.Context(), addNote); got != Committed {
		t.Fatalf("retry: %s", got)
	}
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	g.search(s.Root, tip, true, guide, boat)
	primarySearch(t, r, "Blue boat", 1)
	g.Check()
	retry()
	if got := j.apply(t.Context(), addNote); got != Committed {
		t.Fatalf("receipt retry: %s", got)
	}
	g.Check()
	if s.baseline.Load().commit != tip {
		t.Fatal("duplicate publication")
	}
	g.Expect(s.Root, 1, "commit\n", "cat-file", "-t", tip)
	second := admittedJob(t, r, "second-add")
	plane := gitDocument{"memories/" + second.id + ".md", strings.Repeat("4", 40), "Green plane\n"}
	g.publication(second, Edit{Action: "add", Text: "Green plane"}, gitDocument{}, plane, newer, "")
	if got := second.apply(t.Context(), `{"action":"add","original":"","text":"Green plane"}`); got != Committed {
		t.Fatalf("subsequent save: %s", got)
	}
	g.search(s.Root, newer, true, guide, boat, plane)
	primarySearch(t, r, "Green plane", 1)
	g.Check()
	retry()
	if got := j.apply(t.Context(), addNote); got != Committed {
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
	g.Tip(s.Root, "main", tip, 1)
	if got := j.apply(t.Context(), addNote); got != Held {
		t.Fatalf("rewound retry: %s", got)
	}
	if got := s.baseline.Load().commit; got != newer {
		t.Fatalf("baseline = %s, want %s", got, newer)
	}
}
