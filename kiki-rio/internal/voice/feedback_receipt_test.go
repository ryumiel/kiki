package voice

import (
	"context"
	"encoding/hex"
	"path/filepath"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

func boundReceiptReplies(replies []object) bool {
	if len(replies) != 2 {
		return false
	}
	status, submit := replies[0], replies[1]
	if status["request_id"] == float64(4) {
		status, submit = submit, status
	}
	return status["request_id"] == float64(3) && status["type"] == "feedback_status_reply" &&
		status["result"] == "error" && status["reason"] == "unavailable" &&
		submit["request_id"] == float64(4) && submit["type"] == "feedback_submit_reply" && submit["result"] == "saved"
}

func TestFeedbackBoundReceiptReplies(t *testing.T) {
	status := object{"request_id": float64(3), "type": "feedback_status_reply", "result": "error", "reason": "unavailable"}
	submit := object{"request_id": float64(4), "type": "feedback_submit_reply", "result": "saved"}
	for _, pair := range [][]object{{status, submit}, {submit, status}} {
		if !boundReceiptReplies(pair) {
			t.Fatalf("rejected %v", pair)
		}
	}
	for _, invalid := range [][]object{{status}, {submit}, {status, status}, {submit, submit}, {status, submit, submit}} {
		if boundReceiptReplies(invalid) {
			t.Fatalf("accepted %v", invalid)
		}
	}
	for _, tc := range []struct {
		reply object
		key   string
		wrong any
	}{
		{status, "request_id", float64(5)},
		{status, "type", "feedback_submit_reply"},
		{status, "result", "saved"},
		{status, "reason", "not_found"},
		{submit, "request_id", float64(3)},
		{submit, "type", "feedback_status_reply"},
		{submit, "result", "error"},
	} {
		original := tc.reply[tc.key]
		tc.reply[tc.key] = tc.wrong
		if boundReceiptReplies([]object{submit, status}) {
			t.Fatalf("accepted %v and %v", submit, status)
		}
		tc.reply[tc.key] = original
	}
}

// Only primaryReceipt creates a child deadline in this worker scenario.
// Hold it at context creation so a fast checkout failure cannot end the test early.
type receiptBarrier struct {
	context.Context
	entered chan struct{}
	release chan struct{}
}

func (b receiptBarrier) Deadline() (time.Time, bool) {
	close(b.entered)
	<-b.release
	return b.Context.Deadline()
}

func TestFeedbackFormDuringBoundReceipt(t *testing.T) {
	s := &voiceService{
		config:       serviceConfig{feedbackDir: t.TempDir()},
		feedbackJobs: make(chan feedbackJob, 2), events: make(chan any, 2),
	}
	// Seed only the Outbox binding. Without a registry the resumed check
	// returns unavailable without invoking Git.
	key := newConversationID()
	store := openFeedbackTest(t, filepath.Join(s.config.feedbackDir, hex.EncodeToString(s.feedbackHost[:])))
	job := &memoryJob{textDigest: memoryDigest("report"), source: &memorySource{SourceRef: &sources.SourceRef{Branch: "main"}}}
	if _, err := store.primaryBinding(key, job); err != nil {
		t.Fatal(err)
	}
	store.close()

	p := &voiceAttachment{attachment: &attachment{shared: true, hello: true}, feedback: &feedbackSession{revoked: make(chan struct{})}}
	ctx, cancel := context.WithCancel(t.Context())
	barrier := receiptBarrier{ctx, make(chan struct{}), make(chan struct{})}
	s.ctx = barrier
	s.launch(s.runFeedback)
	defer s.workers.Wait()
	defer cancel()
	defer close(barrier.release)
	s.handleFeedback(p, object{"type": "feedback_status", "request_id": float64(3), "intent_id": key})
	select {
	case <-barrier.entered:
	case <-time.After(3 * time.Second):
		t.Fatal("bound receipt check did not start")
	}
	s.handleFeedback(p, object{"type": "feedback_submit", "request_id": float64(4), "intent_id": newConversationID(), "title": "Problem", "observation": "Blank."})
	select {
	case event := <-s.events:
		got := event.(feedbackResult).message
		if got["request_id"] != float64(4) || got["type"] != "feedback_submit_reply" || got["result"] != "saved" {
			t.Fatalf("expected form saved while receipt blocked, got %v", got)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("form did not finish while receipt check was blocked")
	}
}
