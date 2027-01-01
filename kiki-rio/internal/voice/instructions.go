package voice

import (
	"context"
	"errors"
	"path/filepath"
	"slices"
	"strings"
	"sync/atomic"
	"time"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

type instructionRef = sources.InstructionRef

func decodeInstructionRefs(m object) ([]instructionRef, bool) {
	raw, present := m["instruction_refs"]
	if !present {
		return nil, true
	}
	items, ok := raw.([]any)
	if !ok || m["activity_id"] != "dcs" || len(items) == 0 || len(items) > 16 {
		return nil, false
	}
	var refs []instructionRef
	for _, item := range items {
		v, ok := item.(object)
		if !ok || len(v) != 3 || v["role"] != "assistant" {
			return nil, false
		}
		source, _ := v["source"].(string)
		path, _ := v["path"].(string)
		ref := instructionRef{Source: source, Path: path, Role: "assistant"}
		if !ref.Valid() || len(filepath.Base(ref.Path)) <= len(".md") {
			return nil, false
		}
		refs = append(refs, ref)
	}
	return refs, true
}

// Only Rio knows how designation owners map to Activities and roles.
var instructionPolicy = memory.InstructionPolicy{
	StaticDesignations: map[string][]instructionRef{"training": fallonInstructions()},
	ActivityForOwner: func(owner string) string {
		if owner == "" || owner == "training" {
			return owner
		}
		return "dcs"
	},
	AllowsRole: func(activity, role string) bool {
		return role == "assistant" || activity != "" && activity != "dcs"
	},
}

type instructionKey struct{ source, path string }

func (m *memoryScope) retainDocument(h memory.Hit) {
	if h.Origin().Kind != "git" {
		return
	}
	key := instructionKey{h.Origin().ID, h.Path}
	var docs []instructionKey
	if old := m.documents.Load(); old != nil {
		if slices.Contains(*old, key) {
			return
		}
		docs = slices.Clone(*old)
	}
	docs = append(docs, key)
	m.documents.Store(&docs)
}
func (m *memoryScope) documentsVisible() bool {
	if docs := m.documents.Load(); docs != nil {
		for _, key := range *docs {
			if m.registry.Excluded(key.source, key.path) {
				return false
			}
		}
	}
	return true
}

type instructionSet struct {
	remaining int // Result bytes left at admission for required ordinary documents.
	activity  string
	refs      []instructionRef
	pins      memory.Snapshot
	text      map[string]string
	retired   atomic.Bool
}

var errInstructionPermission = errors.New("required Activity instruction is not authorized")
var errInstructionRead = errors.New("required Activity instruction is missing, unreadable or over budget")

func loadInstructions(r *memory.Registry, parent context.Context, activity string, refs []instructionRef) (*instructionSet, error) {
	if len(refs) == 0 {
		return nil, nil
	}
	if !r.IsCurrent() {
		return nil, errInstructionPermission
	}
	return loadPinnedInstructions(r, parent, activity, refs, nil, r.Limits.Output)
}

func loadPinnedInstructions(r *memory.Registry, parent context.Context, activity string, refs []instructionRef, all memory.Snapshot, remaining int) (*instructionSet, error) {
	if len(refs) == 0 {
		return nil, nil
	}
	if !r.IsCurrent() {
		return nil, errInstructionPermission
	}
	ctx, cancel := context.WithTimeout(parent, time.Duration(r.Limits.Millis)*time.Millisecond)
	defer cancel()
	var sources []*memory.Source
	selected := map[string]*memory.Source{}
	for _, ref := range refs {
		source, _ := r.InstructionSource(activity, ref)
		if source == nil || !source.AllowInstructions {
			return nil, errInstructionPermission
		}
		if selected[ref.Source] == nil {
			sources = append(sources, source)
			selected[ref.Source] = source
		}
	}
	if all == nil {
		all = r.SnapshotSources(ctx, activity, sources)
	}
	set := &instructionSet{activity: activity, pins: memory.Snapshot{}, text: map[string]string{}}
	documents := map[instructionKey]string{}
	for _, ref := range refs {
		if slices.Contains(set.refs, ref) {
			continue
		}
		s := selected[ref.Source]
		pin, ok := all[s]
		if !ok || !pin.Valid() {
			return nil, errInstructionRead
		}
		key := instructionKey{s.ID, ref.Path}
		text, loaded := documents[key]
		if !loaded {
			body, _, err := pin.Document(ctx, ref.Path, remaining)
			if err != nil || !utf8.Valid(body) || strings.TrimSpace(string(body)) == "" {
				return nil, errInstructionRead
			}
			text = string(body)
			documents[key] = text
		}
		remaining -= len(text)
		if remaining < 0 {
			return nil, errInstructionRead
		}
		set.pins[s] = pin
		set.refs = append(set.refs, ref)
		set.text[ref.Role] += "\n\n" + text
	}
	if !set.valid() {
		return nil, errInstructionPermission
	}
	set.remaining = remaining
	return set, nil
}

// Apply only the role selected by the caller's admitted definition.
func (set *instructionSet) compose(role, base string) string {
	if set == nil {
		return base
	}
	return base + set.text[role]
}

func (set *instructionSet) valid() bool {
	if set == nil {
		return true
	}
	if set.retired.Load() {
		return false
	}
	for _, pin := range set.pins {
		if !pin.Valid() || !pin.Source().AllowInstructions || pin.Source().Disabled {
			return false
		}
	}
	return true
}

func (set *instructionSet) verify(ctx context.Context) bool {
	if !set.valid() {
		return false
	}
	if set != nil {
		for _, pin := range set.pins {
			if pin.Verify(ctx) != nil {
				if ctx.Err() == nil && pin.Current() {
					set.retire()
				}
				return false
			}
		}
	}
	return set.valid()
}

func (set *instructionSet) pending() bool {
	for _, pin := range set.pins {
		if !pin.Current() {
			return true
		}
	}
	return false
}

// A required binding can fail before Git is consulted or during the
// final validity check. A superseded registry or expired inspection
// cannot establish loss, but neither can undo an explicit retirement.
func (set *instructionSet) verifyRequired(ctx context.Context) error {
	if set.verify(ctx) {
		return nil
	}
	return set.requiredFailure(ctx)
}

func (set *instructionSet) requiredFailure(ctx context.Context) error {
	if !set.retired.Load() && (set.pending() || ctx.Err() != nil) {
		return errInstructionPermission
	}
	return errInstructionRead
}

func (set *instructionSet) retire() {
	if set != nil {
		set.retired.Store(true)
	}
}
