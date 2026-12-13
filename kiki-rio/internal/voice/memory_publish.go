package voice

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"

	bolt "go.etcd.io/bbolt"
)

const (
	changeHeld      = "held"
	changePending   = "pending"
	changePublished = "published"
	changeClarify   = "clarify"
)

// Journal the proposal and receipt metadata. Git holds the actual bytes. The same
// common-directory lock serializes publication, withdrawal and reconciliation.
type memoryCandidate struct {
	Extra  []struct{ Path, Blob string } `json:",omitempty"`
	Parent string                        `json:",omitempty"`
	// Only the originating live worker may initiate an automatic push.
	Maintenance                                         bool `json:",omitempty"`
	active, started                                     bool
	Job, Evidence, Repository, Branch, Base, Generation string
	Grant, Path, Blob, Proposal, Commit                 string
	Withdrawal                                          *primaryWithdrawal
	Attempted, Published                                bool
}

var changesBucket = []byte("explicit-memory-v1")

func (c memoryCandidate) save(db *bolt.DB) error {
	raw, err := json.Marshal(c)
	if err != nil {
		return err
	}
	return db.Update(func(tx *bolt.Tx) error {
		b, err := tx.CreateBucketIfNotExists(changesBucket)
		if err != nil {
			return err
		}
		// Protect the receipt and dispatch state as well as the proposal.
		record := append([]byte(memoryDigest(string(raw))), raw...)
		if err = b.Put([]byte(c.Job), record); err != nil {
			return err
		}
		active, err := tx.CreateBucketIfNotExists([]byte("pending-publications"))
		if err != nil {
			return err
		}
		if c.Published {
			if err := b.Put(publicationTip(c.Repository, c.Branch), []byte(c.Job)); err != nil {
				return err
			}
		}
		if c.Published && c.Withdrawal == nil || c.Maintenance && !c.Attempted && !c.active {
			return active.Delete([]byte(c.Job))
		}
		return active.Put([]byte(c.Job), []byte{1})
	})
}

func readCandidate(db *bolt.DB, id string) (c memoryCandidate, err error) {
	err = db.View(func(tx *bolt.Tx) error {
		b := tx.Bucket(changesBucket)
		if b == nil || b.Get([]byte(id)) == nil {
			return nil
		}
		record := b.Get([]byte(id))
		if len(record) <= 64 || string(record[:64]) != memoryDigest(string(record[64:])) || json.Unmarshal(record[64:], &c) != nil || c.Job != id || c.Commit == "" || c.Proposal != c.identity() {
			return errMemory
		}
		return nil
	})
	return
}

func (c memoryCandidate) identity() string {
	id := memoryDigest(c.Job, c.Repository, c.Grant, c.Branch, c.Base, c.Generation, c.Evidence, c.Path, c.Blob)
	for _, file := range c.Extra {
		id = memoryDigest(id, file.Path, file.Blob)
	}
	if c.Parent != "" {
		id = memoryDigest(id, c.Parent)
	}
	if c.Maintenance {
		return memoryDigest("maintenance", id)
	}
	return id
}

func (s *memorySource) destination(ctx context.Context) (string, error) {
	var dest string
	for _, args := range [][]string{{"remote", "get-url", "--all", "origin"}, {"remote", "get-url", "--push", "--all", "origin"}} {
		b, err := s.git(ctx, 8192, args...)
		v := strings.TrimSuffix(string(b), "\n")
		if err != nil || v == "" || strings.ContainsAny(v, "\r\n") || strings.HasPrefix(v, "-") || dest != "" && dest != v {
			return "", errMemory
		}
		dest = v
	}
	if s.registry != nil && s.registry.fixtureOrigin != "" && dest != s.registry.fixtureOrigin {
		return "", errMemory
	}
	return dest, nil
}

func (s *memorySource) repositoryKey(dest string) string {
	return memoryDigest(s.configuredRoot, s.Root, s.common, s.ID, dest)
}

func publicationTip(repository, branch string) []byte {
	return []byte("published:" + memoryDigest(repository, branch))
}

