package externalmemory

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/externalmemory/testfixture"
)

func TestExternalMemoryReconciliation(t *testing.T) {
	fixture := testfixture.New(t)
	config := Config{
		Repository: fixture.Origin,
		Branch:     "main",
		Path:       testfixture.Path,
		StateFile:  filepath.Join(t.TempDir(), "memory.db"),
	}
	open := func() (*Runtime, *gitRepository) {
		t.Helper()
		runtime, err := New(config)
		if err != nil {
			t.Fatal(err)
		}
		repo, cleanup, err := openGit(t.Context(), config)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(cleanup)
		return runtime, repo
	}
	observe := func(base string) string {
		t.Helper()
		if err := config.saveObservations([]Observation{{Snapshot: Snapshot{Path: config.Path, Revision: base}}}); err != nil {
			t.Fatal(err)
		}
		got, err := config.Observations()
		if err != nil || len(got) == 0 {
			t.Fatalf("read turn provenance: %+v, %v", got, err)
		}
		return got[0].ID
	}
	candidate := func(id, base string, detail Detail) Candidate {
		return Candidate{ID: id, Base: base, Detail: detail, Source: observe(base),
			Issue: "https://github.com/example/synthetic/issues/1"}
	}
	run := func(runtime *Runtime, repo *gitRepository, push func(context.Context, string, string) error) {
		t.Helper()
		if err := runtime.cycle(t.Context(), repo, push); err != nil {
			t.Fatal(err)
		}
	}
	status := func(id string) Status {
		t.Helper()
		got, err := config.Status(id)
		if err != nil {
			t.Fatal(err)
		}
		return got
	}
	noPush := func(context.Context, string, string) error {
		t.Fatal("unexpected publication attempt")
		return nil
	}
	submit := func(c Candidate) {
		t.Helper()
		if err := config.Submit(c); err != nil {
			t.Fatal(err)
		}
	}

	runtime, repo := open()
	initial := fixture.Head()
	run(runtime, repo, noPush)
	before := runtime.Snapshot()
	if before.Revision != initial || before.Detail != Brief || before.Path != testfixture.Path {
		t.Fatalf("initial snapshot = %+v", before)
	}
	edited := fixture.Edit("# Reply preferences\n\nReply detail: detailed\n\nPreserve this human note.\n")
	run(runtime, repo, noPush)
	if got := runtime.Snapshot(); got.Revision != edited || got.Detail != Detailed || before.Detail != Brief {
		t.Fatalf("external edit: before %+v, after %+v", before, got)
	}
	t.Logf("external edit %s -> %s", initial, edited)

	proposal := candidate("correct-reply-detail", edited, Brief)
	submit(proposal)
	run(runtime, repo, noPush)
	if got := status(proposal.ID); got.Candidate.State != "held_disabled" || got.Pending != 1 || fixture.Head() != edited {
		t.Fatalf("publication disabled: %+v, candidate %+v", got, got.Candidate)
	}

	config.Publisher = &Publisher{Name: testfixture.WorkerName, Email: testfixture.WorkerEmail}
	runtime, repo = open()
	if got := runtime.Snapshot(); got.Revision != edited {
		t.Fatalf("restart lost accepted snapshot: %+v", got)
	}
	submit(candidate("second-same-base", edited, Brief))
	var accepted string
	run(runtime, repo, func(ctx context.Context, base, revision string) error {
		if err := repo.push(ctx, base, revision); err != nil {
			t.Fatal(err)
		}
		accepted = revision
		return errors.New("synthetic lost acknowledgement")
	})
	if got := status(proposal.ID).Candidate; got.State != reconciling || got.Attempts != 1 ||
		got.UnconfirmedRevision != accepted || fixture.Head() != accepted {
		t.Fatalf("uncertain candidate = %+v", got)
	}

	// Keep the inconclusive push evidence during an outage and after operator retry.
	missingAfterPush := fixture.Origin + ".lost-ack"
	if err := os.Rename(fixture.Origin, missingAfterPush); err != nil {
		t.Fatal(err)
	}
	for range maxAttempts {
		run(runtime, repo, noPush)
	}
	if got := status(proposal.ID).Candidate; got.State != unavailable || got.UnconfirmedRevision != accepted {
		t.Fatalf("lost acknowledgement during outage = %+v", got)
	}
	runtime, repo = open()
	if err := config.Retry(proposal.ID); err != nil {
		t.Fatal(err)
	}
	if got := status(proposal.ID).Candidate; got.State != queued || got.UnconfirmedRevision != accepted {
		t.Fatalf("operator retry erased unconfirmed revision: %+v", got)
	}
	run(runtime, repo, noPush)
	if got := status(proposal.ID).Candidate; got.State != queued || got.UnconfirmedRevision != accepted || got.Attempts != 1 {
		t.Fatalf("failure before dispatch consumed the explicit retry: %+v", got)
	}
	if err := os.Rename(missingAfterPush, fixture.Origin); err != nil {
		t.Fatal(err)
	}

	// The human can fast-forward to a merge with the accepted correction as its
	// second parent. Mentioning the marker in prose does not create a receipt.
	fixture.Write("notes.md", "# Notes from another checkout\n")
	fixture.Git(fixture.Human, "add", "notes.md")
	fixture.Git(fixture.Human, "commit", "-m", "Quote Memory-Candidate: "+proposal.ID+" in human prose")
	fixture.Git(fixture.Human, "fetch", fixture.Origin, "main")
	fixture.Git(fixture.Human, "merge", "--no-ff", "--no-edit", "FETCH_HEAD")
	fixture.Git(fixture.Human, "push", fixture.Origin, "HEAD:refs/heads/main")
	merged := fixture.Head()
	if fixture.Git(fixture.Human, "rev-parse", "HEAD^2") != accepted {
		t.Fatal("fixture did not preserve the accepted correction as the merge's second parent")
	}

	runtime, repo = open()
	run(runtime, repo, noPush)
	got := status(proposal.ID).Candidate
	if got.State != published || got.Revision != accepted || got.UnconfirmedRevision != "" {
		t.Fatalf("lost acknowledgement recovery = %+v, want %s", got, accepted)
	}
	if actual := fixture.Git(fixture.Origin, "show", accepted+":"+testfixture.Path); actual !=
		"# Reply preferences\n\nReply detail: brief\n\nPreserve this human note." {
		t.Fatalf("published Markdown = %q", actual)
	}
	message := fixture.Git(fixture.Origin, "show", "-s", "--format=%ae%n%B", accepted)
	if !strings.HasPrefix(message, testfixture.WorkerEmail+"\n") || !strings.Contains(message, proposal.Issue) ||
		!strings.Contains(message, "Memory-Candidate: "+proposal.ID+" ") {
		t.Fatalf("candidate commit evidence = %q", message)
	}
	if paths := fixture.Git(fixture.Origin, "diff-tree", "--no-commit-id", "--name-only", "-r", accepted); paths != testfixture.Path {
		t.Fatalf("candidate changed %q", paths)
	}
	submit(proposal) // A repeated submission is idempotent across restart.
	mismatch := proposal
	mismatch.Source = observe(edited)
	if err := config.Submit(mismatch); err == nil {
		t.Fatal("reused candidate ID with changed source")
	}
	run(runtime, repo, noPush)
	if got := status("second-same-base").Candidate; got.State != heldStale || got.Revision != merged {
		t.Fatalf("same-base conflict = %+v", got)
	}
	t.Logf("candidate %s reconciled to original revision %s", proposal.ID, accepted)

	primary := config.StateFile
	config.StateFile = filepath.Join(t.TempDir(), "new-custody.db")
	independent, independentGit := open()
	_ = observe(edited)
	mismatch.Source = observe(edited)
	submit(mismatch)
	run(independent, independentGit, noPush)
	if got := status(proposal.ID).Candidate; got.State != heldIDConflict || fixture.Head() != merged {
		t.Fatalf("accepted candidate ID bound to different input = %+v", got)
	}
	config.StateFile = primary

	fixture.Git(fixture.Human, "pull", "--ff-only", fixture.Origin, "main")
	racing := candidate("racing-correction", merged, Detailed)
	submit(racing)
	var human string
	run(runtime, repo, func(ctx context.Context, base, revision string) error {
		fixture.Write("notes.md", "# Intervening human edit\n")
		human = fixture.Commit()
		if err := repo.push(ctx, base, revision); err == nil {
			t.Fatal("conditional push overwrote intervening human revision")
		}
		return errors.New("fixture rejected stale lease")
	})
	run(runtime, repo, noPush)
	if got := status(racing.ID).Candidate; got.State != heldStale || got.Revision != human || fixture.Head() != human {
		t.Fatalf("race settlement = %+v, remote head %s", got, fixture.Head())
	}
	t.Logf("candidate %s held at human revision %s", racing.ID, human)

	pending := candidate("retry-on-reconnect", human, Detailed)
	submit(pending)
	outage := fixture.Origin + ".offline"
	if err := os.Rename(fixture.Origin, outage); err != nil {
		t.Fatal(err)
	}
	lastGood := runtime.Snapshot()
	for range maxAttempts + 1 {
		run(runtime, repo, noPush)
	}
	offline := status(pending.ID)
	if offline.Refresh != "unavailable" || offline.AgeSeconds == nil ||
		offline.Snapshot == nil || *offline.Snapshot != lastGood || runtime.Snapshot() != lastGood ||
		offline.Candidate.State != unavailable || offline.Candidate.Attempts != maxAttempts ||
		offline.Candidate.UnconfirmedRevision != "" {
		t.Fatalf("outage: %+v, candidate %+v", offline, offline.Candidate)
	}
	if err := os.Rename(outage, fixture.Origin); err != nil {
		t.Fatal(err)
	}
	runtime, repo = open()
	run(runtime, repo, noPush)
	if got := status(pending.ID); got.Refresh != "available" || got.Candidate.State != unavailable {
		t.Fatalf("reconnect: %+v, candidate %+v", got, got.Candidate)
	}
	if err := config.Retry(pending.ID); err != nil {
		t.Fatal(err)
	}
	run(runtime, repo, repo.push)
	if got := status(pending.ID).Candidate; got.State != published || got.Attempts != 1 || got.Revision != fixture.Head() {
		t.Fatalf("operator retry = %+v", got)
	} else {
		t.Logf("candidate %s published after reconnect at %s", pending.ID, got.Revision)
	}
}

