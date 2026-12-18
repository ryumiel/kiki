package memory

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"testing/synctest"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
	"github.com/ryumiel/kiki/kiki-rio/internal/testgit"
)

type gitRequest = testgit.Request

type gitRequests struct {
	t *testing.T
	*testgit.Recorder
}

func newGitRequests(t *testing.T) *gitRequests {
	return &gitRequests{t: t, Recorder: testgit.New(t)}
}

func (g *gitRequests) start(cmd *exec.Cmd) (func() GitResult, error) {
	finish, err := g.Start(cmd)
	if err != nil {
		return nil, err
	}
	return func() GitResult { return GitResult(finish()) }, nil
}

func (g *gitRequests) context() context.Context {
	return context.WithValue(g.t.Context(), GitStartKey{}, GitStart(g.start))
}

func gitDirectory(t *testing.T, src *Source) {
	t.Helper()
	if err := os.MkdirAll(filepath.Join(src.Root, ".git", "objects"), 0700); err != nil {
		t.Fatal(err)
	}
	src.Root = gitCheckoutPath(t, src.Root)
}

// Registration preserves the configured path. Git receives the resolved
// checkout, including when a temporary directory has a symlinked ancestor.
func gitCheckoutPath(t *testing.T, path string) string {
	t.Helper()
	root, err := filepath.EvalSymlinks(path)
	if err != nil {
		t.Fatal(err)
	}
	return root
}

func TestMemoryGitExitStatus(t *testing.T) {
	for _, tc := range []struct {
		name    string
		code    int
		readErr error
		output  string
		want    error
	}{
		{"missing", 2, nil, "", errMissingRef},
		{"failed", 1, nil, "", errMemory},
		{"read failed", 2, io.ErrUnexpectedEOF, "", errMemory},
		{"canceled", 2, nil, "", errMemory},
		{"overflow", 2, io.ErrUnexpectedEOF, "x", errScanLimit},
		{"different command", 2, nil, "", errMemory},
		{"start failed", 0, nil, "", errMemory},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ctx, cancel := context.WithCancel(t.Context())
			defer cancel()
			s := stationFiles(t, "notes", "")
			g := newGitRequests(t)
			s.registry = &Registry{StartGit: g.start}
			flag := "--exists"
			if tc.name == "different command" {
				flag = "--verify"
			}
			r := g.Expect(s.Root, 1, tc.output, "show-ref", flag, "refs/heads/main")
			r.Result.ExitCode = tc.code
			r.Result.ReadErr = tc.readErr
			if tc.name == "start failed" {
				r.StartErr = errors.New("cannot start")
			}
			if tc.name == "canceled" {
				cancel()
			}
			if out, err := s.git(ctx, 0, "show-ref", flag, "refs/heads/main"); err != tc.want || out != nil {
				t.Fatalf("out %q, error %v, want %v", out, err, tc.want)
			}
		})
	}
}

func TestMemoryGitDispatch(t *testing.T) {
	s := stationFiles(t, "notes", "")
	g := newGitRequests(t)
	s.registry = &Registry{StartGit: g.start}
	const ref = "HEAD:refs/heads/main"
	args := []string{"push", "origin", ref}
	dispatch := &memoryPush{start: func(func() error) error { return errMemory }}
	push := func(want error) {
		t.Helper()
		if _, err := s.runMemoryGit(t.Context(), 1024, s.Root, "", nil, nil, dispatch, args...); err != want {
			t.Fatalf("push %v, want %v", err, want)
		}
	}
	push(errMemory) // A rejected grant must never start the command.
	dispatch.start = func(start func() error) error { return start() }
	g.Expect(s.Root, 1, "", args...).Result.ExitCode = 1
	push(errMemory)
	g.Expect(s.Root, 1, "", args...).Result.WaitErr = io.ErrUnexpectedEOF
	push(errMemory)
	index := filepath.Join(t.TempDir(), "index")
	r := g.Expect(s.Root, 1, "blob\n", "hash-object", "-w", "--stdin")
	r.Input, r.Index = "exact body\n", index
	if b, err := s.gitInput(t.Context(), 64, index, []byte(r.Input), "hash-object", "-w", "--stdin"); err != nil || string(b) != "blob\n" {
		t.Fatal(err)
	}
}

