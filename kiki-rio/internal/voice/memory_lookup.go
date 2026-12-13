package voice

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"time"
	"unicode/utf8"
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
	source     *memorySource
	generation string
	repository string
	revision   string
}

func (ref memoryReference) valid() bool {
	s := ref.source
	if !s.rootBound() || !s.readable() {
		return false
	}
	// Follow the registered checkout to its recovery store. The original
	// directories can still exist after a linked worktree is retargeted.
	if !s.checkoutBound() {
		return false
	}
	gen, ok := s.recoveryGeneration()
	return ok && gen == ref.generation
}

type memoryLookup struct {
	scope       *memoryScope
	incomplete  bool
	editBlocked bool
	negative    []*memorySource
	refs        map[*memorySource]memoryReference
	registry    *memoryRegistry
	sources     []*memorySource
	left        memoryLimits
	timeLeft    time.Duration
	hits        []memoryHit
	visited     map[*memorySource]bool
}

// Resolve each relevant source once before model input. Git reads keep
// the immutable commit even if the checkout advances during this turn.
type memorySnapshot map[*memorySource]memoryReference

func (r *memoryRegistry) snapshot(parent context.Context, activity string, startup bool) memorySnapshot {
	pins := memorySnapshot{}
	if !r.current() {
		return pins
	}
	ctx, cancel := context.WithTimeout(parent, time.Duration(r.Limits.Millis)*time.Millisecond)
	defer cancel()
	for _, s := range r.Sources {
		if ctx.Err() != nil {
			break
		}
		if !s.readable() || s.common == "" || !startup && s.Activity != "" && s.Activity != activity {
			continue
		}
		gen, ok := s.recoveryGeneration()
		if !ok {
			continue
		}
		rev, err := s.revision(ctx)
		ref := memoryReference{source: s, generation: gen, revision: rev}
		if s.maintainable() {
			if err != nil && s.writeBound() {
				// A failed revision check is not evidence of an empty repository.
				if common, e := s.repository(ctx); e == nil && common == s.common {
					if tip, e := s.localTip(ctx); e == nil && tip == "" {
						err = nil
					}
				}
			}
			ref.repository = s.repositoryKey("")
			if !startup && err == nil && !s.unblocked() {
				ref.reconcileSynced(ctx, "")
				if !s.unblocked() {
					if dest, e := s.destination(ctx); e == nil {
						ref.reconcileSynced(ctx, dest)
					}
				}
			}
		}
		if err == nil && ref.valid() {
			pins[s] = ref
		}
	}
	return pins
}

func (r *memoryRegistry) lookup(activity string) *memoryLookup {
	return r.lookupAt(activity, r.snapshot(context.Background(), activity, false))
}

