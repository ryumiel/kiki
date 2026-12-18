package memory

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"testing/synctest"
	"time"
)

func TestMemoryStartupReadOnlyFastForward(t *testing.T) {
	parallelGitTest(t)
	s, origin := changeRepositories(t)
	s.Kind, s.Permission = "git", "read_only"
	other := t.TempDir()
	memoryGit(t, other, "clone", origin, ".")
	memoryWrite(t, filepath.Join(other, "guide.md"), "external update")
	memoryGit(t, other, "commit", "-am", "external")
	memoryGit(t, other, "push", "origin", "main")
	want := memoryGit(t, other, "rev-parse", "HEAD")
	name := memoryConfig(t, s)
	// A repository can be retargeted between registration and transfer.
	// Neither directory is eligible for an update while the roots differ.
	local, err := openLocal(t.Context(), name, fixturePolicy)
	if err != nil {
		t.Fatal(err)
	}
	before := local.Sources[0].Baseline()
	original, err := os.ReadFile(filepath.Join(s.Root, "guide.md"))
	if err != nil {
		t.Fatal(err)
	}
	redirect := t.TempDir()
	memoryWrite(t, filepath.Join(redirect, "guide.md"), string(original))
	memoryGit(t, s.Root, "config", "core.worktree", redirect)
	if got := local.checkRemotes(t.Context(), (*Source).syncRegistration); got[s.ID] != "checkout_blocked" || local.Sources[0].Baseline() != before {
		t.Fatal("accepted a different worktree", got)
	}
	for _, root := range []string{s.Root, redirect} {
		if data, err := os.ReadFile(filepath.Join(root, "guide.md")); err != nil || string(data) != string(original) {
			t.Fatal("changed worktree", root, err)
		}
	}
	memoryGit(t, s.Root, "config", "--unset", "core.worktree")
	if memoryGit(t, s.Root, "rev-parse", "HEAD") != before {
		t.Fatal("moved branch on a different worktree")
	}
	r, err := Open(t.Context(), name, fixturePolicy)
	if err != nil {
		t.Fatal(err)
	}
	if r.StartupResults()[s.ID] != "pulled" || r.Sources[0].Baseline() != want || memoryGit(t, s.Root, "rev-parse", "HEAD") != want {
		t.Fatal("read-only startup did not fast-forward", r.StartupResults())
	}
	primarySearch(t, r, "external", 1)
}

func TestMemoryStartupLocalReload(t *testing.T) {
	g := newGitRequests(t)
	s := stationFiles(t, "guide", "original")
	gitDirectory(t, s)
	name := memoryConfig(t, s)
	base := strings.Repeat("a", 40)
	g.Bind(s.Root, "main")
	g.Tip(s.Root, "main", base, 2)
	g.Clean(s.Root, 1)
	g.Expect(s.Root, 1, "", "remote", "get-url", "--all", "origin").Result.ExitCode = 2
	r, err := Open(g.context(), name, fixturePolicy)
	if err != nil || r.StartupResults()[s.ID] != "local_only" {
		t.Fatal("local startup", err, r.StartupResults())
	}
	g.Check()
	// Binding the checkout again must neither resolve a moved branch nor
	// inspect the remote. The recorder rejects both operations.
	g.Bind(s.Root, "main")
	next, err := reloadMemory(g.context(), name, r)
	if err != nil || next.Sources[0].Baseline() != base {
		t.Fatal("lost startup baseline", err)
	}
	g.search(s.Root, base, true, gitDocument{"guide.md", strings.Repeat("1", 40), "original"})
	primarySearch(t, next, "original", 1)
}

func TestMemoryStartupKeepsLocalBranch(t *testing.T) {
	const dest = "https://example.invalid/notes"
	for _, want := range []string{"local_ahead", "diverged"} {
		t.Run(want, func(t *testing.T) {
			g := newGitRequests(t)
			base, head := strings.Repeat("a", 40), strings.Repeat("b", 40)
			r := g.primary(base)
			s := r.Sources[0]
			g.Tip(s.Root, "main", base, 1)
			g.Clean(s.Root, 1)
			g.Origin(s.Root, dest, 2)
			g.Expect(s.Root, 1, "", "merge-base", "--is-ancestor", base, head).Result.ExitCode = 1
			reverse := g.Expect(s.Root, 1, "", "merge-base", "--is-ancestor", head, base)
			if want == "diverged" {
				reverse.Result.ExitCode = 1
			}
			// Even a writable Primary must never issue a startup push.
			done := g.transfers(s, listOrigin(dest, head), fetchOrigin(dest, head))
			got := r.checkRemotes(t.Context(), (*Source).syncRegistration)
			done()
			if got[s.ID] != want || s.Baseline() != base {
				t.Fatal(got, s.Baseline())
			}
		})
	}
}