func TestMemoryGitRegistration(t *testing.T) {
	p := stationFiles(t, "personal", "")
	p.Kind, p.Permission = "primary", "read_write"
	gitDirectory(t, p)
	g := newGitRequests(t)
	ctx := g.context()
	oid := strings.Repeat("d", 40)
	name := memoryConfig(t)
	raw, err := json.Marshal(p)
	if err != nil {
		t.Fatal(err)
	}
	g.Repository(p.Root, 2)
	g.Expect(p.Root, 2, "", "check-ref-format", "refs/heads/main")
	g.Expect(p.Root, 3, "refs/heads/main "+oid+"\n", "for-each-ref", "--count=1", "--sort=refname", "--format=%(refname) %(objectname)", "refs/heads/main")
	g.Expect(p.Root, 3, "commit\n", "cat-file", "-t", oid)
	if err := sources.Manage(ctx, name, []string{"add", string(raw)}, strings.NewReader(""), io.Discard, Storage{}); err != nil {
		t.Fatal(err)
	}
	reg, err := loadMemory(ctx, name)
	if err != nil {
		t.Fatal(err)
	}
	src := reg.Sources[0]
	if !src.primaryHead(oid) {
		t.Fatal("registered head unavailable")
	}
	g.Check()

	const dest = "https://example.invalid/notes"
	c := syncTransfer{Branch: "main", Repository: src.repositoryKey(dest), Commit: oid}
	g.Origin(src.Root, dest, 1)
	done := g.transfers(src, gitTransfer{Args: []string{"fetch", dest, "refs/heads/main:refs/rio/incoming"}, Incoming: oid})
	out, err := c.transport(ctx, src, dest, 128, "fetch", dest, "refs/heads/main:refs/rio/incoming")
	if err != nil || string(out) != oid+"\n" {
		t.Fatal("missing fetched ref", err)
	}
	done()
}

type gitDocument struct{ path, blob, text string }

func (d gitDocument) entry() string { return "100644 blob " + d.blob + "\t" + d.path + "\x00" }

func (g *gitRequests) document(root, oid string, d gitDocument) {
	g.Expect(root, 1, d.entry(), "ls-tree", "-z", oid, "--", d.path)
	g.Expect(root, 1, d.text, "cat-file", "blob", oid+":"+d.path)
}

// A fresh lookup checks the pin, the store before and after enumeration,
// and the store once more at delivery when the source contributed a hit.
func (g *gitRequests) search(root, oid string, hit bool, docs ...gitDocument) {
	g.Expect(root, 1, "commit\n", "cat-file", "-t", oid)
	g.enumerate(root, oid, hit, docs...)
}

func (g *gitRequests) enumerate(root, oid string, hit bool, docs ...gitDocument) {
	n := 2
	if hit {
		n++
	}
	g.Repository(root, n)
	g.Expect(root, n, "commit\n", "cat-file", "-t", oid)
	var names string
	for _, d := range docs {
		names += d.path + "\x00"
		if d.blob != "" { // A path-only entry must be excluded before any blob read.
			g.document(root, oid, d)
		}
	}
	g.Expect(root, 1, names, "ls-tree", "-r", "-z", "--name-only", oid, "--")
}

func (g *gitRequests) read(root, oid string, d gitDocument) {
	g.Repository(root, 3)
	g.Expect(root, 3, "commit\n", "cat-file", "-t", oid)
	g.document(root, oid, d)
}

// Exercise the real withdrawal marker and replay the committed journal
// entry. InterruptedStage covers actual checkout publication after restart.
func (g *gitRequests) withdrawGuide(src *Source, base, clean string, guide, edited gitDocument) {
	t := g.t
	t.Helper()
	g.withdrawalInput(src.Root, base, guide)
	w, err := src.withdraw(t.Context(), base, guide.path, edited.blob)
	if err != nil || w.Original != guide.blob || !src.adopt(clean) {
		t.Fatal("withdrawal failed", err)
	}
	saveWithdrawal(t, src, w, clean)
	g.Check()
}

func (g *gitRequests) withdrawalInput(root, base string, guide gitDocument) {
	g.Repository(root, 1)
	g.Tip(root, "main", base, 5)
	g.document(root, base, guide)
	g.Expect(root, 1, guide.blob+"\n", "rev-parse", "--verify", base+":"+guide.path)
}

func (g *gitRequests) replayWithdrawal(root, base, clean, tree string) {
	g.Tip(root, "main", clean, 1)
	g.Expect(root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+Digest("forget"), clean)
	g.CheckTree(root, base, clean, tree)
}

