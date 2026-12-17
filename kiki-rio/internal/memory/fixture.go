package memory

import (
	"context"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
	bolt "go.etcd.io/bbolt"
)

// These helpers support in-process integration tests outside this package.
// Fixture inputs are attached to individual registries and lookups.
func (r *Registry) Lookup(activity string) *Lookup {
	return r.LookupAt(activity, r.Snapshot(context.Background(), activity))
}

func (s *Source) Registry() *Registry { return s.registry }
func (s *Source) Baseline() string {
	if b := s.baseline.Load(); b != nil {
		return b.commit
	}
	return ""
}
func (s *Source) Common() string                   { return s.common }
func (s *Source) Generation() string               { return s.generation }
func (s *Source) WriteGrant() string               { return s.writeGrant() }
func (s *Source) RepositoryKey(dest string) string { return s.repositoryKey(dest) }
func (s *Source) WriteBound() bool                 { return s.writeBound() }
func (s *Source) Permits(path string) bool         { return s.permits(path) }
func (s *Source) Excluded(path string) bool        { return s.excluded(path) }
func (s *Source) WorkingDocument(ctx context.Context, path string, limit int) ([]byte, string, error) {
	return s.workingDocument(ctx, path, limit)
}

func (m *Lookup) Registry() *Registry               { return m.registry }
func (m *Lookup) Hits() []Hit                       { return slices.Clone(m.hits) }
func (m *Lookup) Sources() []*Source                { return slices.Clone(m.sources) }
func (m *Lookup) Pins() Snapshot                    { return maps.Clone(m.refs) }
func (m *Lookup) FixtureReader(reader LookupReader) { m.reader = reader }

func (j *Job) Base() string              { return j.base }
func (j *Job) Source() *Source           { return j.source }
func (j *Job) Lookup() *Lookup           { return j.lookup }
func (j *Job) Generation() string        { return j.generation }
func (j *Job) Repository() string        { return j.repository }
func (ref Reference) Generation() string { return ref.generation }
func (ref Reference) Repository() string { return ref.repository }

func (p Patch) Path() string { return p.path }
func (p Patch) Mode() string { return p.mode }
func (p Patch) Data() []byte { return slices.Clone(p.data) }

func FixtureRevision(ref Reference, revision string) Reference {
	ref.revision = revision
	return ref
}

func FixtureRepository(ref Reference, repository string) Reference {
	ref.repository = repository
	return ref
}

func (s *Source) FixturePin(revision string) (Reference, bool) {
	gen, ok := s.recoveryGeneration()
	ref := Reference{source: s, branch: s.Branch, revision: revision, generation: gen}
	if s.Maintainable() {
		ref.repository = s.repositoryKey("")
	}
	return ref, ok
}

func (s *Source) FixtureCheckpoint(fn func(string)) { s.primary.checkpoint = fn }
func (s *Source) FixtureJournal() (*bolt.DB, error) { return s.lockRecovery() }

func FixtureInstructionTarget(src *Source, ref instructionRef) (string, error) {
	s := *src
	s.configuredRoot = s.Root
	s.common = filepath.Join(s.Root, ".git")
	s.identity, _ = os.Stat(s.Root)
	s.checkoutInfo, s.commonInfo = checkoutIdentity(s.Root)
	return s.instructionTarget(ref)
}

// FixtureRegistry binds fresh temporary directories for decisions that use
// explicit observations instead of reading a checkout.
func FixtureRegistry(name string, policy InstructionPolicy) (*Registry, error) {
	r, err := readRegistrations(name)
	if err != nil {
		return nil, err
	}
	r.allowsRole = policy.AllowsRole
	bound := map[string]bool{}
	for _, s := range r.Sources {
		s.registry = r
		s.common = filepath.Join(s.Root, ".git")
		if !bound[s.common] {
			if err := os.Mkdir(s.common, 0700); err != nil {
				return nil, err
			}
			bound[s.common] = true
		}
		s.identity, err = os.Stat(s.Root)
		if err != nil {
			return nil, err
		}
		s.checkoutInfo, s.commonInfo = checkoutIdentity(s.Root)
		s.baseline = &memoryBinding{root: s.identity, checkout: s.checkoutInfo, common: s.commonInfo}
		if s.Kind == "primary" {
			s.primary = &primaryStore{registry: r, identity: s.commonInfo}
			s.baseline.Store(&memoryBaseline{})
		}
	}
	return r, nil
}

func (m *Lookup) NegativeCount() int                       { return len(m.negative) }
func (m *Lookup) FixtureExhaust()                          { m.left.Calls = 0 }
func (s *Source) FixtureAdopt(oid string) bool             { return s.adopt(oid) }
func (s *Source) FixtureAdvanceGeneration(id string) error { return s.advanceRecoveryGeneration(id) }
func (s *Source) FixtureWithdraw(ctx context.Context, base, path, replacement string) (primaryWithdrawal, error) {
	return s.withdraw(ctx, base, path, replacement)
}
func (s *Source) FixtureReconcile(ctx context.Context, w primaryWithdrawal, confirmed string) error {
	return s.reconcile(ctx, w, confirmed)
}
func (s *Source) FixtureHit(h Hit) Hit { h.source = s; return h }
func (s *Source) FixtureJob() *Job     { return &Job{source: s} }
func (j *Job) FixturePublished()       { j.noCandidate = false }

func FixtureRegistrations(name string) (*Registry, error) { return readRegistrations(name) }

// Reuse the admitted checkout only while both directory identities and the
// previous binding still match. The new file owns its own grant and lifetime.
func (r *Registry) FixtureRebind(original *Source, policy InstructionPolicy) error {
	child := r.Sources[0]
	bound := *original
	bound.SourceRef, bound.registry, bound.generation = child.SourceRef, r, newID()
	if !bound.rootBound() || !bound.checkoutBound() || bound.previousBinding(original.registry) != original.baseline {
		return errMemory
	}
	r.Sources[0] = &bound
	return r.restoreDesignations(policy)
}

func FixtureReceipt(db *bolt.DB, id string) (memoryCandidate, error) { return readCandidate(db, id) }
func (m *Job) FixtureLocalFeedback(ctx context.Context, e Edit) bool {
	m.syncReceipt = "unknown"
	return m.applyEdit(ctx, e) == Committed && m.dispatched != ""
}
func (m *Job) FixtureBlockedReceipt(ctx context.Context, db *bolt.DB) (string, string) {
	return m.syncDirection(ctx, "sync", m.dispatched), m.recordFeedbackSync(db, m.dispatched, "sync_failed")
}

func (s *Source) Unblocked() bool { return s.unblocked() }

func FixturePassage(path, markdown string) Passage {
	return Passage{Path: path, Markdown: markdown, mode: "100644"}
}

func (s *Source) FixtureDestination(ctx context.Context) (string, error) { return s.destination(ctx) }
func FixtureLookup(r *Registry, d time.Duration) *Lookup                 { return &Lookup{registry: r, timeLeft: d} }
func FixtureBindings(r *sources.Registry) *Registry                      { return memoryBindings(r) }
func FixtureCheckout(root string) (os.FileInfo, os.FileInfo)             { return checkoutIdentity(root) }