func TestExternalMemoryRejectsInvalidPathAndKeepsSnapshot(t *testing.T) {
	fixture := testfixture.New(t)
	cfg := Config{Repository: fixture.Origin, Branch: "main", Path: testfixture.Path, StateFile: filepath.Join(t.TempDir(), "memory.db")}
	runtime, err := New(cfg)
	if err != nil {
		t.Fatal(err)
	}
	repo, cleanup, err := openGit(t.Context(), cfg)
	if err != nil {
		t.Fatal(err)
	}
	defer cleanup()
	if err := runtime.cycle(t.Context(), repo, nil); err != nil {
		t.Fatal(err)
	}
	accepted := runtime.Snapshot()
	fixture.Edit(strings.Repeat("X", maxMarkdown+1))
	if err := runtime.cycle(t.Context(), repo, nil); err != nil {
		t.Fatal(err)
	}
	got, err := cfg.Status("")
	if err != nil || got.Refresh != "invalid_snapshot" || runtime.Snapshot() != accepted {
		t.Fatalf("invalid snapshot: %+v, err %v", got, err)
	}
	cfg.Path = "unrelated.md"
	if _, err := New(cfg); err == nil {
		t.Fatal("accepted same state file for unrelated path")
	}
	cfg.Path = "../preferences.md"
	if err := cfg.validate(); err == nil {
		t.Fatal("accepted nonliteral read scope")
	}
}