func TestMemoryStartupBranchSwitch(t *testing.T) {
	g := newGitRequests(t)
	base, head := strings.Repeat("a", 40), strings.Repeat("b", 40)
	r := g.primary(base)
	s := r.Sources[0]
	const dest = "https://example.invalid/notes"
	g.Tip(s.Root, "main", base, 2)
	g.Clean(s.Root, 2)
	g.Origin(s.Root, dest, 3)
	g.Expect(s.Root, 1, "", "merge-base", "--is-ancestor", base, head)
	// Both earlier checks saw main. The registered ref is unchanged,
	// but the operator switched branches during the final status check.
	g.Expect(s.Root, 1, "refs/heads/other\n", "symbolic-ref", "--quiet", "HEAD")
	done := g.transfers(s, listOrigin(dest, head), fetchOrigin(dest, head))
	got := r.checkRemotes(t.Context(), (*Source).syncRegistration)
	done()
	// The recorder admits no branch-changing command.
	if got[s.ID] != "branch_mismatch" || s.Baseline() != base {
		t.Fatal(got, s.Baseline())
	}
}

func TestMemoryStartupBeforeAdvance(t *testing.T) {
	for _, trial := range []string{"expired", "revoked", "shutdown"} {
		t.Run(trial, func(t *testing.T) {
			g := newGitRequests(t)
			base, head := strings.Repeat("a", 40), strings.Repeat("b", 40)
			r := g.primary(base)
			s := r.Sources[0]
			const dest = "https://example.invalid/notes"
			g.Tip(s.Root, "main", base, 1)
			g.Clean(s.Root, 1)
			g.Origin(s.Root, dest, 2)
			g.Expect(s.Root, 1, "", "merge-base", "--is-ancestor", base, head)
			done := g.transfers(s, listOrigin(dest, head), fetchOrigin(dest, head))
			synctest.Test(t, func(t *testing.T) {
				ctx, cancel := context.WithCancel(t.Context())
				defer cancel()
				reached := false
				s.primary.checkpoint = func(step string) {
					if step != "dispatch" {
						return
					}
					reached = true
					switch trial {
					case "expired":
						time.Sleep(6 * time.Second)
					case "revoked":
						r.Retire()
					case "shutdown":
						cancel()
					}
				}
				got := r.checkRemotes(ctx, (*Source).syncRegistration)
				// Let even a late successful fetch return to the common
				// publication path. No merge command is authorized.
				time.Sleep(7 * time.Second)
				synctest.Wait()
				if !reached || s.Baseline() != base || got[s.ID] == "pulled" {
					t.Fatal("lost startup fence", reached, s.Baseline(), got)
				}
			})
			done()
		})
	}
}

func TestMemoryStartupDeadline(t *testing.T) {
	g := newGitRequests(t)
	a := strings.Repeat("a", 40)
	b := strings.Repeat("b", 40)
	var registered []*Source
	pins := map[string]string{}
	for _, id := range []string{"personal", "guide", "slow", "stalled", "disabled"} {
		s := stationFiles(t, id, "original")
		if id == "personal" {
			s.Kind = "primary"
		}
		s.Disabled = id == "disabled"
		gitDirectory(t, s)
		registered = append(registered, s)
		pins[id] = a
	}
	r := g.openSources(memoryConfig(t, registered...), pins)
	for _, trial := range []string{"early", "expiry", "cancel"} {
		t.Run(trial, func(t *testing.T) {
			synctest.Test(t, func(t *testing.T) {
				for _, s := range r.Sources[:4] {
					s.baseline.Store(&memoryBaseline{commit: a})
				}
				ctx, cancel := context.WithCancel(t.Context())
				defer cancel()
				start := time.Now()
				calls := make(chan string, 8)
				check := func(s *Source, ctx context.Context, action string) string {
					calls <- s.ID
					if d, ok := ctx.Deadline(); !ok || d.Sub(start) != 5*time.Second || action != "pull" {
						t.Error("wrong shared deadline or action", d, action)
					}
					switch {
					case s.ID == "personal":
						time.Sleep(500 * time.Millisecond)
					case s.ID == "guide" || trial == "early":
						time.Sleep(time.Second)
					default:
						// Return a successful response even after cancellation.
						time.Sleep(7 * time.Second)
					}
					if ctx.Err() == nil && !s.adopt(b) {
						t.Error("failed to adopt", s.ID)
					}
					return "pulled"
				}
				if trial == "cancel" {
					time.AfterFunc(2*time.Second, cancel)
				}
				finished := make(chan map[string]string, 1)
				go func() { finished <- r.checkRemotes(ctx, check) }()
				time.Sleep(500 * time.Millisecond)
				synctest.Wait()
				if r.Sources[0].Baseline() != b || r.Sources[1].Baseline() != a {
					t.Fatal("first source did not advance independently")
				}
				time.Sleep(500 * time.Millisecond)
				synctest.Wait()
				if r.Sources[1].Baseline() != b {
					t.Fatal("second source did not advance at one second")
				}
				got := <-finished
				want := map[string]time.Duration{"early": time.Second, "expiry": 5 * time.Second, "cancel": 2 * time.Second}
				if elapsed := time.Since(start); elapsed != want[trial] {
					t.Fatal("elapsed", elapsed)
				}
				time.Sleep(8 * time.Second)
				synctest.Wait()
				if len(calls) != 4 || len(got) != 4 {
					t.Fatal("unexpected checks", len(calls), got)
				}
				for i, s := range r.Sources[:4] {
					status, pin := "pulled", b
					if trial != "early" && i >= 2 {
						status, pin = "timeout", a
						if trial == "cancel" {
							status = "cancelled"
						}
					}
					if got[s.ID] != status || s.Baseline() != pin {
						t.Fatal(s.ID, got, s.Baseline())
					}
				}
			})
		})
	}
}

