package voice

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
)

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

func TestExplicitMemorySyncRestrictedSecondary(t *testing.T) {
	s, remote, next := syncStation(t, "course")
	s.Activity, s.Permission = "training", "read_only"
	r := memoryFixture(t, s)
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
	for _, raw := range []string{`{"action":"pull","source":"unknown"}`, `{"action":"pull","source":null}`, `{"action":"pull","source":""}`} {
		if got := syncMemory(t.Context(), r, raw); got["status"] != memory.Clarify {
			t.Fatal(got)
		}
	}
	if got := syncMemory(t.Context(), turn.syncRegistry, `{"action":"pull","source":"course"}`); got["status"] != "pulled" || !turn.verifyReply(t.Context(), got) {
		t.Fatal(got)
	}
	if r.Lookup("") != nil || r.Sources[0].Baseline() != next || memoryGit(t, s.Root, "rev-parse", "HEAD") != next {
		t.Fatal("incorrect pin or expanded lookup")
	}
	memoryWrite(t, filepath.Join(s.Root, "guide.md"), "local")
	memoryGit(t, s.Root, "commit", "-qam", "ahead")
	for action, want := range map[string]string{"sync": "local_ahead", "push": "push_denied", "pull": "local_ahead"} {
		if got := r.Sync(t.Context(), action, s.ID); got[s.ID] != want {
			t.Fatal(action, got)
		}
	}
	if r.Sources[0].Baseline() != memoryGit(t, s.Root, "rev-parse", "main") {
		t.Fatal("local tip not adopted")
	}
	checkedSearch(t, r.Lookup("training"), "local", 1)
	if memoryGit(t, remote, "rev-parse", "main") != next {
		t.Fatal("read only source pushed")
	}
}

func TestExplicitMemorySyncChangedWorktree(t *testing.T) {
	for _, when := range []string{"before", "during"} {
		t.Run(when, func(t *testing.T) {
			a, _, _ := syncStation(t, "moved")
			b, _, next := syncStation(t, "normal")
			b.Kind, b.Permission = "primary", "read_write"
			off := stationFiles(t, "off", "disabled")
			off.Disabled = true
			r := memoryFixture(t, a, b, off)
			before := memoryGit(t, a.Root, "rev-parse", "HEAD")
			other := t.TempDir()
			original, err := os.ReadFile(filepath.Join(a.Root, "guide.md"))
			if err != nil {
				t.Fatal(err)
			}
			memoryWrite(t, filepath.Join(other, "guide.md"), string(original))
			changed := false
			change := func() { memoryGit(t, a.Root, "config", "core.worktree", other); changed = true }
			if when == "before" {
				change()
			} else {
				// Complete an ordinary configuration change after the in-lock status check,
				// while Git is resolving the origin before the final fast-forward.
				checks := 0
				r.StartGit = func(cmd *exec.Cmd) (func() memory.GitResult, error) {
					if cmd.Args[5] == r.Sources[0].Root {
						if slices.Contains(cmd.Args, "--show-toplevel") {
							checks++
						}
						if checks >= 2 && !changed && slices.Contains(cmd.Args, "get-url") {
							change()
						}
					}
					return func() memory.GitResult {
						out, err := cmd.Output()
						return memory.GitResult{Output: out, WaitErr: err, ExitCode: cmd.ProcessState.ExitCode()}
					}, nil
				}
			}
			result := syncMemory(t.Context(), r, `{"action":"pull"}`)
			got := result["results"].(map[string]string)
			if !changed || len(got) != 2 || got[a.ID] != "checkout_blocked" || got[b.ID] != "pulled" {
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

func TestExplicitMemorySyncWritableSecondary(t *testing.T) {
	s, remote, head := syncStation(t, "shared")
	s.Permission = "read_write"
	local := memoryStation(t, "local", "offline")
	r := memoryFixture(t, s, local)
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
	memoryGit(t, s.Root, "remote", "set-url", "origin", filepath.Join(t.TempDir(), "missing"))
	got := r.Sync(t.Context(), "sync", "")
	if got[s.ID] != "sync_failed" || got[local.ID] != "local_only" {
		t.Fatal(got)
	}
	r.Registry.Retire()
	if got := r.Sync(t.Context(), "pull", s.ID); got[s.ID] != memory.Held {
		t.Fatal(got)
	}
}
