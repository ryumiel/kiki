package voice

import (
	"context"
	"errors"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync/atomic"
	"time"
	"unicode/utf8"
)

type instructionRef struct {
	Source string `json:"source"`
	Path   string `json:"path"`
	Role   string `json:"role"`
}

// The operator binds permission to the target, independently of the
// Activity's selection. No commit is part of this approval.
func (s *memorySource) instructionTarget(ref instructionRef) (string, error) {
	var ids []string
	for _, path := range []string{s.Root, s.common} {
		dir, err := os.Open(path)
		if err != nil {
			return "", errMemory
		}
		info, err := dir.Stat()
		if err != nil {
			dir.Close()
			return "", errMemory
		}
		id, err := memoryFileID(dir, info)
		dir.Close()
		if err != nil {
			return "", errMemory
		}
		ids = append(ids, id)
	}
	if !s.rootBound() || !s.checkoutBound() {
		return "", errMemory
	}
	return memoryDigest(s.ID, s.configuredRoot, s.Branch, s.Activity, ref.Path, ref.Role, ids[0], ids[1]), nil
}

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
		ref := instructionRef{source, path, "assistant"}
		if !ref.valid() || len(filepath.Base(ref.Path)) <= len(".md") {
			return nil, false
		}
		refs = append(refs, ref)
	}
	return refs, true
}

func (ref instructionRef) valid() bool {
	return isCapabilityID(ref.Source) && portableMemoryPath(ref.Path) && utf8.RuneCountInString(ref.Path) <= 512 && strings.EqualFold(filepath.Ext(ref.Path), ".md") &&
		(ref.Role == "assistant" || ref.Role == "instructor" || ref.Role == "evaluator")
}

func (r *memoryRegistry) instructionSource(activity string, ref instructionRef) (*memorySource, string) {
	src, target := r.instructionBinding(activity, ref)
	if src == nil || !src.permits(ref.Path) || !slices.Contains(src.InstructionTargets, target) {
		return nil, ""
	}
	return src, target
}

// A previously admitted designation survives removal of its use grant.
func (r *memoryRegistry) instructionBinding(activity string, ref instructionRef) (*memorySource, string) {
	if !ref.valid() || (activity == "" || activity == "dcs") && ref.Role != "assistant" {
		return nil, ""
	}
	for _, s := range r.Sources {
		if s.ID != ref.Source || s.Kind != "git" || s.Activity != activity || insideFeedback(s.Root) || !s.rootBound() || !s.checkoutBound() {
			continue
		}
		for _, other := range r.Sources {
			if other.Kind != "primary" || other.Branch != s.Branch {
				continue
			}
			root, _ := os.Stat(other.configuredRoot)
			if root != nil && os.SameFile(root, s.identity) || other.commonInfo != nil && os.SameFile(other.commonInfo, s.commonInfo) {
				return nil, ""
			}
		}
		target, err := s.instructionTarget(ref)
		if err == nil {
			return s, target
		}
	}
	return nil, ""
}

type instructionKey struct{ source, path string }
type instructionDesignation struct {
	instructionRef
	Target string `json:"target"`
}
type instructionDesignations map[string][]instructionDesignation

// Exclusion data is never consulted by the loader to grant access.
func (r *memoryRegistry) designate(activity string, refs []instructionRef) error {
	return r.designateFor(activity, activity, refs)
}

func (r *memoryRegistry) designateFor(owner, activity string, refs []instructionRef) error {
	if r == nil {
		return nil
	}
	current := instructionDesignations{}
	if old := r.designations.Load(); old != nil {
		current = *old
	}
	next := maps.Clone(current)
	var admitted []instructionDesignation
	for _, ref := range refs {
		s, target := r.instructionSource(activity, ref)
		if s == nil {
			for _, d := range current[owner] {
				if d.instructionRef == ref && r.retainedDesignation(activity, d) && !slices.Contains(admitted, d) {
					admitted = append(admitted, d)
				}
			}
			continue
		}
		d := instructionDesignation{ref, target}
		if (s.AllowInstructions || slices.Contains(current[owner], d)) && !slices.Contains(admitted, d) {
			admitted = append(admitted, d)
		}
	}
	if slices.Equal(current[owner], admitted) {
		return nil
	}
	if len(admitted) == 0 {
		delete(next, owner)
	} else {
		next[owner] = admitted
	}
	return r.publishDesignations(current, next)
}