func (c memoryCandidate) parent() string {
	if c.Parent != "" {
		return c.Parent
	}
	return c.Base
}

// An unrelated change can follow a confirmed withdrawal before local
// sync. Only build on a checked receipt in this checkout, and require
// an identical target at both tips. The push still leases the live ref.
func (c *memoryCandidate) followWithdrawal(ctx context.Context, s *memorySource, db *bolt.DB, path string) bool {
	w, err := s.withdrawalState()
	if err != nil {
		return false
	}
	if w.Original == "" {
		return true
	}
	if path == w.Path {
		return false
	}
	if w.Branch != s.Branch || w.Base != c.Base {
		return true
	}
	// Do not let Rio advance the original branch ahead of its own
	// accepted offline request. Reuse the exact journaled operation.
	ids, err := pendingJobs(ctx, db)
	if err != nil {
		return false
	}
	var withdrawal string
	for _, id := range ids {
		prior, err := readCandidate(db, id)
		if err != nil || prior.Repository != c.Repository || prior.Withdrawal == nil || *prior.Withdrawal != w {
			continue
		}
		if !prior.Published {
			dest, err := s.destination(ctx)
			if err != nil || prior.publish(ctx, s, db, dest) != "published_pending_local_sync" {
				return false
			}
		}
		withdrawal = prior.Commit
		break
	}
	if withdrawal == "" {
		return false
	}
	var job string
	if db.View(func(tx *bolt.Tx) error {
		if b := tx.Bucket(changesBucket); b != nil {
			job = string(b.Get(publicationTip(c.Repository, c.Branch)))
		}
		return nil
	}) != nil {
		return false
	}
	parent := withdrawal
	if job != "" {
		last, err := readCandidate(db, job)
		if err == nil && last.Published && last.Repository == c.Repository && last.Branch == c.Branch && last.Base == c.Base {
			if _, err := s.git(ctx, 128, "merge-base", "--is-ancestor", withdrawal, last.Commit); err == nil {
				parent = last.Commit
			}
		}
	}
	if _, err := s.git(ctx, 128, "diff", "--quiet", "--no-ext-diff", c.Base, parent, "--", path); err != nil {
		return false
	}
	c.Parent = parent
	return true
}

// Use an isolated index. Never stage, reset, checkout or amend user files.
func (c *memoryCandidate) build(ctx context.Context, s *memorySource, p memoryPatch, extra ...memoryPatch) error {
	dir, err := os.MkdirTemp(s.common, "rio-index-")
	if err != nil {
		return errMemory
	}
	defer os.RemoveAll(dir)
	run := func(input []byte, args ...string) (string, error) {
		b, err := s.gitInput(ctx, 256, filepath.Join(dir, "index"), input, args...)
		return strings.TrimSpace(string(b)), err
	}
	if c.Base != "" {
		if _, err = run(nil, "read-tree", c.parent()); err != nil {
			return err
		}
	}
	if p.data == nil {
		_, err = run(nil, "update-index", "--force-remove", "--", p.path)
	} else {
		c.Blob, err = run(p.data, "hash-object", "-w", "--stdin")
		if err == nil {
			_, err = run(nil, "update-index", "--add", "--cacheinfo", p.mode, c.Blob, p.path)
		}
	}
	if err != nil {
		return err
	}
	for _, file := range extra {
		blob, err := run(file.data, "hash-object", "-w", "--stdin")
		if err != nil {
			return err
		}
		if _, err = run(nil, "update-index", "--add", "--cacheinfo", file.mode, blob, file.path); err != nil {
			return err
		}
		c.Extra = append(c.Extra, struct{ Path, Blob string }{file.path, blob})
	}
	tree, err := run(nil, "write-tree")
	if err != nil {
		return err
	}
	c.Path = p.path
	c.Proposal = c.identity()
	args := []string{"-c", "user.name=Rio", "-c", "user.email=rio@localhost", "-c", "commit.gpgSign=false", "commit-tree", tree, "-m", "Rio memory " + c.Proposal}
	if c.Base != "" {
		args = append(args, "-p", c.parent())
	}
	c.Commit, err = run(nil, args...)
	return err
}

