package voice

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"sync"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

// Each response belongs to one exact request. The test supplies observations,
// never a mutable Git history. An unlisted request (including a write) fails.
type gitRequests struct {
	t       *testing.T
	mu      sync.Mutex
	pending map[string][]*gitRequest
}

type gitRequest struct {
	remaining    int
	result       gitResult
	startErr     error
	input        string
	index        string
	privateIndex *string
	after        *gitRequest
}

func newGitRequests(t *testing.T) *gitRequests {
	g := &gitRequests{t: t, pending: make(map[string][]*gitRequest)}
	t.Cleanup(g.check)
	return g
}

func (g *gitRequests) check() {
	g.t.Helper()
	g.mu.Lock()
	defer g.mu.Unlock()
	for key, queue := range g.pending {
		r := queue[0]
		g.t.Errorf("missing %d Git requests for %q", r.remaining, key)
	}
}

func (g *gitRequests) expect(root string, n int, output string, args ...string) *gitRequest {
	g.t.Helper()
	key := strings.Join(append([]string{"git", "--no-lazy-fetch", "--no-replace-objects", "--literal-pathspecs", "-C", root}, args...), "\x00")
	g.mu.Lock()
	defer g.mu.Unlock()
	if n < 1 {
		g.t.Fatal("invalid expectation", args)
	}
	r := &gitRequest{remaining: n, result: gitResult{output: []byte(output)}}
	g.pending[key] = append(g.pending[key], r)
	return r
}

func (g *gitRequests) start(cmd *exec.Cmd) (func() gitResult, error) {
	g.mu.Lock()
	defer g.mu.Unlock()
	key := strings.Join(cmd.Args, "\x00")
	queue := g.pending[key]
	if len(queue) == 0 {
		g.t.Errorf("unexpected Git request %q", cmd.Args)
		return nil, errMemory
	}
	r := queue[0]
	if r.after != nil && r.after.remaining != 0 {
		g.t.Errorf("out of order Git request %q", cmd.Args)
	}
	r.remaining--
	if r.remaining == 0 {
		if len(queue) == 1 {
			delete(g.pending, key)
		} else {
			g.pending[key] = queue[1:]
		}
	}
	for _, setting := range []string{"GIT_OPTIONAL_LOCKS=0", "GIT_NO_LAZY_FETCH=1", "GIT_TERMINAL_PROMPT=0"} {
		if !slices.Contains(cmd.Env, setting) {
			g.t.Errorf("missing %s", setting)
		}
	}
	if r.privateIndex != nil {
		var index string
		for _, setting := range cmd.Env {
			if name, ok := strings.CutPrefix(setting, "GIT_INDEX_FILE="); ok {
				index = name
			}
		}
		dir := filepath.Dir(index)
		if filepath.Base(index) != "index" || !strings.HasPrefix(filepath.Base(dir), "rio-index-") || filepath.Dir(dir) != filepath.Join(cmd.Args[5], ".git") || *r.privateIndex != "" && *r.privateIndex != index {
			g.t.Error("inconsistent private Git index")
		}
		*r.privateIndex = index
	}
	if r.index != "" && !slices.Contains(cmd.Env, "GIT_INDEX_FILE="+r.index) {
		g.t.Error("wrong private Git index")
	}
	if cmd.Stdin != nil {
		data, err := io.ReadAll(cmd.Stdin)
		if err != nil || string(data) != r.input {
			g.t.Error("wrong Git input")
		}
	} else if r.input != "" {
		g.t.Error("missing Git input")
	}
	return func() gitResult { return r.result }, r.startErr
}

func (g *gitRequests) context() context.Context {
	return context.WithValue(g.t.Context(), gitStartKey{}, gitStart(g.start))
}

func (g *gitRequests) repository(root string, n int) {
	dir := filepath.Join(root, ".git")
	g.expect(root, n, dir+"\n"+dir+"\n", "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir")
	g.expect(root, n, root+"\n", "rev-parse", "--show-toplevel")
}

func (g *gitRequests) branch(root, branch, listing string) {
	g.expect(root, 1, listing, "for-each-ref", "--count=1", "--sort=refname", "--format=%(refname) %(objectname)", "refs/heads/"+branch)
}

func (g *gitRequests) guide(root, oid, text string, n int) {
	g.expect(root, n, "guide.md\x00", "ls-tree", "-r", "-z", "--name-only", oid, "--")
	g.expect(root, n, "100644 blob "+strings.Repeat("b", 40)+"\tguide.md\x00", "ls-tree", "-z", oid, "--", "guide.md")
	g.expect(root, n, text, "cat-file", "blob", oid+":guide.md")
}

