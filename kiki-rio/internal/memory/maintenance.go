package memory

import (
	"context"
	"encoding/json"
	"slices"
	"strconv"
	"strings"
	"unicode/utf8"
)

const observationPath = "memories/observations.md"
const MaintenanceNotes = 8

func PrimaryReference(pins Snapshot) Reference {
	for src, ref := range pins {
		if src.primary != nil && ref.repository != "" && !src.registry.DisableMaintenance {
			return ref
		}
	}
	return Reference{}
}

func (ref Reference) CanSchedule(r *Registry) bool {
	s := ref.source
	return s != nil && s.registry == r && !r.DisableMaintenance && s.Maintainable() && ref.Valid() && ref.repository != ""
}

func (ref Reference) Retains(activity string) bool {
	return slices.Contains(ref.source.registry.RetainActivityOutcomes, activity)
}

func (ref Reference) BeginMaintenance(ctx context.Context) bool {
	if ctx.Err() != nil || !ref.Valid() || ref.source.registry.DisableMaintenance {
		return false
	}
	ref.source.primary.observe("maintenance")
	return true
}

func (ref Reference) MaintenanceTip(ctx context.Context) (Reference, bool) {
	s := ref.source
	tip, err := s.localTip(ctx)
	base := s.baseline.Load()
	if err != nil || base == nil || tip != base.commit || !ref.Valid() || ctx.Err() != nil {
		return Reference{}, false
	}
	ref.revision = tip
	return ref, true
}

func (ref Reference) LocalTip(ctx context.Context) (string, error) { return ref.source.localTip(ctx) }

type Maintenance struct {
	job    Job
	digest string
}

func (ref Reference) Maintenance(evidence []string) Maintenance {
	s := ref.source
	j := Job{source: s, base: ref.revision, generation: ref.generation, repository: ref.repository}
	digest := Digest(evidence...)
	j.id = Digest("maintenance", j.repository, s.Branch, j.base, j.generation, digest)

	return Maintenance{job: j, digest: digest}
}

func (a Maintenance) ID() string { return a.job.id }

func (a Maintenance) Ready(ctx context.Context, prior string) bool {
	return a.job.live(ctx) && (prior == "" || a.confirmPrior(ctx, prior))
}

func (a Maintenance) Save(ctx context.Context, patches []Patch) (string, string) {
	if len(patches) == 0 {
		return Held, ""
	}
	j, digest := a.job, a.digest
	s := j.source
	db, err := s.lockRecovery()
	if err != nil {
		return Held, ""
	}
	defer db.Close()
	if s.repositoryKey("") != j.repository || !j.live(ctx) {
		return Held, ""
	}
	base, err := s.localTip(ctx)
	if err != nil || base != j.base {
		return Held, ""
	}
	old, err := readCandidate(db, j.id)
	if err != nil || old.Job != "" {
		return Held, ""
	}
	status := j.stage(ctx, db, digest, patches[0], false, true, patches[1:]...)
	if status == Committed {
		c, err := readCandidate(db, j.id)
		if err == nil {
			return status, c.Commit
		}
	}
	return status, j.dispatched
}

// Reconcile only the exact automatic commit observed on the local branch.
func (a Maintenance) confirmPrior(ctx context.Context, prior string) bool {
	s := a.job.source
	db, err := s.lockRecovery()
	if err != nil {
		return false
	}
	defer db.Close()
	c, err := readCandidate(db, prior)
	if err != nil || !c.Maintenance || !c.Attempted || c.Commit != a.job.base {
		return false
	}
	return c.Repository == s.repositoryKey("") && (c.Published || c.commitLocal(ctx, s, db) == Committed)
}

// Read only recent Markdown and verified lookup targets at the pinned tip.
// Missing or oversized optional context cannot consume the entire job.
type Passage struct {
	Path     string
	Markdown string
	mode     string
}

func (ref Reference) Documents(ctx context.Context, job string, targets []Hit, room, remaining int) ([]Passage, string, int) {
	s, rev := ref.source, ref.revision
	var docs []Passage
	dest := observationPath
	if rev == "" {
		return docs, dest, remaining
	}
	seen := map[string]bool{}
	w, _ := s.withdrawalState()
	read := func(path string) bool {
		if seen[path] {
			return true
		}
		if len(docs) >= MaintenanceNotes || !s.changePath(path) {
			return false
		}
		meta, err := s.git(ctx, 1024, "ls-tree", "-l", "-z", rev, "--", path)
		if err != nil {
			return false
		}
		if len(meta) == 0 {
			return path == dest && path != w.Path
		}
		fields := strings.Fields(string(meta))
		if len(fields) < 5 || (fields[0] != "100644" && fields[0] != "100755") || fields[2] == w.Original || path == w.Path {
			return false
		}
		size, err := strconv.Atoi(fields[3])
		if err != nil || size < 1 || size > room || size*2 > remaining {
			return false
		}
		data, _, err := s.document(ctx, path, rev, size)
		if err != nil || !utf8.Valid(data) || strings.ContainsRune(string(data), 0) {
			return false
		}
		doc := Passage{path, string(data), fields[0]}
		encoded, _ := json.Marshal(doc)
		if len(encoded)+1 > room || len(encoded)+1+size > remaining {
			return false
		}
		room -= len(encoded) + 1
		remaining -= size
		seen[path] = true
		docs = append(docs, doc)
		return true
	}
	for _, h := range targets {
		if len(docs) >= MaintenanceNotes {
			break
		}
		if h.source == s && h.Version == rev && h.Generation == s.generation && h.Target != "" && s.changePath(h.Path) && !read(h.Path) {
			docs = append(docs, Passage{Path: h.Path})
		}
	}
	if !read(dest) || seen[dest] {
		dest = "memories/" + job + ".md"
	}
	paths, err := s.git(ctx, 4096, "log", "-8", "--no-renames", "--format=", "--name-only", "-z", rev)
	if err == nil {
		for _, path := range strings.Split(string(paths), "\x00") {
			if len(docs) >= MaintenanceNotes {
				break
			}
			if path != "" && path != observationPath {
				read(path)
			}
		}
	}
	return docs, dest, remaining
}

func (ref Reference) NewDocument(ctx context.Context, dest string) (Passage, bool) {
	if ref.revision != "" {
		entry, err := ref.source.git(ctx, 512, "ls-tree", "-z", ref.revision, "--", dest)
		if err != nil || len(entry) > 0 {
			return Passage{}, false
		}
	}
	return Passage{Path: dest, mode: "100644"}, true
}

func (ref Reference) CanEdit(doc Passage) bool { return doc.mode != "" && ref.source.permits(doc.Path) }
func (doc Passage) Replace(body string) Patch  { return Patch{doc.Path, doc.mode, []byte(body)} }
