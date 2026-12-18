package memory

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"
)

func TestMemoryStartupReadOnly(t *testing.T) {
	parallelGitTest(t)
	s, origin := changeRepositories(t)
	s.Kind, s.Permission = "git", "read_only"
	other := t.TempDir()
	memoryGit(t, other, "clone", origin, ".")
	memoryWrite(t, filepath.Join(other, "guide.md"), "external update")
	memoryGit(t, other, "commit", "-am", "external")
	memoryGit(t, other, "push", "origin", "main")
	head := memoryGit(t, other, "rev-parse", "HEAD")
	name := memoryConfig(t, s)
	r, err := Open(t.Context(), name, fixturePolicy)
	if err != nil {
		t.Fatal(err)
	}
	before := r.Sources[0].Baseline()
	original := memoryGit(t, s.Root, "show", "HEAD:guide.md")
	if got := r.StartupCheck()(t.Context()); got[s.ID] != "remote_differs" || r.Sources[0].Baseline() != before || memoryGit(t, s.Root, "rev-parse", "HEAD") != before || memoryGit(t, s.Root, "status", "--porcelain") != "" || memoryGit(t, s.Root, "show", "HEAD:guide.md") != original || memoryGit(t, other, "ls-remote", "origin", "refs/heads/main") != head+"\trefs/heads/main" {
		t.Fatal("startup changed the checkout or origin", got)
	}
	// Moving the local tip externally and reloading the registration still
	// cannot change the selected revision.
	memoryGit(t, s.Root, "pull", "--ff-only", "origin", "main")
	next, err := reloadMemory(t.Context(), name, r)
	if err != nil || next.Sources[0].Baseline() != before {
		t.Fatal("lost startup pin", err)
	}
	if got := next.Sync(t.Context(), "pull", s.ID); got[s.ID] != "up_to_date" || next.Sources[0].Baseline() != head {
		t.Fatal(got)
	}
	primarySearch(t, next, "external", 1)
}

func TestMemoryStartupObservation(t *testing.T) {
	for _, trial := range []string{"matches", "remote_differs", "remote_missing", "unverified", "local_only", "revoked"} {
		t.Run(trial, func(t *testing.T) {
			g := newGitRequests(t)
			base := strings.Repeat("a", 40)
			r := g.primary(base)
			s := r.Sources[0]
			const dest = "https://example.invalid/notes"
			want := trial
			if trial == "local_only" {
				g.Expect(s.Root, 1, "", "remote", "get-url", "--all", "origin").Result.ExitCode = 2
			} else {
				g.Origin(s.Root, dest, 1)
				probe := listOrigin(dest, base)
				switch trial {
				case "remote_differs":
					probe = listOrigin(dest, strings.Repeat("b", 40))
				case "remote_missing":
					probe.Output = ""
				case "unverified":
					probe.Output = ""
					probe.ExitCode = 128
				case "revoked":
					want = "unavailable"
				}
				done := g.transfers(s, probe)
				defer done()
				start := r.StartGit
				r.StartGit = func(cmd *exec.Cmd) (func() GitResult, error) {
					finish, err := start(cmd)
					if trial == "revoked" && cmd.Args[6] == "ls-remote" {
						r.Retire()
					}
					return finish, err
				}
			}
			if got := r.StartupCheck()(t.Context()); got[s.ID] != want || s.Baseline() != base {
				t.Fatal(got, s.Baseline())
			}
		})
	}
}

func TestMemoryStartupConcurrentSync(t *testing.T) {
	g := newGitRequests(t)
	base, head := strings.Repeat("a", 40), strings.Repeat("b", 40)
	r := g.primary(base)
	s := r.Sources[0]
	const dest = "https://example.invalid/notes"
	entered, release := make(chan struct{}), make(chan struct{})
	// Delay only the startup response. The explicit pull uses the common
	// transport and must be able to take the checkout lock immediately.
	g.Origin(s.Root, dest, 1)
	done := g.transfers(s, listOrigin(dest, head))
	start := r.StartGit
	r.StartGit = func(cmd *exec.Cmd) (func() GitResult, error) {
		finish, err := start(cmd)
		if cmd.Args[6] == "ls-remote" {
			close(entered)
			<-release
		}
		return finish, err
	}
	job := r.StartupCheck()
	finished := make(chan map[string]string, 1)
	go func() { finished <- job(t.Context()) }()
	select {
	case <-entered:
	case <-finished:
		t.Fatal("no remote comparison")
	}
	g.fastForward(r, "pull", dest, base, head)
	close(release)
	if got := <-finished; got[s.ID] != "remote_differs" || s.Baseline() != head {
		t.Fatal(got, s.Baseline())
	}
	done()
}

