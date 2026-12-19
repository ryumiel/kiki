package memory

import (
	"bytes"
	"context"
	"encoding/json"
	"path/filepath"
	"slices"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

type object = map[string]any

type Hit struct {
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
	source     *Source
}

type Reference struct {
	pending    *primaryWithdrawal
	source     *Source
	generation string
	repository string
	branch     string
	revision   string
}

func (ref Reference) Valid() bool {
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
type LookupReader interface {
	Version(context.Context, *Source, string) (string, error)
	Paths(context.Context, *Source, string, int) ([]byte, error)
	Document(context.Context, *Source, string, string, int) ([]byte, string, error)
}

type Lookup struct {
	reader      LookupReader
	incomplete  bool
	editBlocked bool
	negative    []*Source
	refs        map[*Source]Reference
	registry    *Registry
	sources     []*Source
	left        sources.Limits
	timeLeft    time.Duration
	hits        []Hit
	visited     map[*Source]bool
}

// Pin each relevant baseline before model input. Git reads keep
// the immutable commit even if the checkout advances during this turn.
type Snapshot map[*Source]Reference

func (r *Registry) Snapshot(parent context.Context, activity string) Snapshot {
	if r == nil {
		return Snapshot{}
	}
	return r.SnapshotSources(parent, activity, r.Sources)
}

func (r *Registry) SnapshotSources(parent context.Context, activity string, sources []*Source) Snapshot {
	pins := Snapshot{}
	if !r.IsCurrent() {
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
		ref, ok := s.localReference()
		if !ok || ref.revision == "" && !s.Maintainable() {
			continue
		}
		if ref.revision != "" && s.verifyCommit(ctx, ref.revision) != nil {
			continue
		}
		if s.Maintainable() {
			ref.repository = s.repositoryKey("")
		}
		if ref.Valid() {
			pins[s] = ref
		}
	}
	return pins
}

// localReference checks recovery metadata against the pinned revision.
// Callers own registration, Activity and Git verification.
func (s *Source) localReference() (Reference, bool) {
	gen, ok := s.recoveryGeneration()
	if !ok {
		return Reference{}, false
	}
	base := s.baseline.Load()
	if base == nil {
		return Reference{}, false
	}
	store, ok := s.storeGeneration()
	if !ok {
		return Reference{}, false
	}
	ref := Reference{source: s, generation: gen, revision: base.commit, branch: s.Branch}
	if store != base.store {
		// Only the successor uses the pending exception. A failed write
		// leaves existing references and their Activity scopes unchanged.
		if base.pending == nil || store != base.next {
			return Reference{}, false
		}
		ref.pending = base.pending
	}
	return ref, true
}

func (r *Registry) LookupAt(activity string, pins Snapshot) *Lookup {
	if !r.IsCurrent() {
		return nil
	}
	m := &Lookup{registry: r, refs: pins, left: r.Limits, timeLeft: time.Duration(r.Limits.Millis) * time.Millisecond, visited: make(map[*Source]bool)}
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

func (m *Lookup) eligible(s *Source) bool {
	ref, ok := m.refs[s]
	return s.readable() && ok && ref.revision != "" && ref.Valid()
}

func (m *Lookup) version(ctx context.Context, s *Source) (string, error) {
	if !m.eligible(s) {
		return "", errMemory
	}
	if m.reader != nil {
		return m.reader.Version(ctx, s, m.refs[s].revision)
	}
	// Validate the registered store without resolving the moving ref.
	if common, err := s.repository(ctx); err != nil || common != s.common || !s.checkoutBound() {
		return "", errMemory
	}
	rev := m.refs[s].revision
	return rev, s.verifyCommit(ctx, rev)
}

func (m *Lookup) visit(s *Source) bool {
	if !m.visited[s] {
		if m.left.Sources == 0 {
			return false
		}
		m.left.Sources--
		m.visited[s] = true
	}
	return true
}

func (m *Lookup) Available() bool {
	return m != nil && m.left.Calls > 0 && m.left.Output >= 32 && m.timeLeft > 0
}

func (m *Lookup) Read(parent context.Context, q Query) object {
	if parent.Err() != nil || !m.Available() || !m.registry.IsCurrent() {
		return object{"partial": true}
	}
	m.left.Calls--
	start := time.Now()
	ctx, cancel := context.WithTimeout(parent, m.timeLeft)
	defer cancel()
	m.negative = nil
	before := len(m.hits)
	result := m.run(ctx, q)
	m.timeLeft -= time.Since(start)
	if ctx.Err() != nil || !m.registry.IsCurrent() {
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

// QueryKind is independent of the tool names used by the caller.
// The zero value rejects invalid input through the normal lookup budget.
type QueryKind uint8

const (
	ListSources QueryKind = iota + 1
	SearchDocuments
	ReadMatch
)

// Query contains decoded read arguments. Match and line bounds are
// resolved against this lookup's own verified results.
type Query struct {
	Operation          QueryKind
	Source, Text       string
	Match, First, Last int
}

// Resolve scope from turn-local data before visiting any repository.
// A source omitted from this lookup cannot be selected by name.
func (m *Lookup) resolveSearch(q Query) (string, bool) {
	if strings.TrimSpace(q.Text) == "" || len(q.Text) > m.left.Query {
		return "", false
	}
	if q.Source == "" {
		return strings.ToLower(q.Text), true
	}
	for _, s := range m.sources {
		if s.ID == q.Source {
			return strings.ToLower(q.Text), true
		}
	}
	return "", false
}

// Narrow a copy so later reads still use the original citation bounds.
// Delivery checks may have cleared a match without renumbering later hits.
func (m *Lookup) resolveHit(q Query) (Hit, bool) {
	if q.Match < 1 || q.Match > len(m.hits) {
		return Hit{}, false
	}
	h := m.hits[q.Match-1]
	if h.source == nil || h.Match != q.Match {
		return Hit{}, false
	}
	first, last := h.First, h.Last
	if q.First != 0 {
		h.First = q.First
	}
	if q.Last != 0 {
		h.Last = q.Last
	}
	if h.First < first || h.Last > last || h.First > h.Last {
		return Hit{}, false
	}
	return h, true
}

func (m *Lookup) run(ctx context.Context, q Query) object {
	switch q.Operation {
	case ListSources:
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
	case SearchDocuments:
		query, ok := m.resolveSearch(q)
		if !ok {
			return object{"error": "invalid"}
		}
		return m.search(ctx, q.Source, query)
	case ReadMatch:
		h, ok := m.resolveHit(q)
		if !ok {
			return object{"error": "invalid"}
		}
		src := h.source
		if !m.eligible(src) || src.excluded(h.Path) {
			return object{"error": "stale"}
		}
		rev, err := m.version(ctx, src)
		stale := object{"error": "stale"}
		if err != nil || src.generation != h.Generation || rev != h.Version {
			m.hits[h.Match-1] = Hit{}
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
			m.hits[h.Match-1] = Hit{}
			return stale
		}
		if original := m.hits[h.Match-1]; h.Target != "" && (h.First != original.First || h.Last != original.Last) {
			h.Target = newID()
		}
		lines := strings.Split(string(b), "\n")
		return object{"citation": h, "text": strings.Join(lines[h.First-1:h.Last], "\n")}
	}
	return object{"error": "invalid"}
}

func (m *Lookup) search(ctx context.Context, id, query string) object {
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
	out := object{"matches": append([]Hit{}, m.hits[start:]...)}
	if partial || !found {
		out["partial"] = true
	}
	return out
}

func (m *Lookup) matchDocument(ctx context.Context, s *Source, path, version, query string, b []byte, remaining *int) error {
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
		hit := Hit{Match: len(m.hits) + 1, Source: s.ID, Generation: s.generation, Path: path, Version: version, Title: title, Section: section, First: line, Last: line, source: s}
		if s.Maintainable() {
			hit.Target = newID()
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

func (m *Lookup) document(ctx context.Context, s *Source, path, rev string) ([]byte, string, error) {
	if m.reader != nil {
		return m.reader.Document(ctx, s, path, rev, m.left.Scan)
	}
	return s.document(ctx, path, rev, m.left.Scan)
}

func (m *Lookup) enumerate(ctx context.Context, s *Source, rev string, visit func(string) error) error {
	if !m.registry.IsCurrent() || m.left.Entries <= 0 || m.left.Scan <= 0 {
		return errMemory
	}
	if rev == "" {
		return errMemory
	}
	var paths []byte
	var err error
	if m.reader != nil {
		paths, err = m.reader.Paths(ctx, s, rev, m.left.Scan)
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
func (m *Lookup) VerifyReply(parent context.Context, result object, evidence *Evidence) bool {
	// A complete search can become partial at delivery. Keep independent
	// reads available without letting later reads restore edit eligibility.
	defer func() {
		if result["partial"] == true || result["error"] != nil {
			m.editBlocked = true
		}
	}()
	if !m.registry.IsCurrent() {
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
					evidence.retain(m.refs[s])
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
	hits, search := result["matches"].([]Hit)
	var verified []Hit
	// Install dependencies after the last slow check. A newly offline
	// source must not cancel a reply that still has independent hits.
	finishSearch := func() {
		for _, s := range m.negative {
			if m.eligible(s) {
				evidence.retain(m.refs[s])
			} else {
				result["partial"] = true
			}
		}
		kept := verified[:0]
		for _, h := range verified {
			if m.eligible(h.source) && !h.source.excluded(h.Path) {
				evidence.retain(m.refs[h.source])
				m.hits[h.Match-1] = h
				kept = append(kept, h)
			}
		}
		verified = kept
		if evidence != nil {
			evidence.Targets = verified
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
		return parent.Err() == nil && m.registry.IsCurrent()
	}
	if h, ok := result["citation"].(Hit); ok {
		if h.Match < 1 || h.Match > len(m.hits) || m.hits[h.Match-1].source != h.source {
			return false
		}
		hits = []Hit{h}
	}
	revisions := map[*Source]string{}
	// Match numbers are stable. Only restore slots actually included in
	// the verified search response, including a budget-limited prefix.
	if search {
		for _, h := range hits {
			if h.Match < 1 || h.Match > len(m.hits) || m.hits[h.Match-1] != h {
				return false
			}
			m.hits[h.Match-1] = Hit{}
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
				evidence.retain(m.refs[s])
				if evidence != nil {
					evidence.Targets = []Hit{h}
				}
			}
			if evidence != nil {
				evidence.Documents = append(evidence.Documents, h)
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
			m.hits[hits[0].Match-1] = Hit{}
			result["error"] = "stale"
		}
	}
	return m.registry.IsCurrent()
}

// Evidence is collected at delivery, after sources and citations are
// rechecked. The caller decides which request lifetime retains it.
type Evidence struct {
	References         []Reference
	Targets, Documents []Hit
}

func (e *Evidence) retain(ref Reference) {
	if e != nil && !slices.Contains(e.References, ref) {
		e.References = append(e.References, ref)
	}
}

func (h Hit) Origin() *Source              { return h.source }
func (m *Lookup) EditBlocked() bool        { return m.editBlocked }
func (m *Lookup) MaintenanceEnabled() bool { return !m.registry.DisableMaintenance }
func (ref Reference) Source() *Source      { return ref.source }
func (ref Reference) Revision() string     { return ref.revision }

// MatchesAt compares admission evidence across a known branch advance.
// It does not create a usable pin at a caller-supplied commit.
func (ref Reference) MatchesAt(other Reference, revision string) bool {
	ref.revision = revision
	return ref == other
}

func (ref Reference) Verify(ctx context.Context) error {
	return ref.source.verifyCommit(ctx, ref.revision)
}

func (ref Reference) Current() bool { return ref.source.registry.IsCurrent() }

func (ref Reference) Document(ctx context.Context, path string, limit int) ([]byte, string, error) {
	return ref.source.document(ctx, path, ref.revision, limit)
}
