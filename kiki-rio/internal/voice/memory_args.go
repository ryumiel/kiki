package voice

import (
	"context"
	"encoding/json"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

func parseMemoryEdit(raw string) (memory.Edit, bool) {
	var e memory.Edit
	if len(raw) > 16384 || !utf8.ValidString(raw) || !sources.Decode([]byte(raw), &e) {
		return e, false
	}
	// A JSON null silently becomes the Go zero value. It is neither an
	// omitted option nor an explicit boolean or category.
	var options map[string]json.RawMessage
	if json.Unmarshal([]byte(raw), &options) != nil || string(options["sync_after_save"]) == "null" {
		return e, false
	}
	if _, present := options["category"]; present && e.Category == "" {
		return e, false
	}
	return e, e.Valid()
}

func syncMemory(ctx context.Context, registry *memory.Registry, raw string) object {
	var req struct {
		Action string          `json:"action"`
		Source json.RawMessage `json:"source"`
	}
	var id string
	if len(raw) > 512 || !utf8.ValidString(raw) || !sources.Decode([]byte(raw), &req) ||
		req.Source != nil && (json.Unmarshal(req.Source, &id) != nil || id == "") {
		return object{"status": memory.Clarify}
	}
	results := registry.Sync(ctx, req.Action, id)
	if len(results) == 0 {
		return object{"status": memory.Clarify}
	}
	status := "per_source"
	if len(results) == 1 {
		for _, v := range results {
			status = v
		}
	}
	return object{"status": status, "results": results}
}

func saveMemory(ctx context.Context, job *memory.Job, raw string) object {
	edit, ok := parseMemoryEdit(raw)
	if !ok {
		return object{"status": memory.Clarify}
	}
	outcome := job.Save(ctx, edit)
	result := object{"status": outcome.Status}
	if outcome.SyncStatus != "" {
		result["sync_status"] = outcome.SyncStatus
	}
	return result
}

func memoryQuery(name, raw string) memory.Query {
	args := []byte(raw)
	switch name {
	case "memory_list":
		if sources.Decode(args, &struct{}{}) {
			return memory.Query{Operation: memory.ListSources}
		}
	case "memory_search":
		var a struct {
			Query  string
			Source json.RawMessage
		}
		if !sources.Decode(args, &a) {
			break
		}
		q := memory.Query{Operation: memory.SearchDocuments, Text: a.Query}
		if a.Source != nil && (json.Unmarshal(a.Source, &q.Source) != nil || q.Source == "") {
			break
		}
		return q
	case "memory_read":
		var a struct {
			Match       int
			First, Last json.RawMessage
		}
		if !sources.Decode(args, &a) {
			break
		}
		q := memory.Query{Operation: memory.ReadMatch, Match: a.Match}
		line := func(raw json.RawMessage, dst *int) bool {
			return raw == nil || json.Unmarshal(raw, dst) == nil && *dst > 0
		}
		if line(a.First, &q.First) && line(a.Last, &q.Last) {
			return q
		}
	}
	return memory.Query{}
}