func (r *memoryRegistry) retainedDesignation(activity string, d instructionDesignation) bool {
	if src, target := r.instructionBinding(activity, d.instructionRef); src != nil {
		return target == d.Target
	}
	for _, s := range r.Sources {
		if s.ID == d.Source && s.Kind == "git" && s.Activity == activity && !s.readable() {
			return true
		}
	}
	return false
}

func (r *memoryRegistry) restoreDesignations() error {
	saved, err := r.readDesignations()
	if err != nil {
		return err
	}
	next := instructionDesignations{}
	for owner, items := range saved {
		activity := "dcs"
		if owner == "" {
			activity = ""
		}
		for _, d := range items {
			if owner == "" && !slices.Contains(r.GeneralInstructions, d.instructionRef) {
				continue
			}
			if r.retainedDesignation(activity, d) {
				next[owner] = append(next[owner], d)
			}
		}
	}
	if !maps.EqualFunc(saved, next, slices.Equal[[]instructionDesignation]) {
		if err := r.publishDesignations(saved, next); err != nil {
			return err
		}
	} else {
		r.designations.Store(&next)
	}
	return r.designate("", r.GeneralInstructions)
}

func (r *memoryRegistry) excluded(key instructionKey) bool {
	if all := r.designations.Load(); all != nil {
		for _, refs := range *all {
			for _, ref := range refs {
				if ref.Source == key.source && ref.Path == key.path {
					return true
				}
			}
		}
	}
	return false
}
func (s *memorySource) excluded(path string) bool {
	return s.registry != nil && s.registry.excluded(instructionKey{s.ID, path})
}

func (m *memoryScope) retainDocument(h memoryHit) {
	if h.source.Kind != "git" {
		return
	}
	key := instructionKey{h.source.ID, h.Path}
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
			if m.registry.excluded(key) {
				return false
			}
		}
	}
	return true
}

type instructionSet struct {
	activity string
	refs     []instructionRef
	pins     memorySnapshot
	text     map[string]string
	retired  atomic.Bool
}

var errInstructionPermission = errors.New("required Activity instruction is not authorized")
var errInstructionRead = errors.New("required Activity instruction is missing, unreadable or over budget")

func (r *memoryRegistry) loadInstructions(parent context.Context, activity string, refs []instructionRef) (*instructionSet, error) {
	if len(refs) == 0 {
		return nil, nil
	}
	if !r.current() || len(refs) > 16 {
		return nil, errInstructionPermission
	}
	ctx, cancel := context.WithTimeout(parent, time.Duration(r.Limits.Millis)*time.Millisecond)
	defer cancel()
	var sources []*memorySource
	selected := map[string]*memorySource{}
	for _, ref := range refs {
		source, _ := r.instructionSource(activity, ref)
		if source == nil || !source.AllowInstructions {
			return nil, errInstructionPermission
		}
		if selected[ref.Source] == nil {
			sources = append(sources, source)
			selected[ref.Source] = source
		}
	}
	all := r.snapshotSources(ctx, activity, sources)
	set := &instructionSet{activity: activity, pins: memorySnapshot{}, text: map[string]string{}}
	remaining := r.Limits.Output
	documents := map[instructionKey]string{}
	for _, ref := range refs {
		if slices.Contains(set.refs, ref) {
			continue
		}
		s := selected[ref.Source]
		pin, ok := all[s]
		if !ok || !pin.valid() {
			return nil, errInstructionRead
		}
		key := instructionKey{s.ID, ref.Path}
		text, loaded := documents[key]
		if !loaded {
			body, _, err := s.document(ctx, ref.Path, pin.revision, remaining)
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
		if !pin.valid() || !pin.source.AllowInstructions || pin.source.Disabled {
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
			if pin.source.verifyCommit(ctx, pin.revision) != nil {
				if ctx.Err() == nil && pin.source.registry.current() {
					set.retire()
				}
				return false
			}
		}
	}
	return set.valid()
}

func (set *instructionSet) retire() {
	if set != nil {
		set.retired.Store(true)
	}
}
