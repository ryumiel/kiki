package memory

import (
	"strings"
	"testing"
)

const recordFeedback = `{"action":"add","original":"","text":"단위가 빠졌어","category":"feedback","sync_after_save":true}`

func (g *gitRequests) feedbackSave(r *Registry, id, base, local string) *Job {
	g.t.Helper()
	g.Expect(r.Sources[0].Root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(g.t, r, id)
	g.unitReport(j, local, true)
	return j
}

func TestRecordAndSyncPrimary(t *testing.T) {
	g := newGitRequests(t)
	base, local, next := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	const dest = "https://example.invalid/feedback"
	r := g.primary(base)
	root := r.Sources[0].Root
	ctx := t.Context()
	first := g.feedbackSave(r, "first", base, local)
	done := g.expectPush(first.source, dest, local, base)
	if got := first.executeChange(ctx, recordFeedback); got["status"] != Committed || got["sync_status"] != "pushed" {
		t.Fatal(got)
	}
	done()
	// A repeated receipt may release its own pending ref but must not
	// create another commit or repeat the transfer.
	g.Tip(root, "main", local, 1)
	g.Expect(root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+first.id, local)
	if got := first.executeChange(ctx, recordFeedback); got["sync_status"] != "skipped" {
		t.Fatal(got)
	}
	g.Check()
	g.Expect(root, 1, "commit\n", "cat-file", "-t", local)
	second := admittedJob(t, r, "second")
	e := Edit{Action: "add", Text: "문서에 ‘동기화해 줘’"}
	note := gitDocument{"memories/" + second.id + ".md", strings.Repeat("2", 40), e.Text + "\n"}
	if first.id == second.id || second.base != local {
		t.Fatal("lost the previous feedback")
	}
	g.publication(second, e, gitDocument{}, note, next, "")
	if got := second.executeChange(ctx, `{"action":"add","original":"","text":"문서에 ‘동기화해 줘’","sync_after_save":false}`); got["status"] != Committed || got["sync_status"] != nil {
		t.Fatal(got)
	}
	if got := second.executeChange(ctx, recordFeedback); got["status"] != Held || got["sync_status"] != "skipped" {
		t.Fatal(got)
	}
	g.Check()
	g.push(r, "sync", dest, next, next, local)
}

func TestRecordAndSyncPartial(t *testing.T) {
	g := newGitRequests(t)
	base, local, external := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	j := g.feedbackSave(r, "partial", base, local)
	g.Tip(root, "main", local, 2)
	g.Clean(root, 1)
	g.Expect(root, 1, "", "remote", "get-url", "--all", "origin").Result.ExitCode = 2
	if got := j.executeChange(t.Context(), recordFeedback); got["status"] != Committed || got["sync_status"] != "origin_unavailable" {
		t.Fatal(got)
	}
	g.Check()
	g.push(r, "sync", "https://example.invalid/notes", local, local, base)
	g.Expect(root, 1, "commit\n", "cat-file", "-t", local)
	stale := admittedJob(t, r, "stale")
	g.Tip(root, "main", external, 2)
	if got := stale.executeChange(t.Context(), recordFeedback); got["status"] != Held || got["sync_status"] != "skipped" {
		t.Fatal(got)
	}
	if got := stale.syncDirection(t.Context(), "sync", stale.base); got != Held {
		t.Fatal(got)
	}
	if stale.source.baseline.Load().commit != local {
		t.Fatal("sent unrelated commit")
	}
}

func (g *gitRequests) unitReport(job *Job, next string, sync bool) {
	e := Edit{Action: "add", Text: "단위가 빠졌어", Category: "feedback", SyncAfterSave: sync}
	note := gitDocument{"memories/" + job.id + ".md", strings.Repeat("1", 40), feedbackHeader + e.Text + "\n"}
	g.publication(job, e, gitDocument{}, note, next, "")
}

func TestFeedbackPushFailure(t *testing.T) {
	const refspec = "abc:refs/heads/main"
	push := &memoryPush{feedbackRefspec: refspec}
	for _, output := range []string{"", "!\tabc:refs/heads/other\t[rejected] (stale info)\n", "!\t" + refspec + "\t[remote failure] (remote failed to report status)\n"} {
		if push.failure([]byte(output), errMemory) != errPushUnknown {
			t.Fatal("unconfirmed rejection", output)
		}
	}
	if push.failure([]byte("!\t"+refspec+"\t[rejected] (fetch first)\n"), errMemory) != errMemory {
		t.Fatal("confirmed rejection")
	}
}