func (j *memoryJob) apply(ctx context.Context, raw string) string {
	e, ok := parseMemoryEdit(raw)
	if !ok {
		return changeClarify
	}
	s := j.source
	db, err := s.lockRecovery()
	if err != nil {
		return changeHeld
	}
	defer db.Close()
	if !j.live(ctx) {
		return changeHeld
	}
	dest, err := s.destination(ctx)
	if err != nil || s.repositoryKey(dest) != j.repository {
		return changeHeld
	}
	evidence := memoryDigest(j.id, e.Action, e.Original, e.Text, e.Target, e.Heading)
	c, err := readCandidate(db, j.id)
	if err != nil {
		return changeHeld
	}
	if c.Job != "" {
		if c.Evidence != evidence || c.Repository != s.repositoryKey(dest) || c.Base != j.base || c.Generation != j.generation || c.Branch != s.Branch {
			return changeHeld
		}
		return c.publish(ctx, s, db, dest)
	}
	base, err := s.localTip(ctx)
	if err != nil || base != j.base || e.Action != "add" && !s.unblocked() {
		return changeHeld
	}
	p, err := j.patch(ctx, e)
	if err != nil {
		return changeClarify
	}
	return j.stage(ctx, db, dest, evidence, p, e.Action != "add", false)
}

func (j *memoryJob) stage(ctx context.Context, db *bolt.DB, dest, evidence string, p memoryPatch, withdraw, maintenance bool, extra ...memoryPatch) string {
	s, base := j.source, j.base
	if !s.changePath(p.path) || !j.live(ctx) {
		return changeHeld
	}
	c := memoryCandidate{Maintenance: maintenance, active: maintenance, Job: j.id, Grant: s.writeGrant(), Evidence: evidence, Repository: s.repositoryKey(dest), Branch: s.Branch, Base: base, Generation: j.generation}
	if c.Grant == "" || !c.followWithdrawal(ctx, s, db, p.path) {
		return changeHeld
	}
	for _, file := range extra {
		if !maintenance || !s.changePath(file.path) || !c.followWithdrawal(ctx, s, db, file.path) {
			return changeHeld
		}
	}
	if c.build(ctx, s, p, extra...) != nil || !j.live(ctx) {
		return changeHeld
	}
	if withdraw {
		original, err := s.git(ctx, 128, "rev-parse", "--verify", base+":"+p.path)
		if err != nil {
			return changeHeld
		}
		c.Withdrawal = &primaryWithdrawal{s.Branch, base, p.path, strings.TrimSpace(string(original)), c.Blob}
	}
	// Stage the complete proposal before the withdrawal marker. Recovery
	// finishes the same transition if interrupted on either side of it.
	if !maintenance && !c.pin(ctx, s) || c.save(db) != nil || syncPrimaryDirectory(s.common) != nil {
		return changeHeld
	}
	s.primary.observe("journaled")
	status := c.publish(ctx, s, db, dest)
	if c.Maintenance && c.started {
		j.dispatched = c.Commit
	}
	if c.Maintenance && !c.started {
		// This process observed the final start decision. Only a crash or
		// an actual launch leaves the earlier attempt record uncertain.
		c.Attempted = false
		c.expire(db)
	}
	return status
}

// No private pin exists for automatic work. Retain the idempotency
// record and retire the pending entry without requiring Git access.
func (c *memoryCandidate) expire(db *bolt.DB) {
	c.active = false
	_ = c.save(db)
}

func (c *memoryCandidate) authorized(ctx context.Context, s *memorySource, dest string) bool {
	for _, file := range c.Extra {
		if !s.changePath(file.Path) {
			return false
		}
	}
	if c.Branch != s.Branch || c.Repository != s.repositoryKey(dest) || !s.changePath(c.Path) || !s.rootBound() {
		return false
	}
	current, err := s.destination(ctx)
	j := memoryJob{source: s, generation: c.Generation}
	if err != nil || current != dest || ctx.Err() != nil {
		return false
	}
	if c.Withdrawal != nil && !s.unblocked() {
		w, e := s.pending()
		gen, ok := s.storeGeneration()
		return e == nil && w == *c.Withdrawal && ok && gen == c.Generation && s.writeBound() && !insideFeedback(s.Root) && memoryObjectStore(ctx, filepath.Join(s.common, "objects"))
	}
	return j.live(ctx)
}