func TestMemoryStartupDelayedAdoption(t *testing.T) {
	base, head := strings.Repeat("a", 40), strings.Repeat("b", 40)
	for _, delay := range []time.Duration{time.Second, 6 * time.Second} {
		t.Run(delay.String(), func(t *testing.T) {
			g := newGitRequests(t)
			s := stationFiles(t, "guide", "original")
			gitDirectory(t, s)
			r := g.openSources(memoryConfig(t, s), map[string]string{s.ID: base})
			code, pin, text := "pulled", head, "updated"
			if delay > 5*time.Second {
				code, pin, text = "timeout", base, "original"
			}
			synctest.Test(t, func(t *testing.T) {
				finished := make(chan string, 1)
				got := r.checkRemotes(t.Context(), func(worker *Source, ctx context.Context, action string) string {
					// The final live check passed, but local pin preparation
					// can finish after the collector has stopped waiting.
					time.Sleep(delay)
					result := worker.finishSync(head, "pulled")
					finished <- result
					return result
				})
				if <-finished != "pulled" || got[s.ID] != code || r.Sources[0].Baseline() != pin {
					t.Fatal(got, r.Sources[0].Baseline())
				}
			})
			g.search(s.Root, pin, true, gitDocument{"guide.md", strings.Repeat("1", 40), text})
			primarySearch(t, r, text, 1)
		})
	}
}

func TestMemoryStartupConcurrentPublication(t *testing.T) {
	g := newGitRequests(t)
	a, b := stationFiles(t, "a", "first"), stationFiles(t, "b", "second")
	gitDirectory(t, a)
	gitDirectory(t, b)
	pin := strings.Repeat("a", 40)
	r := g.openSources(memoryConfig(t, a, b), map[string]string{"a": pin, "b": pin})
	synctest.Test(t, func(t *testing.T) {
		entered := make(chan struct{})
		got := r.checkRemotes(t.Context(), func(s *Source, ctx context.Context, action string) string {
			if s.ID == "b" {
				<-entered
			}
			err := s.registry.Commit(ctx, func() error {
				if s.ID == "a" {
					close(entered)
					time.Sleep(time.Second)
				}
				return nil
			})
			if err != nil {
				t.Error(s.ID, err)
				return Held
			}
			return "up_to_date"
		})
		if got["a"] != "up_to_date" || got["b"] != "up_to_date" {
			t.Fatal(got)
		}
	})
}

func TestMemoryStartupLostCheckout(t *testing.T) {
	g := newGitRequests(t)
	r := g.primary(strings.Repeat("a", 40))
	s := r.Sources[0]
	if err := os.Rename(s.Root, s.Root+".offline"); err != nil {
		t.Fatal(err)
	}
	defer func() {
		if err := os.Rename(s.Root+".offline", s.Root); err != nil {
			t.Error(err)
		}
	}()
	if got := r.checkRemotes(t.Context(), (*Source).syncRegistration); got[s.ID] != "unavailable" {
		t.Fatal(got)
	}
}

func TestMemoryStartupPartial(t *testing.T) {
	g := newGitRequests(t)
	bad := stationFiles(t, "broken", "unreadable")
	local := stationFiles(t, "local", "available")
	offline := stationFiles(t, "offline", "available")
	for _, s := range []*Source{bad, local, offline} {
		gitDirectory(t, s)
		g.Bind(s.Root, "main")
	}
	pin := strings.Repeat("a", 40)
	g.Branch(bad.Root, "main", "refs/heads/main "+pin+"\n")
	g.Expect(bad.Root, 1, "blob\n", "cat-file", "-t", pin)
	g.Tip(local.Root, "main", pin, 1)
	g.Tip(offline.Root, "main", pin, 1)
	name := memoryConfig(t, bad, local, offline)
	r, err := loadMemory(g.context(), name)
	if err != nil {
		t.Fatal(err)
	}
	got := r.checkRemotes(t.Context(), func(s *Source, ctx context.Context, action string) string {
		switch s.ID {
		case local.ID:
			return "local_only"
		case offline.ID:
			return "sync_failed"
		default:
			t.Error("attempted sync with corrupt local data")
			return "unexpected"
		}
	})
	if got[bad.ID] != "unavailable" || got[local.ID] != "local_only" || got[offline.ID] != "sync_failed" {
		t.Fatal(got)
	}
	for _, s := range []*Source{local, offline} {
		g.search(s.Root, pin, true, gitDocument{"guide.md", strings.Repeat("1", 40), "available"})
	}
	primarySearch(t, r, "available", 2)
}