func editedGuide() gitDocument {
	return gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\n\n"}
}

func (g *gitRequests) masked(root string, docs ...gitDocument) {
	for _, d := range docs {
		g.Expect(root, 1, d.blob+"\n", "hash-object", "--stdin").Input = d.text
	}
	edited := editedGuide()
	g.Expect(root, 1, edited.text, "cat-file", "blob", edited.blob)
}

// A single explicit save has fixed input and output observations. Rio still
// builds its private index commands, publishes the journal, checks permissions
// and advances the generation. No command updates the contents of a later one.
func (g *gitRequests) publication(j *Job, e Edit, before, after gitDocument, next string, tree string) {
	root, base := j.source.Root, j.base
	merge := g.throughMerge(j, e, before, after, next)
	g.Expect(root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+j.id, next).After = merge
	if before.path != "" {
		g.CheckTree(root, base, next, tree)
		g.Tip(root, "main", next, 2)
	}
}

func (g *gitRequests) throughMerge(j *Job, e Edit, before, after gitDocument, next string) *gitRequest {
	root, base := j.source.Root, j.base
	oldChecks := 7 // admission, three clean checks, publication and two write checks
	if before.path != "" {
		oldChecks += 6 // withdrawal and the last publication guard
		g.document(root, base, before)
		g.Expect(root, 1, before.entry(), "ls-tree", "-z", base, "--", before.path)
		g.Repository(root, 1)
		g.document(root, base, before)
		g.Expect(root, 2, before.blob+"\n", "rev-parse", "--verify", base+":"+before.path)
	} else {
		g.Expect(root, 1, "", "ls-tree", "-z", base, "--", after.path)
	}
	g.Tip(root, "main", base, oldChecks)
	g.Clean(root, 3)
	evidence := Digest(j.id, e.Action, e.Original, e.Text, e.Target, e.Heading)
	if e.Category != "" || e.SyncAfterSave {
		evidence = Digest(evidence, e.Category, strconv.FormatBool(e.SyncAfterSave))
	}
	c := memoryCandidate{Job: j.id, Grant: j.source.writeGrant(), Evidence: evidence, Repository: j.repository, Branch: "main", Base: base, Generation: j.generation, Path: after.path, Blob: after.blob}
	return g.indexCommit(root, c, after, next)
}

// Only explicit saves pin a pending ref. Both paths must publish the
// exact private index in order before advancing the checked-out branch.
func (g *gitRequests) indexCommit(root string, c memoryCandidate, after gitDocument, next string) *gitRequest {
	return g.MergeCandidate(root, next, g.stagedIndex(root, c, after, next))
}

func (g *gitRequests) stagedIndex(root string, c memoryCandidate, after gitDocument, next string) *gitRequest {
	return g.StagedIndex(root, c.Base, c.Job, c.identity(), c.Maintenance, after.path, after.blob, after.text, next)
}

type gitTransfer = testgit.Transfer

func (g *gitRequests) transfers(src *Source, requests ...gitTransfer) func() {
	before, done := g.Transfers(src.Root, src.common, requests...)
	src.registry.StartGit = func(cmd *exec.Cmd) (func() GitResult, error) {
		if err := before(cmd); err != nil {
			return nil, err
		}
		return g.start(cmd)
	}
	return func() { src.registry.StartGit = g.start; done() }
}

func listOrigin(dest, head string) gitTransfer  { return testgit.ListOrigin(dest, head) }
func fetchOrigin(dest, head string) gitTransfer { return testgit.FetchOrigin(dest, head) }

func (g *gitRequests) push(r *Registry, action, dest, pin, local, remote string) {
	g.t.Helper()
	src := r.Sources[0]
	g.Expect(src.Root, 1, "commit\n", "cat-file", "-t", pin)
	done := g.expectPush(src, dest, local, remote)
	requestSync(g.t, r, action, "pushed")
	done()
}

func (g *gitRequests) expectPush(src *Source, dest, local, remote string) func() {
	g.Tip(src.Root, "main", local, 2)
	g.Clean(src.Root, 2)
	g.Origin(src.Root, dest, 3)
	g.Expect(src.Root, 1, "refs/heads/main\n", "symbolic-ref", "--quiet", "HEAD")
	g.Expect(src.Root, 1, "", "merge-base", "--is-ancestor", local, remote).Result.ExitCode = 1
	g.Expect(src.Root, 1, "", "merge-base", "--is-ancestor", remote, local)
	return g.transfers(src, listOrigin(dest, remote), fetchOrigin(dest, remote), gitTransfer{Args: []string{"push", "--no-follow-tags", "--recurse-submodules=no", "--", dest, local + ":refs/heads/main"}})
}