func (c *memoryCandidate) writable(ctx context.Context, s *memorySource, dest string) bool {
	if c.Maintenance && (!c.active || s.registry.DisableMaintenance) {
		return false
	}
	tip, err := s.localTip(ctx)
	if err != nil || tip != c.Base || c.Grant == "" || c.Grant != s.writeGrant() {
		return false
	}
	if c.Withdrawal != nil {
		if !s.canPublish(*c.Withdrawal) {
			return false
		}
	} else if w, err := s.withdrawalState(); err != nil || w.Path == c.Path {
		return false
	}
	if !c.authorized(ctx, s, dest) {
		return false
	}
	// Destination resolution can yield to an external edit. Check the local
	// branch again before handing the conditional update to Git.
	tip, err = s.localTip(ctx)
	return err == nil && tip == c.Base && ctx.Err() == nil && s.writeBound()
}

// Observe the exact live ref. Fetch history only to prove ancestry, without
// updating the checkout, tracking branches or FETCH_HEAD.
func (c *memoryCandidate) remote(ctx context.Context, s *memorySource, dest string) (string, error) {
	ref := "refs/heads/" + c.Branch
	out, err := c.transport(ctx, s, dest, 1024, "ls-remote", "--refs", "--", dest, ref)
	if err != nil || len(out) == 0 {
		return "", err
	}
	oid, name, ok := strings.Cut(strings.TrimSpace(string(out)), "\t")
	if !ok || name != ref || len(oid) != len(c.Commit) || strings.Trim(oid, "0123456789abcdef") != "" {
		return "", errMemory
	}
	return oid, nil
}

func (c *memoryCandidate) confirm(ctx context.Context, s *memorySource, db *bolt.DB, dest, head string) string {
	if head == "" || !c.authorized(ctx, s, dest) {
		return changeHeld
	}
	if head != c.Commit {
		if _, err := c.transport(ctx, s, dest, 256, "fetch", "--no-write-fetch-head", "--no-tags", "--no-recurse-submodules", "--refmap=", "--", dest, "refs/heads/"+c.Branch); err != nil {
			return changeHeld
		}
		if _, err := s.git(ctx, 256, "merge-base", "--is-ancestor", c.Commit, head); err != nil {
			return changeHeld
		}
	}
	if !c.authorized(ctx, s, dest) {
		return changeHeld
	}
	if !c.Published {
		c.Published = true
		if c.save(db) != nil {
			return changeHeld
		}
	}
	// The remote now protects the original object. Compare before deleting
	// so a changed local ref is never removed.
	if !c.Maintenance {
		_, _ = s.git(ctx, 128, "update-ref", "--no-deref", "-d", "refs/rio/pending/"+c.Job, c.Commit)
	}
	if c.Withdrawal != nil {
		return c.finishWithdrawal(ctx, s, db, head)
	}
	return changePublished
}

// Local sync is external. Never move a checked-out branch under its user.
func (c memoryCandidate) finishWithdrawal(ctx context.Context, s *memorySource, db *bolt.DB, head string) string {
	if s.reconcileLocked(ctx, *c.Withdrawal, head) != nil {
		return "published_pending_local_sync"
	}
	_ = db.Update(func(tx *bolt.Tx) error { return tx.Bucket([]byte("pending-publications")).Delete([]byte(c.Job)) })
	return changePublished
}

