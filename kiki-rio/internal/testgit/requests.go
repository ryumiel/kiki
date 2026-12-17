// Package testgit records exact command expectations shared by integration
// tests. It never creates Git history or supplies an unlisted response.
package testgit

import (
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

type Result struct {
	Output   []byte
	ReadErr  error
	WaitErr  error
	ExitCode int
}

// Each response belongs to one exact request. The test supplies observations,
// never a mutable Git history. An unlisted request (including a write) fails.
type Recorder struct {
	t       *testing.T
	mu      sync.Mutex
	pending map[string][]*Request
}

type Request struct {
	remaining    int
	Result       Result
	StartErr     error
	Input        string
	Index        string
	PrivateIndex *string
	After        *Request
}

func New(t *testing.T) *Recorder {
	g := &Recorder{t: t, pending: make(map[string][]*Request)}
	t.Cleanup(g.Check)
	return g
}

func (g *Recorder) Check() {
	g.t.Helper()
	g.mu.Lock()
	defer g.mu.Unlock()
	for key, queue := range g.pending {
		r := queue[0]
		g.t.Errorf("missing %d Git requests for %q", r.remaining, key)
	}
}

func (g *Recorder) Expect(root string, n int, output string, args ...string) *Request {
	g.t.Helper()
	key := strings.Join(append([]string{"git", "--no-lazy-fetch", "--no-replace-objects", "--literal-pathspecs", "-C", root}, args...), "\x00")
	g.mu.Lock()
	defer g.mu.Unlock()
	if n < 1 {
		g.t.Fatal("invalid expectation", args)
	}
	r := &Request{remaining: n, Result: Result{Output: []byte(output)}}
	g.pending[key] = append(g.pending[key], r)
	return r
}

func (g *Recorder) Start(cmd *exec.Cmd) (func() Result, error) {
	g.mu.Lock()
	defer g.mu.Unlock()
	key := strings.Join(cmd.Args, "\x00")
	queue := g.pending[key]
	if len(queue) == 0 {
		g.t.Errorf("unexpected Git request %q", cmd.Args)
		return nil, sources.ErrInvalid
	}
	r := queue[0]
	if r.After != nil && r.After.remaining != 0 {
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
	if r.PrivateIndex != nil {
		var index string
		for _, setting := range cmd.Env {
			if name, ok := strings.CutPrefix(setting, "GIT_INDEX_FILE="); ok {
				index = name
			}
		}
		dir := filepath.Dir(index)
		if filepath.Base(index) != "index" || !strings.HasPrefix(filepath.Base(dir), "rio-index-") || filepath.Dir(dir) != filepath.Join(cmd.Args[5], ".git") || *r.PrivateIndex != "" && *r.PrivateIndex != index {
			g.t.Error("inconsistent private Git index")
		}
		*r.PrivateIndex = index
	}
	if r.Index != "" && !slices.Contains(cmd.Env, "GIT_INDEX_FILE="+r.Index) {
		g.t.Error("wrong private Git index")
	}
	if cmd.Stdin != nil {
		data, err := io.ReadAll(cmd.Stdin)
		if err != nil || string(data) != r.Input {
			g.t.Error("wrong Git input")
		}
	} else if r.Input != "" {
		g.t.Error("missing Git input")
	}
	return func() Result { return r.Result }, r.StartErr
}

func (g *Recorder) Repository(root string, n int) {
	dir := filepath.Join(root, ".git")
	g.Expect(root, n, dir+"\n"+dir+"\n", "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir")
	g.Expect(root, n, root+"\n", "rev-parse", "--show-toplevel")
}

func (g *Recorder) Branch(root, branch, listing string) {
	g.Expect(root, 1, listing, "for-each-ref", "--count=1", "--sort=refname", "--format=%(refname) %(objectname)", "refs/heads/"+branch)
}

func (g *Recorder) Guide(root, oid, text string, n int) {
	g.Expect(root, n, "guide.md\x00", "ls-tree", "-r", "-z", "--name-only", oid, "--")
	g.Expect(root, n, "100644 blob "+strings.Repeat("b", 40)+"\tguide.md\x00", "ls-tree", "-z", oid, "--", "guide.md")
	g.Expect(root, n, text, "cat-file", "blob", oid+":guide.md")
}

func (g *Recorder) Bind(root, branch string) {
	g.Repository(root, 1)
	g.Expect(root, 1, "", "check-ref-format", "refs/heads/"+branch)
}

func (g *Recorder) Tip(root, branch, oid string, n int) {
	ref := "refs/heads/" + branch
	g.Expect(root, n, ref+" "+oid+"\n", "for-each-ref", "--count=1", "--sort=refname", "--format=%(refname) %(objectname)", ref)
	g.Expect(root, n, "commit\n", "cat-file", "-t", oid)
}

func (g *Recorder) Origin(root, dest string, n int) {
	g.Expect(root, n, dest+"\n", "remote", "get-url", "--all", "origin")
	g.Expect(root, n, dest+"\n", "remote", "get-url", "--push", "--all", "origin")
}

func (g *Recorder) Clean(root string, n int) {
	g.Expect(root, n, "refs/heads/main\n", "symbolic-ref", "--quiet", "HEAD")
	g.Expect(root, n, "", "status", "--porcelain=v1", "--untracked-files=normal", "--ignore-submodules=none")
}

func (g *Recorder) CheckTree(root, base, clean, tree string) {
	g.Tip(root, "main", clean, 1)
	g.Expect(root, 1, "", "merge-base", "--is-ancestor", base, clean)
	g.Expect(root, 1, tree, "ls-tree", "-rz", clean)
}

func (g *Recorder) MergeCandidate(root, next string, prior *Request) *Request {
	merge := g.Expect(root, 1, "", "-c", "merge.autoStash=false", "-c", "core.hooksPath="+os.DevNull, "-c", "branch.main.mergeOptions=", "merge", "--ff-only", "--no-overwrite-ignore", "--no-edit", "--quiet", next)
	merge.After = prior
	g.Tip(root, "main", next, 1)
	return merge
}

func (g *Recorder) StagedIndex(root string, base, job, identity string, maintenance bool, path, blob, text string, next string) *Request {

	treeOID := "9" + next[1:]
	var index string
	var prior *Request
	ordered := func(output string, args ...string) *Request {
		r := g.Expect(root, 1, output, args...)
		r.After, prior = prior, r
		return r
	}
	indexRequest := func(output string, args ...string) *Request {
		r := ordered(output, args...)
		r.PrivateIndex = &index
		return r
	}
	if base != "" {
		indexRequest("", "read-tree", base)
	}
	if blob == "" {
		indexRequest("", "update-index", "--force-remove", "--", path)
	} else {
		indexRequest(blob+"\n", "hash-object", "-w", "--stdin").Input = text
		indexRequest("", "update-index", "--add", "--cacheinfo", "100644", blob, path)
	}
	indexRequest(treeOID+"\n", "write-tree")
	commit := []string{"-c", "user.name=Rio", "-c", "user.email=rio@localhost", "-c", "commit.gpgSign=false", "commit-tree", treeOID, "-m", "Rio memory " + identity}
	if base != "" {
		commit = append(commit, "-p", base)
	}
	indexRequest(next+"\n", commit...)
	ref := "refs/rio/pending/" + job
	if !maintenance {
		ordered("", "update-ref", "--no-deref", ref, next, "")
	}
	return prior
}

// Each transport command must use its own isolated directory and the
// registered object store. Only the directory suffix is generated at runtime.
type Transfer struct {
	Args     []string
	Output   string
	Incoming string
	ExitCode int
}

func (g *Recorder) Transfers(root, common string, requests ...Transfer) (func(*exec.Cmd) error, func()) {
	g.t.Helper()
	var dir string
	var active Transfer
	var dirs []string
	before := func(cmd *exec.Cmd) error {
		if len(cmd.Args) > 6 {
			switch cmd.Args[6] {
			case "init":
				if len(requests) == 0 || dir != "" {
					g.t.Error("unexpected transport setup")
					return sources.ErrInvalid
				}
				dir = cmd.Args[5]
				if filepath.Dir(dir) != common || !strings.HasPrefix(filepath.Base(dir), "rio-transport-") || slices.Contains(dirs, dir) {
					g.t.Error("transport not isolated")
					return sources.ErrInvalid
				}
				dirs = append(dirs, dir)
				active, requests = requests[0], requests[1:]
				g.Expect(dir, 1, "", "init", "--quiet", "--bare", "--template=", "--object-format=sha1")
				if active.Args == nil {
					// The last dispatch is canceled after init and before process start.
					dir = ""
				} else {
					g.Expect(root, 1, active.Output, active.Args...).Result.ExitCode = active.ExitCode
				}
			case "ls-remote", "fetch", "push":
				if dir == "" || !slices.Contains(cmd.Env, "GIT_DIR="+dir) || !slices.Contains(cmd.Env, "GIT_OBJECT_DIRECTORY="+filepath.Join(common, "objects")) || !slices.Contains(cmd.Env, "GIT_CONFIG_NOSYSTEM=1") || !slices.Contains(cmd.Env, "GIT_CONFIG_GLOBAL="+filepath.Join(dir, "empty-config")) {
					g.t.Error("wrong transport environment")
					return sources.ErrInvalid
				}
				if slices.Contains(active.Args, "--porcelain") && !slices.Contains(cmd.Env, "LC_ALL=C") {
					g.t.Error("feedback receipt requires stable push output")
					return sources.ErrInvalid
				}
				if active.Incoming != "" {
					g.Expect(dir, 1, active.Incoming+"\n", "show-ref", "--verify", "--hash", "refs/rio/incoming")
				}
				dir = ""
			}
		}
		return nil
	}
	return before, func() {
		g.t.Helper()
		if len(requests) != 0 || dir != "" {
			g.t.Fatal("missing transport request")
		}
		for _, path := range dirs {
			if _, err := os.Stat(path); !os.IsNotExist(err) {
				g.t.Fatal("transport directory survived")
			}
		}
		g.Check()
	}
}

func ListOrigin(dest, head string) Transfer {
	return Transfer{Args: []string{"ls-remote", "--refs", "--", dest, "refs/heads/main"}, Output: head + "\trefs/heads/main\n"}
}

func FetchOrigin(dest, head string) Transfer {
	return Transfer{Args: []string{"fetch", "--no-write-fetch-head", "--no-tags", "--no-recurse-submodules", "--refmap=", "--", dest, "refs/heads/main:refs/rio/incoming"}, Incoming: head}
}
