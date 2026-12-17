package voice

import (
	"bytes"
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

type memoryHit struct {
	Match      int    `json:"match"`
	Target     string `json:"target,omitempty"`
	Source     string `json:"source"`
	Generation string `json:"generation"`
	Path       string `json:"path"`
	Version    string `json:"version"`
	Title      string `json:"title"`
	Section    string `json:"section"`
	First      int    `json:"first"`
	Last       int    `json:"last"`
	source     *memorySource
}

type memoryReference struct {
	pending    *primaryWithdrawal
	source     *memorySource
	generation string
	repository string
	branch     string
	revision   string
}

func (ref memoryReference) valid() bool {
	s := ref.source
	if ref.branch != "" && ref.branch != s.Branch || !s.rootBound() || !s.readable() {
		return false
	}
	// Follow the registered checkout to its recovery store. The original
	// directories can still exist after a linked worktree is retargeted.
	if !s.checkoutBound() {
		return false
	}
	if ref.pending != nil {
		if active, err := s.withdrawalState(); err != nil || active != *ref.pending {
			return false
		}
	}
	gen, ok := s.recoveryGeneration()
	return ok && gen == ref.generation
}

// Repository observations are separate from admission, search budgets and
// the independent delivery check. A nil reader uses the registered checkout.
type lookupReader interface {
	version(context.Context, *memorySource, string) (string, error)
	paths(context.Context, *memorySource, string, int) ([]byte, error)
	document(context.Context, *memorySource, string, string, int) ([]byte, string, error)
}

type memoryLookup struct {
	reader      lookupReader
	scope       *memoryScope
	incomplete  bool
	editBlocked bool
	negative    []*memorySource
	refs        map[*memorySource]memoryReference
	registry    *memoryRegistry
	sources     []*memorySource
	left        sources.Limits
	timeLeft    time.Duration
	hits        []memoryHit
	visited     map[*memorySource]bool
}

// Pin each relevant baseline before model input. Git reads keep
// the immutable commit even if the checkout advances during this turn.
type memorySnapshot map[*memorySource]memoryReference

func (r *memoryRegistry) snapshot(parent context.Context, activity string) memorySnapshot {
	if r == nil {
		return memorySnapshot{}
	}
	return r.snapshotSources(parent, activity, r.Sources)
}

func (r *memoryRegistry) snapshotSources(parent context.Context, activity string, sources []*memorySource) memorySnapshot {
	pins := memorySnapshot{}
	if !r.current() {
		return pins
	}
	ctx, cancel := context.WithTimeout(parent, time.Duration(r.Limits.Millis)*time.Millisecond)
	defer cancel()
	for _, s := range sources {
		if ctx.Err() != nil {
			break
		}
		if !s.readable() || !s.rootBound() || !s.checkoutBound() || s.Activity != "" && s.Activity != activity {
			continue
		}
		gen, ok := s.recoveryGeneration()
		if !ok {
			continue
		}
		base := s.baseline.Load()
		if base == nil || base.commit == "" && !s.maintainable() {
			continue
		}
		store, ok := s.storeGeneration()
		if !ok {
			continue
		}
		ref := memoryReference{source: s, generation: gen, revision: base.commit, branch: s.Branch}
		if store != base.store {
			// Only the successor uses the pending exception. A failed write
			// leaves existing references and their Activity scopes unchanged.
			if base.pending == nil || store != base.next {
				continue
			}
			ref.pending = base.pending
		}
		if base.commit != "" && s.verifyCommit(ctx, base.commit) != nil {
			continue
		}
		if s.maintainable() {
			ref.repository = s.repositoryKey("")
		}
		if ref.valid() {
			pins[s] = ref
		}
	}
	return pins
}

func (r *memoryRegistry) lookup(activity string) *memoryLookup {
	return r.lookupAt(activity, r.snapshot(context.Background(), activity))
}

func (r *memoryRegistry) lookupAt(activity string, pins memorySnapshot) *memoryLookup {
	if !r.current() {
		return nil
	}
	m := &memoryLookup{registry: r, refs: pins, left: r.Limits, timeLeft: time.Duration(r.Limits.Millis) * time.Millisecond, visited: make(map[*memorySource]bool)}
	for _, s := range r.Sources {
		if s.Disabled || s.Kind != "primary" && s.Activity != activity {
			continue
		}
		if !s.readable() {
			// Preserve coverage, but never offer the held registration.
			m.incomplete = true
			continue
		}
		m.sources = append(m.sources, s)
	}
	if len(m.sources) == 0 {
		return nil
	}
	return m
}

func (m *memoryLookup) eligible(s *memorySource) bool {
	ref, ok := m.refs[s]
	return s.readable() && ok && ref.revision != "" && ref.valid()
}

func (m *memoryLookup) version(ctx context.Context, s *memorySource) (string, error) {
	if !m.eligible(s) {
		return "", errMemory
	}
	if m.reader != nil {
		return m.reader.version(ctx, s, m.refs[s].revision)
	}
	// Validate the registered store without resolving the moving ref.
	if common, err := s.repository(ctx); err != nil || common != s.common || !s.checkoutBound() {
		return "", errMemory
	}
	rev := m.refs[s].revision
	return rev, s.verifyCommit(ctx, rev)
}

func (m *memoryLookup) visit(s *memorySource) bool {
	if !m.visited[s] {
		if m.left.Sources == 0 {
			return false
		}
		m.left.Sources--
		m.visited[s] = true
	}
	return true
}

func (m *memoryLookup) available() bool {
	return m != nil && m.left.Calls > 0 && m.left.Output >= 32 && m.timeLeft > 0
}

func (m *memoryLookup) call(parent context.Context, name, args string) object {
	if parent.Err() != nil || !m.available() || !m.registry.current() {
		return object{"partial": true}
	}
	m.left.Calls--
	start := time.Now()
	ctx, cancel := context.WithTimeout(parent, m.timeLeft)
	defer cancel()
	m.negative = nil
	before := len(m.hits)
	result := m.run(ctx, name, []byte(args))
	m.timeLeft -= time.Since(start)
	if ctx.Err() != nil || !m.registry.current() {
		result = object{"partial": true}
		m.hits = m.hits[:before]
	}
	size := memorySize(result)
	if size > m.left.Output {
		result = object{"partial": true}
		m.hits = m.hits[:before]
		size = memorySize(result)
	}
	m.left.Output -= size
	return result
}

func memorySize(v any) int { b, _ := json.Marshal(v); return len(b) }

// A memoryProposal resolves turn-local arguments without touching a source.
// An omitted optional argument may use its default. An explicit null,
// empty source ID or zero line must never widen the requested scope.
type memoryProposal struct {
	operation string
	target    string
	query     string
	hit       memoryHit
}

func (m *memoryLookup) proposal(name string, args []byte) (memoryProposal, bool) {
	p := memoryProposal{operation: name}
	switch name {
	case "memory_list":
		return p, sources.Decode(args, &struct{}{})
	case "memory_search":
		var a struct {
			Query  string
			Source json.RawMessage
		}
		if !sources.Decode(args, &a) || strings.TrimSpace(a.Query) == "" || len(a.Query) > m.left.Query {
			return p, false
		}
		p.query = strings.ToLower(a.Query)
		if a.Source == nil {
			return p, true
		}
		if json.Unmarshal(a.Source, &p.target) != nil || p.target == "" {
			return p, false
		}
		for _, source := range m.sources {
			if source.ID == p.target {
				return p, true
			}
		}
	case "memory_read":
		var a struct {
			Match       int
			First, Last json.RawMessage
		}
		if !sources.Decode(args, &a) || a.Match < 1 || a.Match > len(m.hits) {
			return p, false
		}
		h := m.hits[a.Match-1]
		if h.source == nil || h.Match != a.Match {
			return p, false
		}
		p.target, p.hit = h.Source, h
		line := func(raw json.RawMessage, dst *int) bool {
			if raw == nil {
				return true
			}
			*dst = 0
			return json.Unmarshal(raw, dst) == nil && *dst >= h.First && *dst <= h.Last
		}
		ok := line(a.First, &p.hit.First) && line(a.Last, &p.hit.Last) && p.hit.First <= p.hit.Last
		return p, ok
	}
	return p, false
}

func (m *memoryLookup) run(ctx context.Context, name string, args []byte) object {
	p, ok := m.proposal(name, args)
	if !ok {
		return object{"error": "invalid"}
	}
	switch p.operation {
	case "memory_list":
		sources := []object{}
		partial := m.incomplete
		for _, s := range m.sources {
			if !m.visit(s) {
				return object{"sources": sources, "partial": true}
			}
			if !m.eligible(s) {
				partial = true
				continue
			}
			entry := object{"source": s.ID, "generation": s.generation}
			if memorySize(sources)+memorySize(entry)+32 > m.left.Output {
				return object{"sources": sources, "partial": true}
			}
			sources = append(sources, entry)
		}
		if partial {
			return object{"sources": sources, "partial": true}
		}
		return object{"sources": sources}
	case "memory_search":
		return m.search(ctx, p.target, p.query)
	case "memory_read":
		h := p.hit
		src := h.source
		if !m.eligible(src) || src.excluded(h.Path) {
			return object{"error": "stale"}
		}
		rev, err := m.version(ctx, src)
		stale := object{"error": "stale"}
		if err != nil || src.generation != h.Generation || rev != h.Version {
			m.hits[h.Match-1] = memoryHit{}
			return stale
		}
		b, version, err := m.document(ctx, src, h.Path, rev)
		m.left.Scan -= len(b)
		if err == errScanLimit {
			m.left.Scan = 0
		}
		if err != nil {
			return object{"partial": true, "error": "unavailable"}
		}
		if current, e := m.version(ctx, src); e != nil || current != rev || version != h.Version || src.excluded(h.Path) {
			m.hits[h.Match-1] = memoryHit{}
			return stale
		}
		if original := m.hits[h.Match-1]; h.Target != "" && (h.First != original.First || h.Last != original.Last) {
			h.Target = newConversationID()
		}
		lines := strings.Split(string(b), "\n")
		return object{"citation": h, "text": strings.Join(lines[h.First-1:h.Last], "\n")}
	}
	return object{"error": "invalid"}
}

func (m *memoryLookup) search(ctx context.Context, id, query string) object {
	start := len(m.hits)
	partial, found := id == "" && m.incomplete, false
	remaining := m.left.Output - 48
	for _, s := range m.sources {
		if ctx.Err() != nil {
			partial = true
			break
		}
		if id != "" && s.ID != id {
			continue
		}
		if !m.visit(s) || m.left.Hits == 0 || remaining <= 0 {
			partial = true
			break
		}
		found = true
		if !m.eligible(s) {
			partial = true
			continue
		}
		rev, err := m.version(ctx, s)
		if err != nil {
			partial = true
			continue
		}
		complete := true
		prior := len(m.hits)
		err = m.enumerate(ctx, s, rev, func(path string) error {
			if !s.permits(path) || s.excluded(path) {
				return nil
			}
			b, version, err := m.document(ctx, s, path, rev)
			m.left.Scan -= len(b)
			if err == errScanLimit {
				m.left.Scan = 0
				return err
			}
			if err != nil || !utf8.Valid(b) {
				complete = false
				partial = true
				return nil
			}
			return m.matchDocument(ctx, s, path, version, query, b, &remaining)
		})
		if err != nil {
			partial = true
		}
		if now, e := m.version(ctx, s); e != nil || now != rev {
			m.hits = m.hits[:prior]
			partial = true
		} else if err == nil && complete && len(m.hits) == prior {
			m.negative = append(m.negative, s)
		}
	}
	out := object{"matches": append([]memoryHit{}, m.hits[start:]...)}
	if partial || !found {
		out["partial"] = true
	}
	return out
}

func (m *memoryLookup) matchDocument(ctx context.Context, s *memorySource, path, version, query string, b []byte, remaining *int) error {
	title, section := filepath.Base(path), ""
	lines := strings.Split(strings.TrimSuffix(string(b), "\n"), "\n")
	for idx, raw := range lines {
		if ctx.Err() != nil {
			return ctx.Err()
		}
		line := idx + 1
		text := strings.TrimSpace(raw)
		if strings.HasPrefix(text, "# ") {
			title = strings.TrimSpace(text[2:])
			section = ""
		} else if strings.HasPrefix(text, "##") {
			section = strings.TrimSpace(strings.TrimLeft(text, "#"))
		}
		if !strings.Contains(strings.ToLower(text), query) {
			continue
		}
		hit := memoryHit{Match: len(m.hits) + 1, Source: s.ID, Generation: s.generation, Path: path, Version: version, Title: title, Section: section, First: line, Last: line, source: s}
		if s.maintainable() {
			hit.Target = newConversationID()
		}
		if strings.HasPrefix(text, "#") {
			for hit.Last < len(lines) && !strings.HasPrefix(strings.TrimSpace(lines[hit.Last]), "#") {
				hit.Last++
			}
		}
		*remaining -= memorySize(hit) + 1
		if *remaining < 0 || m.left.Hits == 0 {
			return errMemory
		}
		m.left.Hits--
		m.hits = append(m.hits, hit)
	}
	return nil
}

func (m *memoryLookup) document(ctx context.Context, s *memorySource, path, rev string) ([]byte, string, error) {
	if m.reader != nil {
		return m.reader.document(ctx, s, path, rev, m.left.Scan)
	}
	return s.document(ctx, path, rev, m.left.Scan)
}

func (m *memoryLookup) enumerate(ctx context.Context, s *memorySource, rev string, visit func(string) error) error {
	if !m.registry.current() || m.left.Entries <= 0 || m.left.Scan <= 0 {
		return errMemory
	}
	if rev == "" {
		return errMemory
	}
	var paths []byte
	var err error
	if m.reader != nil {
		paths, err = m.reader.paths(ctx, s, rev, m.left.Scan)
	} else {
		paths, err = s.git(ctx, m.left.Scan, "ls-tree", "-r", "-z", "--name-only", rev, "--")
	}
	if err == errScanLimit {
		m.left.Scan = 0
	}
	if err != nil {
		return err
	}
	m.left.Scan -= len(paths)
	for path := range bytes.SplitSeq(paths, []byte{0}) {
		if len(path) == 0 {
			continue
		}
		if m.left.Entries == 0 || m.left.Scan <= 0 || ctx.Err() != nil {
			return errMemory
		}
		m.left.Entries--
		if err := visit(string(path)); err != nil {
			return err
		}
	}
	return nil
}

// The writer can be delayed after the lookup worker returns. Validate
// the exact versions in this reply immediately before model input.
func (m *memoryLookup) verifyReply(parent context.Context, result object) bool {
	// A complete search can become partial at delivery. Keep independent
	// reads available without letting later reads restore edit eligibility.
	defer func() {
		if result["partial"] == true || result["error"] != nil {
			m.editBlocked = true
		}
	}()
	if !m.registry.current() {
		clear(result)
		return false
	}
	start := time.Now()
	ctx, cancel := context.WithTimeout(parent, m.timeLeft)
	defer cancel()
	defer func() { m.timeLeft -= time.Since(start) }()
	if listed, ok := result["sources"].([]object); ok {
		valid := listed[:0]
		for _, entry := range listed {
			for _, s := range m.sources {
				if entry["source"] == s.ID && entry["generation"] == s.generation && m.eligible(s) {
					m.retain(s)
					valid = append(valid, entry)
					break
				}
			}
		}
		if len(valid) != len(listed) {
			result["sources"] = valid
			result["partial"] = true
		}
	}
	hits, search := result["matches"].([]memoryHit)
	var verified []memoryHit
	// Install dependencies after the last slow check. A newly offline
	// source must not cancel a reply that still has independent hits.
	finishSearch := func() {
		for _, s := range m.negative {
			if m.eligible(s) {
				m.retain(s)
			} else {
				result["partial"] = true
			}
		}
		kept := verified[:0]
		for _, h := range verified {
			if m.eligible(h.source) && !h.source.excluded(h.Path) {
				m.retain(h.source)
				m.hits[h.Match-1] = h
				kept = append(kept, h)
			}
		}
		verified = kept
		if m.scope != nil {
			m.scope.rememberTargets(verified)
		}
	}
	partial := func() bool {
		if search {
			finishSearch()
		}
		clear(result)
		if search && len(verified) > 0 {
			result["matches"] = verified
		}
		result["partial"] = true
		m.timeLeft = 0
		return parent.Err() == nil && m.registry.current()
	}
	if h, ok := result["citation"].(memoryHit); ok {
		if h.Match < 1 || h.Match > len(m.hits) || m.hits[h.Match-1].source != h.source {
			return false
		}
		hits = []memoryHit{h}
	}
	revisions := map[*memorySource]string{}
	// Match numbers are stable. Only restore slots actually included in
	// the verified search response, including a budget-limited prefix.
	if search {
		for _, h := range hits {
			if h.Match < 1 || h.Match > len(m.hits) || m.hits[h.Match-1] != h {
				return false
			}
			m.hits[h.Match-1] = memoryHit{}
		}
	}
	verified = hits[:0]
	for _, h := range hits {
		s := h.source
		if s == nil || h.Generation != s.generation {
			clear(result)
			return false
		}
		if !m.eligible(s) || !s.permits(h.Path) || s.excluded(h.Path) {
			if search {
				continue
			}
			clear(result)
			return false
		}
		rev, ok := revisions[s]
		if !ok {
			var err error
			rev, err = m.version(ctx, s)
			if ctx.Err() != nil {
				return partial()
			}
			if err != nil {
				continue
			}
			revisions[s] = rev
		}
		if rev == h.Version {
			if !search {
				m.retain(s)
				if m.scope != nil {
					m.scope.rememberTargets([]memoryHit{h})
				}
			}
			if m.scope != nil {
				m.scope.retainDocument(h)
			}
			verified = append(verified, h)
		}
	}
	if ctx.Err() != nil {
		return partial()
	}
	if search {
		finishSearch()
	}
	if len(verified) != len(hits) {
		clear(result)
		if search {
			result["matches"] = verified
			result["partial"] = true
		} else {
			m.hits[hits[0].Match-1] = memoryHit{}
			result["error"] = "stale"
		}
	}
	return m.registry.current()
}
