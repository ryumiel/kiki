package voice

import (
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
)

func TestMemoryQueryArguments(t *testing.T) {
	for _, tc := range []struct {
		name, raw string
		want      memory.Query
	}{
		{"memory_list", `{}`, memory.Query{Operation: memory.ListSources}},
		{"memory_search", `{"query":"Blue"}`, memory.Query{Operation: memory.SearchDocuments, Text: "Blue"}},
		{"memory_search", `{"source":"a","query":"Blue"}`, memory.Query{Operation: memory.SearchDocuments, Source: "a", Text: "Blue"}},
		{"memory_read", `{"match":2}`, memory.Query{Operation: memory.ReadMatch, Match: 2}},
		{"memory_read", `{"match":2,"first":3,"last":4}`, memory.Query{Operation: memory.ReadMatch, Match: 2, First: 3, Last: 4}},
		{"memory_list", `{"source":"a"}`, memory.Query{}},
		{"memory_search", `{"source":null,"query":"Blue"}`, memory.Query{}},
		{"memory_search", `{"source":"","query":"Blue"}`, memory.Query{}},
		{"memory_search", `{"source":"a","source":"b","query":"Blue"}`, memory.Query{}},
		{"memory_read", `{"match":2,"first":null}`, memory.Query{}},
		{"memory_read", `{"match":2,"last":0}`, memory.Query{}},
		{"memory_read", `{"match":2,"path":"guide.md"}`, memory.Query{}},
		{"other", `{}`, memory.Query{}},
	} {
		if got := memoryQuery(tc.name, tc.raw); got != tc.want {
			t.Errorf("%s %s decoded as %+v, want %+v", tc.name, tc.raw, got, tc.want)
		}
	}
}

func TestMemoryEditArguments(t *testing.T) {
	want := memory.Edit{Action: "add", Text: "note", Category: "feedback", SyncAfterSave: true}
	if got, ok := parseMemoryEdit(`{"action":"add","text":"note","category":"feedback","sync_after_save":true}`); !ok || got != want {
		t.Fatalf("explicit save and sync decoded as %+v, accepted=%t", got, ok)
	}
	if got, ok := parseMemoryEdit(`{"action":"add","text":"note"}`); !ok || got != (memory.Edit{Action: "add", Text: "note"}) {
		t.Fatalf("local save decoded as %+v, accepted=%t", got, ok)
	}
	for _, raw := range []string{
		`{"action":"add","text":"note","sync_after_save":null}`,
		`{"action":"add","text":"note","sync_after_save":false,"sync_after_save":true}`,
		`{"action":"add","text":"note","category":""}`,
		`{"action":"add","text":"note","category":null}`,
		`{"action":"forget","original":"note","sync_after_save":true}`,
		`{"action":"correct","original":"old","text":"new","target":"a","heading":"b"}`,
	} {
		if _, ok := parseMemoryEdit(raw); ok {
			t.Errorf("accepted ambiguous or unsupported edit %s", raw)
		}
	}
}
