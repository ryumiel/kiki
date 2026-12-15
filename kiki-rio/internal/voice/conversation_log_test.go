package voice

import (
	"strings"
	"testing"

	session "github.com/ryumiel/kiki/kiki-rio/internal/conversation"
)

func TestConversationLogAdmissionAndRestart(t *testing.T) {
	var c sharedConversation
	c.Open()
	first, ok := c.append(object{"text": "first"}, nil, 0)
	if !ok || first.seq != 1 || first.id != c.ID() {
		t.Fatalf("first append = %+v, accepted = %v", first, ok)
	}
	if _, ok := c.append(object{"text": strings.Repeat("x", maxLine)}, nil, 0); ok {
		t.Fatal("accepted oversized retained frame")
	}
	cutoff := c.snapshot()
	for i := 0; i < maxSharedHistoryRecords; i++ {
		if _, ok := c.append(object{"text": "next"}, nil, 0); !ok {
			t.Fatal("rejected small frame")
		}
	}
	full := c.snapshot()
	if full.seq != maxSharedHistoryRecords+1 || len(full.history) != maxSharedHistoryRecords ||
		full.history[0].seq != 2 || !full.historyTruncated {
		t.Fatalf("wrong retention at sequence %d, record count %d", full.seq, len(full.history))
	}
	c.state = sharedState{operation: "active"}
	transition := c.restart()
	fresh := c.snapshot()
	if transition.id == first.id || transition.id != fresh.id || transition.seq != full.seq+1 ||
		transition.seq != fresh.seq || transition.payload["type"] != "restarted" ||
		len(fresh.history) != 0 || fresh.historyTruncated || fresh.state != (sharedState{}) {
		t.Fatalf("unexpected restart transition or recovery: %+v, %+v", transition, fresh)
	}
	if cutoff.id != first.id || cutoff.seq != 1 || len(cutoff.history) != 1 ||
		cutoff.history[0].seq != 1 || cutoff.history[0].payload["text"] != "first" || cutoff.historyTruncated {
		t.Fatalf("original cutoff changed: %+v", cutoff)
	}
}

const (
	maxSharedHistoryRecords   = session.MaxRecords
	maxSharedHistoryWireBytes = session.MaxWireBytes
)

func openedSharedConversation() sharedConversation { var c sharedConversation; c.Open(); return c }
