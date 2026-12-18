package voice

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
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

func (g *gitRequests) start(cmd *exec.Cmd) (func() memory.GitResult, error) {
	finish, err := g.Start(cmd)
	if err != nil {
		return nil, err
	}
	return func() memory.GitResult { return memory.GitResult(finish()) }, nil
}

func (g *gitRequests) context() context.Context {
	return context.WithValue(g.t.Context(), memory.GitStartKey{}, memory.GitStart(g.start))
}

func gitDirectory(t *testing.T, src *memory.Source) {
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

func (g *gitRequests) withdrawalInput(root, base string, guide gitDocument) {
	g.Repository(root, 1)
	g.Tip(root, "main", base, 5)
	g.document(root, base, guide)
	g.Expect(root, 1, guide.blob+"\n", "rev-parse", "--verify", base+":"+guide.path)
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
func (g *gitRequests) publication(j *memory.Job, e memory.Edit, before, after gitDocument, next string, tree string) {
	root, base := j.Source().Root, j.Base()
	merge := g.throughMerge(j, e, before, after, next)
	g.Expect(root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+j.ID(), next).After = merge
	if before.path != "" {
		g.CheckTree(root, base, next, tree)
		g.Tip(root, "main", next, 2)
	}
}

func (g *gitRequests) throughMerge(j *memory.Job, e memory.Edit, before, after gitDocument, next string) *gitRequest {
	root, base := j.Source().Root, j.Base()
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
	evidence := memory.Digest(j.ID(), e.Action, e.Original, e.Text, e.Target, e.Heading)
	if e.Category != "" || e.SyncAfterSave {
		evidence = memory.Digest(evidence, e.Category, strconv.FormatBool(e.SyncAfterSave))
	}
	c := expectedCommit{Job: j.ID(), Grant: j.Source().WriteGrant(), Evidence: evidence, Repository: j.Repository(), Branch: "main", Base: base, Generation: j.Generation(), Path: after.path, Blob: after.blob}
	return g.indexCommit(root, c, after, next)
}

// Only explicit saves pin a pending ref. Both paths must publish the
// exact private index in order before advancing the checked-out branch.
func (g *gitRequests) indexCommit(root string, c expectedCommit, after gitDocument, next string) *gitRequest {
	return g.MergeCandidate(root, next, g.stagedIndex(root, c, after, next))
}

func (g *gitRequests) stagedIndex(root string, c expectedCommit, after gitDocument, next string) *gitRequest {
	return g.StagedIndex(root, c.Base, c.Job, c.identity(), c.Maintenance, after.path, after.blob, after.text, next)
}

type gitTransfer = testgit.Transfer

func (g *gitRequests) transfers(src *memory.Source, requests ...gitTransfer) func() {
	before, done := g.Transfers(src.Root, src.Common(), requests...)
	src.Registry().StartGit = func(cmd *exec.Cmd) (func() memory.GitResult, error) {
		if err := before(cmd); err != nil {
			return nil, err
		}
		return g.start(cmd)
	}
	return func() { src.Registry().StartGit = g.start; done() }
}

func listOrigin(dest, head string) gitTransfer  { return testgit.ListOrigin(dest, head) }
func fetchOrigin(dest, head string) gitTransfer { return testgit.FetchOrigin(dest, head) }

func (g *gitRequests) push(r *memory.Registry, action, dest, pin, local, remote string) {
	g.t.Helper()
	src := r.Sources[0]
	g.Expect(src.Root, 1, "commit\n", "cat-file", "-t", pin)
	done := g.expectPush(src, dest, local, remote)
	requestSync(g.t, r, action, "pushed")
	done()
}

func (g *gitRequests) expectPush(src *memory.Source, dest, local, remote string) func() {
	g.Tip(src.Root, "main", local, 2)
	g.Clean(src.Root, 2)
	g.Origin(src.Root, dest, 3)
	g.Expect(src.Root, 1, "refs/heads/main\n", "symbolic-ref", "--quiet", "HEAD")
	g.Expect(src.Root, 1, "", "merge-base", "--is-ancestor", local, remote).Result.ExitCode = 1
	g.Expect(src.Root, 1, "", "merge-base", "--is-ancestor", remote, local)
	return g.transfers(src, listOrigin(dest, remote), fetchOrigin(dest, remote), gitTransfer{Args: []string{"push", "--no-follow-tags", "--recurse-submodules=no", "--", dest, local + ":refs/heads/main"}})
}

func (g *gitRequests) primary(oid string) *memory.Registry {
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
