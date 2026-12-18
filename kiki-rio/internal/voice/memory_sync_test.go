package voice

import (
	"bytes"
	"context"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
)

// Record real Git calls by command. Only Git can demonstrate which files
// and refs actually moved with a changed checkout or a real remote.
// Each syncStation adds init x2, add, commit x2, remote, push x2, clone,
// and rev-parse for setup. The tests below also inspect the resulting refs.
func realSyncFixture(t *testing.T, entries ...*memory.Source) *memory.Registry {
	t.Helper()
	counts := map[string]int{}
	t.Cleanup(func() { t.Logf("Rio Git calls: %v", counts) })
	start := memory.GitStart(func(cmd *exec.Cmd) (func() memory.GitResult, error) {
		name := cmd.Args[6]
		if name == "--work-tree="+cmd.Args[5] {
			name = "merge"
		}
		counts[name]++
		var out bytes.Buffer
		cmd.Stdout = &out
		if err := cmd.Start(); err != nil {
			return nil, err
		}
		return func() memory.GitResult {
			err := cmd.Wait()
			return memory.GitResult{Output: out.Bytes(), WaitErr: err, ExitCode: cmd.ProcessState.ExitCode()}
		}, nil
	})
	r, err := loadMemory(context.WithValue(t.Context(), memory.GitStartKey{}, start), memoryConfig(t, entries...))
	if err != nil {
		t.Fatal(err)
	}
	return r
}

// A separate operator checkout publishes a descendant after Rio's checkout.
func syncStation(t *testing.T, id string) (*memory.Source, string, string) {
	t.Helper()
	s := memoryStation(t, id, "original")
	remote, other := t.TempDir(), t.TempDir()
	memoryGit(t, remote, "init", "--bare", "-q", "-b", "main")
	memoryGit(t, s.Root, "remote", "add", "origin", remote)
	memoryGit(t, s.Root, "push", "origin", "main")
	memoryGit(t, other, "clone", "-q", remote, ".")
	memoryWrite(t, filepath.Join(other, "guide.md"), "incoming")
	memoryGit(t, other, "commit", "-qam", "incoming")
	memoryGit(t, other, "push", "origin", "main")
	return s, remote, memoryGit(t, other, "rev-parse", "HEAD")
}

// One station plus commit and three rev-parse calls. This is the only real
// read-only pull followed by an eligible lookup of an unsent local commit.
func TestExplicitMemorySyncRestrictedSecondary(t *testing.T) {
	s, remote, next := syncStation(t, "course")
	s.Activity, s.Permission = "training", "read_only"
	r := realSyncFixture(t, s)
	service := &voiceService{memory: r, operation: &voiceOperation{state: conversation{id: "op"}}}
	service.config.mode = "general"
	turn := service.admitMemory(&inputLease{utterance: 1})
	if turn == nil || turn.lookup != nil || turn.change != nil || !turn.canCall("memory_sync") {
		t.Fatal("expected sync alone")
	}
	create := realtimeCreate{}
	d := create.definition(providerAction{memory: turn, memoryEnabled: true})
	if len(d.Tools) != 1 || d.Tools[0]["name"] != "memory_sync" {
		t.Fatal(d.Tools)
	}
	if got := syncMemory(t.Context(), turn.syncRegistry, `{"action":"pull","source":"course"}`); got["status"] != "pulled" || !turn.verifyReply(t.Context(), got) {
		t.Fatal(got)
	}
	if r.Lookup("") != nil || r.Sources[0].Baseline() != next || memoryGit(t, s.Root, "rev-parse", "HEAD") != next {
		t.Fatal("incorrect pin or expanded lookup")
	}
	memoryWrite(t, filepath.Join(s.Root, "guide.md"), "local")
	memoryGit(t, s.Root, "commit", "-qam", "ahead")
	if got := r.Sync(t.Context(), "sync", s.ID); got[s.ID] != "local_ahead" {
		t.Fatal(got)
	}
	if r.Sources[0].Baseline() != memoryGit(t, s.Root, "rev-parse", "main") {
		t.Fatal("local tip not adopted")
	}
	checkedSearch(t, r.Lookup("training"), "local", 1)
	if memoryGit(t, remote, "rev-parse", "main") != next {
		t.Fatal("read only source pushed")
	}
}