func TestMemoryStartupDeadline(t *testing.T) {
	g := newGitRequests(t)
	a := strings.Repeat("a", 40)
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
				ctx, cancel := context.WithCancel(t.Context())
				defer cancel()
				start := time.Now()
				calls := make(chan string, 8)
				check := func(s *Source, ctx context.Context, action string) string {
					calls <- s.ID
					if d, ok := ctx.Deadline(); !ok || d.Sub(start) != 5*time.Second || action != a {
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
					return "remote_differs"
				}
				if trial == "cancel" {
					time.AfterFunc(2*time.Second, cancel)
				}
				got := r.startupCheck(check)(ctx)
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
					status := "remote_differs"
					if trial != "early" && i >= 2 {
						status = "timeout"
					}
					if got[s.ID] != status || s.Baseline() != a {
						t.Fatal(s.ID, got, s.Baseline())
					}
				}
			})
		})
	}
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
	if got := r.StartupCheck()(t.Context()); got[s.ID] != "unavailable" {
		t.Fatal(got)
	}
}

func TestMemoryStartupCheckoutLostDuringTimeout(t *testing.T) {
	g := newGitRequests(t)
	lost := stationFiles(t, "lost", "missing")
	healthy := stationFiles(t, "healthy", "available")
	gitDirectory(t, lost)
	gitDirectory(t, healthy)
	pin := strings.Repeat("a", 40)
	r := g.openSources(memoryConfig(t, lost, healthy), map[string]string{lost.ID: pin, healthy.ID: pin})
	synctest.Test(t, func(t *testing.T) {
		start := time.Now()
		got := r.startupCheck(func(s *Source, ctx context.Context, action string) string {
			if s.ID == healthy.ID {
				return "local_only"
			}
			if err := os.Rename(s.Root, s.Root+".offline"); err != nil {
				t.Error(err)
			}
			<-ctx.Done()
			return Held
		})(t.Context())
		if time.Since(start) != 5*time.Second || got[lost.ID] != "timeout" || got[healthy.ID] != "local_only" {
			t.Fatal(got)
		}
	})
	defer func() {
		if err := os.Rename(lost.Root+".offline", lost.Root); err != nil {
			t.Error(err)
		}
	}()
	// Only the healthy source may issue a lookup. The result snapshot
	// cannot promise that a timed-out checkout is still accessible.
	g.search(healthy.Root, pin, true, gitDocument{"guide.md", strings.Repeat("1", 40), "available"})
	primarySearch(t, r, "available", 1)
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
	g.Expect(local.Root, 1, "", "remote", "get-url", "--all", "origin").Result.ExitCode = 2
	g.Origin(offline.Root, "https://example.invalid/notes", 1)
	start := r.StartGit
	var failed atomic.Int32
	r.StartGit = func(cmd *exec.Cmd) (func() GitResult, error) {
		// Fail transport preparation before ls-remote, without changing
		// the logical read grant or requiring OS-specific permissions.
		if len(cmd.Args) > 6 && cmd.Args[6] == "init" {
			failed.Add(1)
			return nil, os.ErrPermission
		}
		return start(cmd)
	}
	got := r.StartupCheck()(t.Context())
	if failed.Load() != 1 {
		t.Fatal("expected one transfer preparation")
	}
	if got[bad.ID] != "unavailable" || got[local.ID] != "local_only" || got[offline.ID] != "unverified" {
		t.Fatal(got)
	}
	for _, s := range []*Source{local, offline} {
		g.search(s.Root, pin, true, gitDocument{"guide.md", strings.Repeat("1", 40), "available"})
	}
	primarySearch(t, r, "available", 2)
}

func TestMemoryStartupDelayedCollection(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
		defer cancel()
		done := make(chan startupResult, 3)
		time.Sleep(time.Second)
		done <- startupResult{"early", "matches", time.Now()}
		<-ctx.Done()
		time.Sleep(time.Millisecond)
		done <- startupResult{"late", "matches", time.Now()}
		out := map[string]string{"early": "timeout", "late": "timeout", "stalled": "timeout"}
		got := collectStartup(ctx, done, 3, out)
		if got["early"] != "matches" || got["late"] != "timeout" || got["stalled"] != "timeout" {
			t.Fatal(got)
		}
	})
}

func TestMemoryStartupRecoveryFence(t *testing.T) {
	for _, trial := range []string{"unreadable", "pending", "changed", "during-transfer"} {
		t.Run(trial, func(t *testing.T) {
			g := newGitRequests(t)
			base := strings.Repeat("a", 40)
			r := g.primary(base)
			s := r.Sources[0]
			file := filepath.Join(s.common, recoveryGenerationName)
			if trial == "during-transfer" {
				const dest = "https://example.invalid/notes"
				g.Origin(s.Root, dest, 1)
				done := g.transfers(s, listOrigin(dest, base))
				defer done()
				start := r.StartGit
				r.StartGit = func(cmd *exec.Cmd) (func() GitResult, error) {
					finish, err := start(cmd)
					if cmd.Args[6] == "ls-remote" {
						if err := os.WriteFile(file, nil, 0600); err != nil {
							t.Error(err)
						}
					}
					return finish, err
				}
			} else {
				data := ""
				if trial == "changed" {
					data = "changed"
				}
				if trial == "pending" {
					file = filepath.Join(s.common, pendingName)
					data = "invalid"
				}
				memoryWrite(t, file, data)
			}
			got := r.StartupCheck()(t.Context())
			pins := r.Snapshot(t.Context(), "")
			if got[s.ID] != "unavailable" || len(pins) != 0 || s.Baseline() != base {
				t.Fatal(got, len(pins), s.Baseline())
			}
		})
	}
}