// Turn preparation can consume a durable receipt, never dispatch a push.
// A local edit with the same text is insufficient without the published commit.
func (ref *memoryReference) reconcileSynced(ctx context.Context, dest string) {
	s, rev := ref.source, ref.revision
	w, err := s.pending()
	if err != nil || rev == "" || rev == w.Base || ctx.Err() != nil {
		return
	}
	db, err := s.lockRecovery()
	if err != nil {
		return
	}
	defer db.Close()
	ids, err := pendingJobs(ctx, db)
	if err != nil {
		return
	}
	for _, id := range ids {
		c, err := readCandidate(db, id)
		if err != nil || !c.Published || c.Withdrawal == nil || *c.Withdrawal != w {
			continue
		}
		if !c.authorized(ctx, s, dest) {
			return
		}
		if _, err := s.git(ctx, 128, "merge-base", "--is-ancestor", c.Commit, rev); err != nil {
			return
		}
		if c.finishWithdrawal(ctx, s, db, rev) == changePublished {
			// Pin the new generation while the recovery lock still protects it.
			// If reading it fails, valid() rejects the old reference.
			if gen, ok := s.recoveryGeneration(); ok {
				ref.generation = gen
			}
		}
		return
	}
}

func (c *memoryCandidate) publish(ctx context.Context, s *memorySource, db *bolt.DB, dest string) string {
	if c.Maintenance && !c.active && !c.Attempted {
		// Unsent observations expire with their worker, even across restart.
		c.expire(db)
		return changeHeld
	}
	if !c.authorized(ctx, s, dest) {
		return changeHeld
	}
	if !c.Published {
		if !c.Maintenance && !c.pin(ctx, s) {
			return changeHeld
		}
		if c.Withdrawal != nil && !c.Attempted && s.unblocked() {
			if c.Grant != s.writeGrant() || !c.authorized(ctx, s, dest) {
				return changeHeld
			}
			w, err := s.withdrawLocked(ctx, c.Base, c.Path, c.Blob)
			if err != nil || w != *c.Withdrawal {
				return changeHeld
			}
		}
	}
	if !c.authorized(ctx, s, dest) {
		return changeHeld
	}
	head, err := c.remote(ctx, s, dest)
	if err != nil {
		return changePending
	}
	if head != c.parent() {
		if !c.Attempted {
			return changeHeld
		}
		return c.confirm(ctx, s, db, dest, head)
	}
	// A successful push followed by a rewind looks like the original base.
	// Once dispatched, an absent receipt never licenses a second push.
	if c.Attempted || c.Published || !c.writable(ctx, s, dest) {
		return changeHeld
	}
	// Maintenance never retries the push. Its receipt needs only the
	// commit ID. Confirmation uses the remote head or fetched ancestry.
	c.Attempted = true
	if c.save(db) != nil {
		return changeHeld
	}
	ref := "refs/heads/" + c.Branch
	_, err = c.transport(ctx, s, dest, 2048, "push", "--no-follow-tags", "--recurse-submodules=no", "--force-with-lease="+ref+":"+c.parent(), "--", dest, c.Commit+":"+ref)
	if err == nil {
		if c.Maintenance {
			s.primary.observe("pushed")
		}
		return c.confirm(ctx, s, db, dest, c.Commit)
	}
	if !c.authorized(ctx, s, dest) {
		return changeHeld
	}
	head, err = c.remote(ctx, s, dest)
	if err != nil {
		return changePending
	}
	return c.confirm(ctx, s, db, dest, head)
}

// A replaced registry can reconcile existing receipts but cannot send
// changes on behalf of the previous registration.
func (s *memorySource) writeGrant() string {
	r := s.primary.registry
	if !r.current() || r.configDigest == "" {
		return ""
	}
	return memoryDigest(r.config, r.configDigest, s.ID, s.Permission)
}

func pendingJobs(ctx context.Context, db *bolt.DB) ([]string, error) {
	var ids []string
	err := db.View(func(tx *bolt.Tx) error {
		if b := tx.Bucket([]byte("pending-publications")); b != nil {
			return b.ForEach(func(k, v []byte) error { ids = append(ids, string(k)); return ctx.Err() })
		}
		return nil
	})
	return ids, err
}