// Two stations per case. A config change (or switch) and three rev-parse
// calls (four for switch) distinguish Git’s actual target from a healthy peer.
func TestExplicitMemorySyncChangedWorktree(t *testing.T) {
	for _, when := range []string{"worktree", "branch"} {
		t.Run(when, func(t *testing.T) {
			a, _, _ := syncStation(t, "moved")
			b, _, next := syncStation(t, "normal")
			b.Kind, b.Permission = "primary", "read_write"
			off := stationFiles(t, "off", "disabled")
			off.Disabled = true
			r := realSyncFixture(t, a, b, off)
			before := memoryGit(t, a.Root, "rev-parse", "HEAD")
			other := t.TempDir()
			original, err := os.ReadFile(filepath.Join(a.Root, "guide.md"))
			if err != nil {
				t.Fatal(err)
			}
			memoryWrite(t, filepath.Join(other, "guide.md"), string(original))
			want := "checkout_blocked"
			if when == "branch" {
				memoryGit(t, a.Root, "switch", "-qc", "other")
				want = "branch_mismatch"
			} else {
				memoryGit(t, a.Root, "config", "core.worktree", other)
			}
			result := syncMemory(t.Context(), r, `{"action":"pull"}`)
			got := result["results"].(map[string]string)
			if when == "branch" && memoryGit(t, a.Root, "rev-parse", "other") != before {
				t.Fatal("advanced another branch")
			}
			if len(got) != 2 || got[a.ID] != want || got[b.ID] != "pulled" {
				t.Fatal(result)
			}
			for _, root := range []string{a.Root, other} {
				if data, err := os.ReadFile(filepath.Join(root, "guide.md")); err != nil || string(data) != string(original) {
					t.Fatalf("changed %s: %v", root, err)
				}
			}
			if memoryGit(t, a.Root, "rev-parse", "main") != before || memoryGit(t, b.Root, "rev-parse", "main") != next {
				t.Fatal("wrong branch moved")
			}
		})
	}
}

// One station plus commit and four rev-parse calls. Observe both refs to
// distinguish send-only and receive-only requests from bidirectional sync.
func TestExplicitMemorySyncWritableSecondary(t *testing.T) {
	s, remote, head := syncStation(t, "shared")
	s.Permission = "read_write"
	r := realSyncFixture(t, s)
	before := r.Sources[0].Baseline()
	check := func(action, want string) {
		t.Helper()
		raw, _ := json.Marshal(object{"action": action, "source": s.ID})
		got := syncMemory(t.Context(), r, string(raw))
		if got["status"] != want || len(got["results"].(map[string]string)) != 1 {
			t.Fatal(action, got)
		}
	}
	check("push", "pull_required")
	if memoryGit(t, s.Root, "rev-parse", "HEAD") != before {
		t.Fatal("push advanced checkout")
	}
	check("sync", "pulled")
	memoryWrite(t, filepath.Join(s.Root, "guide.md"), "edited")
	check("sync", "dirty_checkout")
	memoryGit(t, s.Root, "commit", "-qam", "edit")
	check("pull", "local_ahead")
	if memoryGit(t, remote, "rev-parse", "main") != head {
		t.Fatal("pull pushed")
	}
	check("sync", "pushed")
	if memoryGit(t, remote, "rev-parse", "main") != memoryGit(t, s.Root, "rev-parse", "HEAD") {
		t.Fatal("missing push")
	}
}

func TestExplicitMemorySyncSelection(t *testing.T) {
	g := newGitRequests(t)
	a, b, off := stationFiles(t, "course", "a"), stationFiles(t, "other", "b"), stationFiles(t, "off", "c")
	a.Activity, a.Permission = "training", "read_only"
	off.Disabled = true
	gitDirectory(t, a)
	gitDirectory(t, b)
	base := strings.Repeat("a", 40)
	r := g.openSources(memoryConfig(t, a, b, off), map[string]string{a.ID: base, b.ID: base})
	for _, raw := range []string{`{"action":"pull","source":"unknown"}`, `{"action":"pull","source":null}`, `{"action":"pull","source":""}`} {
		if got := syncMemory(t.Context(), r, raw); got["status"] != memory.Clarify {
			t.Fatal(got)
		}
	}

	if got := r.Sync(t.Context(), "pull", off.ID); len(got) != 0 {
		t.Fatal(got)
	}
	g.Tip(a.Root, "main", base, 1)
	g.Clean(a.Root, 1)
	if got := r.Sync(t.Context(), "push", a.ID); len(got) != 1 || got[a.ID] != "push_denied" {
		t.Fatal(got)
	}
	g.Check()
}
