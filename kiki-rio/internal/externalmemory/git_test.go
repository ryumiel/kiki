package externalmemory

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/externalmemory/testfixture"
)

func TestExternalMemoryGitEnforcesReplacementSize(t *testing.T) {
	fixture := testfixture.New(t)
	body := "Reply detail: brief\n\n"
	base := fixture.Edit(body + strings.Repeat("x", maxMarkdown-len(body)))
	config := Config{
		Repository: fixture.Origin, Branch: "main", Path: testfixture.Path,
		StateFile: filepath.Join(t.TempDir(), "memory.db"),
		Publisher: &Publisher{Name: testfixture.WorkerName, Email: testfixture.WorkerEmail},
	}
	runtime, err := New(config)
	if err != nil {
		t.Fatal(err)
	}
	repo, cleanup, err := openGit(t.Context(), config)
	if err != nil {
		t.Fatal(err)
	}
	defer cleanup()
	if err := runtime.cycle(t.Context(), repo, nil); err != nil {
		t.Fatal(err)
	}
	if err := config.saveObservations([]Observation{{Snapshot: runtime.Snapshot()}}); err != nil {
		t.Fatal(err)
	}
	candidate := Candidate{
		ID: "oversized-replacement", Base: base, Source: "turn-1",
		Issue: "https://github.com/example/synthetic/issues/1", Detail: Detailed,
	}
	if err := config.Submit(candidate); err != nil {
		t.Fatal(err)
	}
	if err := runtime.cycle(t.Context(), repo, func(context.Context, string, string) error {
		t.Fatal("oversized replacement reached publication")
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	got, err := config.Status(candidate.ID)
	if err != nil || got.Candidate.State != heldInvalid || fixture.Head() != base {
		t.Fatalf("oversized proposal status = %+v, err %v", got.Candidate, err)
	}
}

func TestExternalMemoryGitCancellationRetiresReceiveHook(t *testing.T) {
	fixture := testfixture.New(t)
	base := fixture.Head()
	config := Config{
		Repository: fixture.Origin, Branch: "main", Path: testfixture.Path,
		Publisher: &Publisher{Name: testfixture.WorkerName, Email: testfixture.WorkerEmail},
	}
	repo, cleanup, err := openGit(t.Context(), config)
	if err != nil {
		t.Fatal(err)
	}
	defer cleanup()
	if _, err := repo.fetch(t.Context(), ""); err != nil {
		t.Fatal(err)
	}
	markdown, err := repo.readMarkdown(t.Context(), base)
	if err != nil {
		t.Fatal(err)
	}
	candidate := Candidate{ID: "cancel-fixture", Base: base, Source: "turn-1",
		Issue: "https://github.com/example/synthetic/issues/1", Detail: Detailed}
	revision, err := repo.commitCandidate(t.Context(), candidate, markdown, Brief)
	if err != nil {
		t.Fatal(err)
	}

	hooks := filepath.Join(fixture.Origin, "hooks")
	if err := os.MkdirAll(hooks, 0700); err != nil {
		t.Fatal(err)
	}
	const script = `#!/bin/sh
if test "${KIKI_MEMORY_TEST_SENTINEL+x}" = x; then
    : > leak-marker
fi
: > ready-marker
while ! test -f release-marker; do sleep 0.05; done
: > survived-marker
exit 1
`
	if err := os.WriteFile(filepath.Join(hooks, "pre-receive"), []byte(script), 0700); err != nil {
		t.Fatal(err)
	}
	t.Setenv("KIKI_MEMORY_TEST_SENTINEL", "synthetic credential sentinel")
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	done := make(chan error, 1)
	go func() { done <- repo.push(ctx, base, revision) }()
	ready := filepath.Join(fixture.Origin, "ready-marker")
	timeout := time.NewTimer(6 * time.Second)
	defer timeout.Stop()
	poll := time.NewTicker(15 * time.Millisecond)
	defer poll.Stop()
	for {
		if _, err := os.Stat(ready); err == nil {
			break
		}
		select {
		case err := <-done:
			t.Fatalf("push exited before the receive hook was ready: %v", err)
		case <-timeout.C:
			t.Fatal("receive hook did not start")
		case <-poll.C:
		}
	}
	cancel()
	select {
	case err := <-done:
		if err == nil {
			t.Fatal("canceled push returned success")
		}
	case <-time.After(3 * time.Second):
		t.Fatal("canceled push did not retire")
	}
	if err := os.WriteFile(filepath.Join(fixture.Origin, "release-marker"), nil, 0600); err != nil {
		t.Fatal(err)
	}
	// A surviving hook would observe the marker after its next sleep.
	time.Sleep(300 * time.Millisecond)
	for _, name := range []string{"leak-marker", "survived-marker"} {
		if _, err := os.Stat(filepath.Join(fixture.Origin, name)); !os.IsNotExist(err) {
			t.Fatalf("unexpected fixture marker %s: %v", name, err)
		}
	}
}