func (r *memoryRegistry) lookupAt(activity string, pins memorySnapshot) *memoryLookup {
	if !r.current() {
		return nil
	}
	m := &memoryLookup{registry: r, refs: pins, left: r.Limits, timeLeft: time.Duration(r.Limits.Millis) * time.Millisecond, visited: make(map[*memorySource]bool)}
	for _, s := range r.Sources {
		if s.Disabled || s.Activity != activity {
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
	return s.readable() && (s.common == "" || ok && (s.Kind == "directory" || ref.revision != "") && ref.valid())
}

func (m *memoryLookup) version(ctx context.Context, s *memorySource) (string, error) {
	if !m.eligible(s) {
		return "", errMemory
	}
	if s.Kind == "directory" {
		return s.revision(ctx)
	}
	// Validate the registered store without resolving the moving ref.
	if common, err := s.repository(ctx); err != nil || common != s.common || !s.checkoutBound() {
		return "", errMemory
	}
	return m.refs[s].revision, nil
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
		return p, decodeMemory(args, &struct{}{})
	case "memory_search":
		var a struct {
			Query  string
			Source json.RawMessage
		}
		if !decodeMemory(args, &a) || strings.TrimSpace(a.Query) == "" || len(a.Query) > m.left.Query {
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
		if !decodeMemory(args, &a) || a.Match < 1 || a.Match > len(m.hits) {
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
		if !m.eligible(src) {
			return object{"error": "stale"}
		}
		rev, err := m.version(ctx, src)
		stale := object{"error": "stale"}
		if err != nil || src.generation != h.Generation || rev != "" && rev != h.Version {
			m.hits[h.Match-1] = memoryHit{}
			return stale
		}
		b, version, err := src.document(ctx, h.Path, rev, m.left.Scan)
		m.left.Scan -= len(b)
		if err == errScanLimit {
			m.left.Scan = 0
		}
		if err != nil {
			return object{"partial": true, "error": "unavailable"}
		}
		if current, e := m.version(ctx, src); e != nil || current != rev || version != h.Version {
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
			if !s.permits(path) {
				return nil
			}
			b, version, err := s.document(ctx, path, rev, m.left.Scan)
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
				remaining -= memorySize(hit) + 1
				if remaining < 0 || m.left.Hits == 0 {
					return errMemory
				}
				m.left.Hits--
				m.hits = append(m.hits, hit)
			}
			return nil
		})
		if err != nil {
			partial = true
		}
		if now, e := m.version(ctx, s); e != nil || now != rev {
			m.hits = m.hits[:prior]
			partial = true
		} else if err == nil && complete && len(m.hits) == prior && s.common != "" {
			m.negative = append(m.negative, s)
		}
	}
	out := object{"matches": append([]memoryHit{}, m.hits[start:]...)}
	if partial || !found {
		out["partial"] = true
	}
	return out
}

func (m *memoryLookup) enumerate(ctx context.Context, s *memorySource, rev string, visit func(string) error) error {
	if !m.registry.current() || m.left.Entries <= 0 || m.left.Scan <= 0 {
		return errMemory
	}
	if rev != "" {
		args := []string{"ls-tree", "-r", "-z", "--name-only", rev, "--"}
		if s.Prefix != "" {
			args = append(args, s.Prefix+"/")
		}
		paths, err := s.git(ctx, m.left.Scan, args...)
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
	root, err := os.OpenRoot(s.Root)
	if err != nil {
		return err
	}
	defer root.Close()
	var walk func(string) error
	walk = func(dir string) error {
		if ctx.Err() != nil {
			return ctx.Err()
		}
		f, err := root.Open(dir)
		if err != nil {
			return err
		}
		defer f.Close()
		if insideFeedback(filepath.Join(s.Root, dir)) {
			return nil
		}
		for {
			if ctx.Err() != nil {
				return ctx.Err()
			}
			if !m.registry.current() {
				return errMemory
			}
			entries, err := f.ReadDir(1)
			if err == io.EOF {
				return nil
			}
			if err != nil || ctx.Err() != nil || m.left.Entries == 0 || m.left.Scan <= 0 {
				return errMemory
			}
			m.left.Entries--
			e := entries[0]
			path := filepath.ToSlash(filepath.Join(dir, e.Name()))
			if e.Type()&fs.ModeSymlink != 0 || !memoryPath(path) {
				continue
			}
			if e.IsDir() {
				if _, e := root.Lstat(filepath.Join(path, ".git")); !os.IsNotExist(e) {
					continue
				}
				if s.Prefix != "" && path != s.Prefix && !strings.HasPrefix(path, s.Prefix+"/") && !strings.HasPrefix(s.Prefix, path+"/") {
					continue
				}
				if err := walk(path); err != nil {
					return err
				}
			} else if err := visit(path); err != nil {
				return err
			}
		}
	}
	return walk(".")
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
			if m.eligible(h.source) {
				m.retain(h.source)
				m.hits[h.Match-1] = h
				kept = append(kept, h)
			}
		}
		verified = kept
		if m.scope != nil && m.scope.activity == "" {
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
	versions := map[string]string{}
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
		if !m.eligible(s) || !s.permits(h.Path) {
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
		version := rev
		if rev == "" {
			key := s.ID + "/" + h.Path
			version, ok = versions[key]
			if !ok {
				if m.left.Scan <= 0 {
					return partial()
				}
				data, current, err := s.document(ctx, h.Path, rev, m.left.Scan)
				m.left.Scan -= len(data)
				if err == errScanLimit || ctx.Err() != nil {
					return partial()
				}
				if err != nil {
					continue
				}
				version = current
				versions[key] = version
			}
		}
		if version == h.Version {
			if !search {
				m.retain(s)
				if m.scope != nil && m.scope.activity == "" {
					m.scope.rememberTargets([]memoryHit{h})
				}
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