func gitDirectory(t *testing.T, src *memorySource) {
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
			s.registry = &memoryRegistry{startGit: g.start}
			flag := "--exists"
			if tc.name == "different command" {
				flag = "--verify"
			}
			r := g.expect(s.Root, 1, tc.output, "show-ref", flag, "refs/heads/main")
			r.result.exitCode = tc.code
			r.result.readErr = tc.readErr
			if tc.name == "start failed" {
				r.startErr = errors.New("cannot start")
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
	s.registry = &memoryRegistry{startGit: g.start}
	const ref = "HEAD:refs/heads/main"
	args := []string{"push", "--porcelain", "origin", ref}
	dispatch := &memoryPush{feedbackRefspec: ref, start: func(func() error) error { return errMemory }}
	push := func(want error) {
		t.Helper()
		if _, err := s.runMemoryGit(t.Context(), 1024, s.Root, "", nil, nil, dispatch, args...); err != want {
			t.Fatalf("push %v, want %v", err, want)
		}
	}
	push(errMemory) // A rejected grant must never start the command.
	dispatch.start = func(start func() error) error { return start() }
	g.expect(s.Root, 1, "!\t"+ref+"\t[remote rejected] (hook failed)\n", args...).result.exitCode = 1
	push(errMemory)
	g.expect(s.Root, 1, "!\tother\t[rejected]\n", args...).result.waitErr = io.ErrUnexpectedEOF
	push(errPushUnknown)
	index := filepath.Join(t.TempDir(), "index")
	r := g.expect(s.Root, 1, "blob\n", "hash-object", "-w", "--stdin")
	r.input, r.index = "exact body\n", index
	if b, err := s.gitInput(t.Context(), 64, index, []byte(r.input), "hash-object", "-w", "--stdin"); err != nil || string(b) != "blob\n" {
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
	g.repository(p.Root, 2)
	g.expect(p.Root, 2, "", "check-ref-format", "refs/heads/main")
	g.expect(p.Root, 3, "refs/heads/main "+oid+"\n", "for-each-ref", "--count=1", "--sort=refname", "--format=%(refname) %(objectname)", "refs/heads/main")
	g.expect(p.Root, 3, "commit\n", "cat-file", "-t", oid)
	if err := sources.Manage(ctx, name, []string{"add", string(raw)}, strings.NewReader(""), io.Discard, SourceStorage{}); err != nil {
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
	g.check()

	const dest = "https://example.invalid/notes"
	c := memoryCandidate{Branch: "main", Repository: src.repositoryKey(dest), Commit: oid}
	g.origin(src.Root, dest, 1)
	done := g.transfers(src, gitTransfer{args: []string{"fetch", dest, "refs/heads/main:refs/rio/incoming"}, incoming: oid})
	out, err := c.transport(ctx, src, dest, 128, "fetch", dest, "refs/heads/main:refs/rio/incoming")
	if err != nil || string(out) != oid+"\n" {
		t.Fatal("missing fetched ref", err)
	}
	done()
}

func (g *gitRequests) bind(root, branch string) {
	g.repository(root, 1)
	g.expect(root, 1, "", "check-ref-format", "refs/heads/"+branch)
}

func (g *gitRequests) tip(root, branch, oid string, n int) {
	ref := "refs/heads/" + branch
	g.expect(root, n, ref+" "+oid+"\n", "for-each-ref", "--count=1", "--sort=refname", "--format=%(refname) %(objectname)", ref)
	g.expect(root, n, "commit\n", "cat-file", "-t", oid)
}

type gitDocument struct{ path, blob, text string }

func (d gitDocument) entry() string { return "100644 blob " + d.blob + "\t" + d.path + "\x00" }

func (g *gitRequests) document(root, oid string, d gitDocument) {
	g.expect(root, 1, d.entry(), "ls-tree", "-z", oid, "--", d.path)
	g.expect(root, 1, d.text, "cat-file", "blob", oid+":"+d.path)
}

// A fresh lookup checks the pin, the store before and after enumeration,
// and the store once more at delivery when the source contributed a hit.
func (g *gitRequests) search(root, oid string, hit bool, docs ...gitDocument) {
	g.expect(root, 1, "commit\n", "cat-file", "-t", oid)
	g.enumerate(root, oid, hit, docs...)
}

func (g *gitRequests) enumerate(root, oid string, hit bool, docs ...gitDocument) {
	n := 2
	if hit {
		n++
	}
	g.repository(root, n)
	g.expect(root, n, "commit\n", "cat-file", "-t", oid)
	var names string
	for _, d := range docs {
		names += d.path + "\x00"
		if d.blob != "" { // A path-only entry must be excluded before any blob read.
			g.document(root, oid, d)
		}
	}
	g.expect(root, 1, names, "ls-tree", "-r", "-z", "--name-only", oid, "--")
}

func (g *gitRequests) read(root, oid string, d gitDocument) {
	g.repository(root, 3)
	g.expect(root, 3, "commit\n", "cat-file", "-t", oid)
	g.document(root, oid, d)
}

// Exercise the real withdrawal marker and replay the committed journal
// entry. InterruptedStage covers actual checkout publication after restart.
func (g *gitRequests) withdrawGuide(src *memorySource, base, clean string, guide, edited gitDocument) {
	t := g.t
	t.Helper()
	g.withdrawalInput(src.Root, base, guide)
	w, err := src.withdraw(t.Context(), base, guide.path, edited.blob)
	if err != nil || w.Original != guide.blob || !src.adopt(clean) {
		t.Fatal("withdrawal failed", err)
	}
	saveWithdrawal(t, src, w, clean)
	g.check()
}

func (g *gitRequests) withdrawalInput(root, base string, guide gitDocument) {
	g.repository(root, 1)
	g.tip(root, "main", base, 5)
	g.document(root, base, guide)
	g.expect(root, 1, guide.blob+"\n", "rev-parse", "--verify", base+":"+guide.path)
}

func (g *gitRequests) replayWithdrawal(root, base, clean, tree string) {
	g.tip(root, "main", clean, 1)
	g.expect(root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+memoryDigest("forget"), clean)
	g.checkTree(root, base, clean, tree)
}

func (g *gitRequests) checkTree(root, base, clean, tree string) {
	g.tip(root, "main", clean, 1)
	g.expect(root, 1, "", "merge-base", "--is-ancestor", base, clean)
	g.expect(root, 1, tree, "ls-tree", "-rz", clean)
}

func editedGuide() gitDocument {
	return gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\n\n"}
}

func (g *gitRequests) masked(root string, docs ...gitDocument) {
	for _, d := range docs {
		g.expect(root, 1, d.blob+"\n", "hash-object", "--stdin").input = d.text
	}
	edited := editedGuide()
	g.expect(root, 1, edited.text, "cat-file", "blob", edited.blob)
}

// A single explicit save has fixed input and output observations. Rio still
// builds its private index commands, publishes the journal, checks permissions
// and advances the generation. No command updates the contents of a later one.
func (g *gitRequests) publication(j *memoryJob, e memoryEdit, before, after gitDocument, next string, tree string) {
	root, base := j.source.Root, j.base
	merge := g.throughMerge(j, e, before, after, next)
	g.expect(root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+j.id, next).after = merge
	if before.path != "" {
		g.checkTree(root, base, next, tree)
		g.tip(root, "main", next, 2)
	}
}

func (g *gitRequests) throughMerge(j *memoryJob, e memoryEdit, before, after gitDocument, next string) *gitRequest {
	root, base := j.source.Root, j.base
	oldChecks := 7 // admission, three clean checks, publication and two write checks
	if before.path != "" {
		oldChecks += 6 // withdrawal and the last publication guard
		g.document(root, base, before)
		g.expect(root, 1, before.entry(), "ls-tree", "-z", base, "--", before.path)
		g.repository(root, 1)
		g.document(root, base, before)
		g.expect(root, 2, before.blob+"\n", "rev-parse", "--verify", base+":"+before.path)
	} else {
		g.expect(root, 1, "", "ls-tree", "-z", base, "--", after.path)
	}
	g.tip(root, "main", base, oldChecks)
	g.clean(root, 3)
	evidence := memoryDigest(j.id, e.Action, e.Original, e.Text, e.Target, e.Heading)
	if e.Category != "" || e.SyncAfterSave {
		evidence = memoryDigest(evidence, e.Category, strconv.FormatBool(e.SyncAfterSave))
	}
	c := memoryCandidate{Job: j.id, Grant: j.source.writeGrant(), Evidence: evidence, Repository: j.repository, Branch: "main", Base: base, Generation: j.generation, Path: after.path, Blob: after.blob}
	return g.indexCommit(root, c, after, next)
}

// Only explicit saves pin a pending ref. Both paths must publish the
// exact private index in order before advancing the checked-out branch.
func (g *gitRequests) indexCommit(root string, c memoryCandidate, after gitDocument, next string) *gitRequest {
	return g.mergeCandidate(root, next, g.stagedIndex(root, c, after, next))
}

func (g *gitRequests) mergeCandidate(root, next string, prior *gitRequest) *gitRequest {
	merge := g.expect(root, 1, "", "-c", "merge.autoStash=false", "-c", "core.hooksPath="+os.DevNull, "-c", "branch.main.mergeOptions=", "merge", "--ff-only", "--no-overwrite-ignore", "--no-edit", "--quiet", next)
	merge.after = prior
	g.tip(root, "main", next, 1)
	return merge
}

func (g *gitRequests) stagedIndex(root string, c memoryCandidate, after gitDocument, next string) *gitRequest {
	base := c.Base
	treeOID := "9" + next[1:]
	var index string
	var prior *gitRequest
	ordered := func(output string, args ...string) *gitRequest {
		r := g.expect(root, 1, output, args...)
		r.after, prior = prior, r
		return r
	}
	indexRequest := func(output string, args ...string) *gitRequest {
		r := ordered(output, args...)
		r.privateIndex = &index
		return r
	}
	if base != "" {
		indexRequest("", "read-tree", base)
	}
	if after.blob == "" {
		indexRequest("", "update-index", "--force-remove", "--", after.path)
	} else {
		indexRequest(after.blob+"\n", "hash-object", "-w", "--stdin").input = after.text
		indexRequest("", "update-index", "--add", "--cacheinfo", "100644", after.blob, after.path)
	}
	indexRequest(treeOID+"\n", "write-tree")
	commit := []string{"-c", "user.name=Rio", "-c", "user.email=rio@localhost", "-c", "commit.gpgSign=false", "commit-tree", treeOID, "-m", "Rio memory " + c.identity()}
	if base != "" {
		commit = append(commit, "-p", base)
	}
	indexRequest(next+"\n", commit...)
	ref := "refs/rio/pending/" + c.Job
	if !c.Maintenance {
		ordered("", "update-ref", "--no-deref", ref, next, "")
	}
	return prior
}

// Each transport command must use its own isolated directory and the
// registered object store. Only the directory suffix is generated at runtime.
type gitTransfer struct {
	args     []string
	output   string
	incoming string
	exitCode int
}

func (g *gitRequests) transfers(src *memorySource, requests ...gitTransfer) func() {
	g.t.Helper()
	var dir string
	var active gitTransfer
	var dirs []string
	src.registry.startGit = func(cmd *exec.Cmd) (func() gitResult, error) {
		if len(cmd.Args) > 6 {
			switch cmd.Args[6] {
			case "init":
				if len(requests) == 0 || dir != "" {
					g.t.Error("unexpected transport setup")
					return nil, errMemory
				}
				dir = cmd.Args[5]
				if filepath.Dir(dir) != src.common || !strings.HasPrefix(filepath.Base(dir), "rio-transport-") || slices.Contains(dirs, dir) {
					g.t.Error("transport not isolated")
					return nil, errMemory
				}
				dirs = append(dirs, dir)
				active, requests = requests[0], requests[1:]
				g.expect(dir, 1, "", "init", "--quiet", "--bare", "--template=", "--object-format=sha1")
				if active.args == nil {
					// The last dispatch is canceled after init and before process start.
					dir = ""
				} else {
					g.expect(src.Root, 1, active.output, active.args...).result.exitCode = active.exitCode
				}
			case "ls-remote", "fetch", "push":
				if dir == "" || !slices.Contains(cmd.Env, "GIT_DIR="+dir) || !slices.Contains(cmd.Env, "GIT_OBJECT_DIRECTORY="+filepath.Join(src.common, "objects")) || !slices.Contains(cmd.Env, "GIT_CONFIG_NOSYSTEM=1") || !slices.Contains(cmd.Env, "GIT_CONFIG_GLOBAL="+filepath.Join(dir, "empty-config")) {
					g.t.Error("wrong transport environment")
					return nil, errMemory
				}
				if slices.Contains(active.args, "--porcelain") && !slices.Contains(cmd.Env, "LC_ALL=C") {
					g.t.Error("feedback receipt requires stable push output")
					return nil, errMemory
				}
				if active.incoming != "" {
					g.expect(dir, 1, active.incoming+"\n", "show-ref", "--verify", "--hash", "refs/rio/incoming")
				}
				dir = ""
			}
		}
		return g.start(cmd)
	}
	return func() {
		g.t.Helper()
		src.registry.startGit = g.start
		if len(requests) != 0 || dir != "" {
			g.t.Fatal("missing transport request")
		}
		for _, path := range dirs {
			if _, err := os.Stat(path); !os.IsNotExist(err) {
				g.t.Fatal("transport directory survived")
			}
		}
		g.check()
	}
}

func (g *gitRequests) origin(root, dest string, n int) {
	g.expect(root, n, dest+"\n", "remote", "get-url", "--all", "origin")
	g.expect(root, n, dest+"\n", "remote", "get-url", "--push", "--all", "origin")
}

func (g *gitRequests) clean(root string, n int) {
	g.expect(root, n, "refs/heads/main\n", "symbolic-ref", "--quiet", "HEAD")
	g.expect(root, n, "", "status", "--porcelain=v1", "--untracked-files=normal", "--ignore-submodules=none")
}

func listOrigin(dest, head string) gitTransfer {
	return gitTransfer{args: []string{"ls-remote", "--refs", "--", dest, "refs/heads/main"}, output: head + "\trefs/heads/main\n"}
}

func fetchOrigin(dest, head string) gitTransfer {
	return gitTransfer{args: []string{"fetch", "--no-write-fetch-head", "--no-tags", "--no-recurse-submodules", "--refmap=", "--", dest, "refs/heads/main:refs/rio/incoming"}, incoming: head}
}

func (g *gitRequests) push(r *memoryRegistry, action, dest, pin, local, remote string) {
	g.t.Helper()
	src := r.Sources[0]
	g.expect(src.Root, 1, "commit\n", "cat-file", "-t", pin)
	done := g.expectPush(src, dest, local, remote)
	requestSync(g.t, r, action, "pushed")
	done()
}

func (g *gitRequests) expectPush(src *memorySource, dest, local, remote string) func() {
	g.tip(src.Root, "main", local, 9)
	g.clean(src.Root, 4)
	g.origin(src.Root, dest, 6)
	g.expect(src.Root, 1, "", "merge-base", "--is-ancestor", local, remote).result.exitCode = 1
	g.expect(src.Root, 1, "", "merge-base", "--is-ancestor", remote, local)
	return g.transfers(src, listOrigin(dest, remote), fetchOrigin(dest, remote), gitTransfer{args: []string{"push", "--no-follow-tags", "--recurse-submodules=no", "--", dest, local + ":refs/heads/main"}})
}

func (g *gitRequests) primary(oid string) *memoryRegistry {
	g.t.Helper()
	p := stationFiles(g.t, "personal", "red bench")
	p.Kind, p.Permission = "primary", "read_write"
	gitDirectory(g.t, p)
	g.bind(p.Root, "main")
	g.tip(p.Root, "main", oid, 1)
	r, err := loadMemory(g.context(), memoryConfig(g.t, p))
	if err != nil {
		g.t.Fatal(err)
	}
	g.check()
	return r
}

func (g *gitRequests) fetchOnly(r *memoryRegistry, dest, base, head, incoming string) func() {
	s := r.Sources[0]
	g.expect(s.Root, 1, "commit\n", "cat-file", "-t", base)
	g.tip(s.Root, "main", base, 2)
	g.clean(s.Root, 1)
	g.origin(s.Root, dest, 3)
	return g.transfers(s, listOrigin(dest, head), fetchOrigin(dest, incoming))
}

func (g *gitRequests) fastForward(r *memoryRegistry, action, dest, base, head string) {
	g.t.Helper()
	done := g.fetchOnly(r, dest, base, head, head)
	root := r.Sources[0].Root
	g.expect(root, 1, "", "merge-base", "--is-ancestor", base, head)
	g.clean(root, 2)
	g.origin(root, dest, 2)
	g.tip(root, "main", base, 3)
	g.expect(root, 1, "", "-c", "merge.autoStash=false", "-c", "core.hooksPath="+os.DevNull, "-c", "branch.main.mergeOptions=", "merge", "--ff-only", "--no-overwrite-ignore", "--no-edit", "--quiet", head)
	g.tip(root, "main", head, 2)
	requestSync(g.t, r, action, "pulled")
	done()
	if pin := r.Sources[0].baseline.Load(); pin == nil || pin.commit != head {
		g.t.Fatal("fast-forward did not adopt the fetched tip")
	}
}
