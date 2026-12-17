package memory

import (
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

func TestLookupQueryScope(t *testing.T) {
	s := &Source{SourceRef: &sources.SourceRef{ID: "green"}}
	hit := Hit{Match: 2, Source: s.ID, source: s, Path: "guide.md", First: 3, Last: 5, Target: "citation"}
	m := &Lookup{
		sources: []*Source{s},
		hits:    []Hit{{}, hit},
		left:    sources.Limits{Query: 5, Sources: 1},
		visited: make(map[*Source]bool),
	}
	query := Query{Operation: SearchDocuments, Source: s.ID, Text: "LoBBy"}
	if text, ok := m.resolveSearch(query); !ok || text != "lobby" {
		t.Fatalf("scoped search resolved to %q, accepted=%t", text, ok)
	}
	for _, q := range []Query{
		{Operation: SearchDocuments, Text: "Lobby", Source: "blue"},
		{Operation: SearchDocuments, Text: "Lobby!"},
		{Operation: SearchDocuments, Text: " "},
		{Operation: ReadMatch, Match: 1},
		{Operation: ReadMatch, Match: 3},
		{Operation: ReadMatch, Match: 2, First: 2},
		{Operation: ReadMatch, Match: 2, Last: 6},
		{Operation: ReadMatch, Match: 2, First: 5, Last: 4},
		{},
	} {
		if got := m.run(t.Context(), q); got["error"] != "invalid" {
			t.Errorf("out-of-scope query %+v returned %v", q, got)
		}
	}
	want := hit
	want.First, want.Last = 4, 4
	if got, ok := m.resolveHit(Query{Operation: ReadMatch, Match: 2, First: 4, Last: 4}); !ok || got != want {
		t.Fatalf("narrowed citation %+v, accepted=%t", got, ok)
	}
	if got, ok := m.resolveHit(Query{Operation: ReadMatch, Match: 2}); !ok || got != hit {
		t.Fatalf("original citation changed to %+v, accepted=%t", got, ok)
	}
	if len(m.visited) != 0 || m.left.Sources != 1 {
		t.Fatal("resolving a query visited a repository")
	}
}

func TestJobRejectsInvalidRequestsBeforeStorage(t *testing.T) {
	// A non-Voice caller supplies typed requests directly. No checkout or
	// recovery lock should be needed to reject these operations.
	job := Job{dispatched: "prior"}
	for _, edit := range []Edit{
		{Action: "add", Text: "note", Target: "citation"},
		{Action: "correct", Original: "old", Text: "new", SyncAfterSave: true},
		{Action: "forget", Original: "old", Category: "feedback"},
	} {
		if got := job.Save(t.Context(), edit); got != (ChangeResult{Status: Clarify}) || job.dispatched != "prior" {
			t.Errorf("invalid edit %+v returned %+v with dispatch %q", edit, got, job.dispatched)
		}
	}
	for _, direction := range []string{"", "fetch", "push origin main"} {
		if got := job.Sync(t.Context(), direction); got != Clarify {
			t.Errorf("unsupported transfer %q returned %q", direction, got)
		}
	}
}