// Recovery is event-driven at registry load. Never replay inference or
// manufacture a second commit after an uncertain dispatch.
func (s *memorySource) recoverChanges(parent context.Context) {
	ctx, cancel := context.WithTimeout(parent, generationTimeout)
	defer cancel()
	if _, err := os.Lstat(filepath.Join(s.common, pendingName+".lock")); err != nil || insideFeedback(s.Root) {
		return
	}
	db, err := s.lockRecovery()
	if err != nil {
		return
	}
	defer db.Close()
	ids, err := pendingJobs(ctx, db)
	if err != nil || len(ids) == 0 {
		return
	}
	dest, err := s.destination(ctx)
	if err != nil {
		return
	}
	for _, id := range ids {
		if ctx.Err() != nil {
			return
		}
		c, err := readCandidate(db, id)
		if err != nil || c.Job == "" {
			continue
		}
		c.publish(ctx, s, db, dest)
	}
}

// Git cannot see Bolt entries during pruning. Protect the object before
// committing the journal entry, and never replace an existing different ref.
func (c *memoryCandidate) pin(ctx context.Context, s *memorySource) bool {
	ref := "refs/rio/pending/" + c.Job
	if _, err := s.git(ctx, 128, "update-ref", "--no-deref", ref, c.Commit, ""); err == nil {
		return true
	}
	actual, err := s.git(ctx, 128, "show-ref", "--verify", "--hash", ref)
	return err == nil && strings.TrimSpace(string(actual)) == c.Commit
}

// Transport gets the exact expanded origin, with no mutable remote names
// or URL rewrite rules. Only the object directory is shared with the user.
func (c *memoryCandidate) transport(ctx context.Context, s *memorySource, dest string, limit int, args ...string) ([]byte, error) {
	dir, err := os.MkdirTemp(s.common, "rio-transport-")
	if err != nil {
		return nil, errMemory
	}
	defer os.RemoveAll(dir)
	env := []string{"GIT_CONFIG_NOSYSTEM=1", "GIT_CONFIG_GLOBAL=" + filepath.Join(dir, "empty-config")}
	fixture := s.registry.fixtureOrigin
	if fixture != "" {
		if dest != fixture {
			return nil, errMemory
		}
		env = append(env, "GIT_ALLOW_PROTOCOL=file")
	}
	format := "sha1"
	if len(c.Commit) == 64 {
		format = "sha256"
	}
	if _, err := runMemoryGit(ctx, 128, dir, "", nil, env, nil, "init", "--quiet", "--bare", "--template=", "--object-format="+format); err != nil {
		return nil, err
	}
	env = append(env, "GIT_DIR="+dir, "GIT_OBJECT_DIRECTORY="+filepath.Join(s.common, "objects"))
	var dispatch func(func() error) error
	if args[0] == "push" {
		if !c.writable(ctx, s, dest) {
			return nil, errMemory
		}
		// A local receive-pack inherits the sender environment. Restore its
		// normal Git policy without allowing URL expansion in the sender.
		if fixture == "" && (filepath.IsAbs(dest) || strings.HasPrefix(dest, "file://") || !strings.Contains(strings.SplitN(dest, "/", 2)[0], ":")) {
			const receiver = "--receive-pack=env -u GIT_CONFIG_NOSYSTEM -u GIT_CONFIG_GLOBAL git-receive-pack"
			args = append([]string{"push", receiver}, args[1:]...)
		}
		s.primary.observe("dispatch")
		if !s.writeBound() || !memoryObjectStore(ctx, filepath.Join(s.common, "objects")) {
			return nil, errMemory
		}
		dispatch = func(start func() error) error {
			return s.registry.commit(ctx, func() error {
				tip, err := s.localTip(ctx)
				if err != nil || tip != c.Base || !s.writeBound() || ctx.Err() != nil {
					return errMemory
				}
				err = start()
				c.started = err == nil
				return err
			})
		}
	} else if !c.authorized(ctx, s, dest) {
		return nil, errMemory
	}
	return runMemoryGit(ctx, limit, s.Root, "", nil, env, dispatch, args...)
}