func (g *gitRequests) primary(oid string) *Registry {
	g.t.Helper()
	p := stationFiles(g.t, "personal", "red bench")
	p.Kind, p.Permission = "primary", "read_write"
	gitDirectory(g.t, p)
	g.Bind(p.Root, "main")
	g.Tip(p.Root, "main", oid, 1)
	r, err := loadMemory(g.context(), memoryConfig(g.t, p))
	if err != nil {
		g.t.Fatal(err)
	}
	g.Check()
	return r
}

func (g *gitRequests) fetchOnly(r *Registry, dest, base, head, incoming string) func() {
	s := r.Sources[0]
	g.Expect(s.Root, 1, "commit\n", "cat-file", "-t", base)
	g.Tip(s.Root, "main", base, 1)
	g.Clean(s.Root, 1)
	g.Origin(s.Root, dest, 2)
	return g.transfers(s, listOrigin(dest, head), fetchOrigin(dest, incoming))
}

func (g *gitRequests) fastForward(r *Registry, action, dest, base, head string) {
	g.t.Helper()
	done := g.fetchOnly(r, dest, base, head, head)
	root := r.Sources[0].Root
	g.Expect(root, 1, "", "merge-base", "--is-ancestor", base, head)
	g.Clean(root, 1)
	g.Origin(root, dest, 1)
	g.Tip(root, "main", base, 1)
	g.Expect(root, 1, "refs/heads/main\n", "symbolic-ref", "--quiet", "HEAD")
	g.Expect(root, 1, "", "--work-tree="+root, "-c", "merge.autoStash=false", "-c", "core.hooksPath="+os.DevNull, "-c", "branch.main.mergeOptions=", "merge", "--ff-only", "--no-overwrite-ignore", "--no-edit", "--quiet", head)
	requestSync(g.t, r, action, "pulled")
	done()
	if pin := r.Sources[0].baseline.Load(); pin == nil || pin.commit != head {
		g.t.Fatal("fast-forward did not adopt the fetched tip")
	}
}

func TestExplicitMemorySyncSlowOrigin(t *testing.T) {
	for _, kind := range []string{"timeout", "unreachable"} {
		t.Run(kind, func(t *testing.T) {
			synctest.Test(t, func(t *testing.T) {
				g := newGitRequests(t)
				prior := stationFiles(t, "confirmed", "first")
				gitDirectory(t, prior)
				a, b := stationFiles(t, "slow", "one"), stationFiles(t, "offline", "two")
				gitDirectory(t, a)
				gitDirectory(t, b)
				base := strings.Repeat("a", 40)
				r := g.openSources(memoryConfig(t, prior, a, b), map[string]string{prior.ID: base, a.ID: base, b.ID: base})
				const dest = "https://example.invalid/slow"
				for _, s := range r.Sources {
					g.Tip(s.Root, "main", base, 1)
					g.Clean(s.Root, 1)
				}
				g.Origin(a.Root, dest, 1)
				g.Expect(prior.Root, 1, "", "remote", "get-url", "--all", "origin").Result.ExitCode = 2
				g.Expect(b.Root, 1, "", "remote", "get-url", "--all", "origin").Result.ExitCode = 2
				probe := listOrigin(dest, base)
				if kind == "unreachable" {
					probe.ExitCode = 128
					probe.Output = ""
				}
				done := g.transfers(r.Sources[1], probe)
				start := r.StartGit
				r.StartGit = func(cmd *exec.Cmd) (func() GitResult, error) {
					finish, err := start(cmd)
					if cmd.Args[6] == "ls-remote" && kind == "timeout" {
						time.Sleep(operationTimeout + time.Second)
					}
					return finish, err
				}
				results := r.Sync(t.Context(), "sync", "")
				done()
				if results[prior.ID] != "local_only" || results[a.ID] != "sync_failed" || results[b.ID] != "local_only" {
					t.Fatal(results)
				}
				r.Registry.Retire()
				if got := r.Sync(t.Context(), "pull", a.ID); got[a.ID] != Held {
					t.Fatal(got)
				}
			})
		})
	}
}
