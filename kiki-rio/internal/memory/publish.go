package memory

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strconv"
	"strings"

	bolt "go.etcd.io/bbolt"
)

const (
	Held      = "held"
	Pending   = "pending"
	Committed = "committed_local"
	Clarify   = "clarify"
)

// Journal the proposal and receipt metadata. Git holds the actual bytes. The same
// common-directory lock serializes publication, withdrawal and reconciliation.
type memoryCandidate struct {
	// Round-trip existing receipt metadata during recovery. New jobs leave it empty.
	TextDigest string                        `json:",omitempty"`
	SyncStatus string                        `json:",omitempty"`
	Extra      []struct{ Path, Blob string } `json:",omitempty"`
	// Parent is read only to verify receipts written by older versions.
	Parent string `json:",omitempty"`
	// Only the originating live worker may apply automatic changes.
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
		record := append([]byte(Digest(string(raw))), raw...)
		if err = b.Put([]byte(c.Job), record); err != nil {
			return err
		}
		active, err := tx.CreateBucketIfNotExists([]byte("pending-publications"))
		if err != nil {
			return err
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
		if len(record) <= 64 || string(record[:64]) != Digest(string(record[64:])) || json.Unmarshal(record[64:], &c) != nil || c.Job != id || c.Commit == "" || c.Proposal != c.identity() {
			return errMemory
		}
		return nil
	})
	return
}

func (c memoryCandidate) identity() string {
	id := Digest(c.Job, c.Repository, c.Grant, c.Branch, c.Base, c.Generation, c.Evidence, c.Path, c.Blob)
	for _, file := range c.Extra {
		id = Digest(id, file.Path, file.Blob)
	}
	if c.Parent != "" {
		id = Digest(id, c.Parent)
	}
	if c.Maintenance {
		return Digest("maintenance", id)
	}
	return id
}

func (s *Source) destination(ctx context.Context) (string, error) {
	var dest string
	for _, args := range [][]string{{"remote", "get-url", "--all", "origin"}, {"remote", "get-url", "--push", "--all", "origin"}} {
		b, err := s.git(ctx, 8192, args...)
		if err == errNoOrigin && dest == "" {
			return "", errNoOrigin
		}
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

func (s *Source) repositoryKey(dest string) string {
	return Digest(s.configuredRoot, s.Root, s.common, s.ID, dest)
}

func (c *memoryCandidate) build(ctx context.Context, s *Source, p Patch, extra ...Patch) error {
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
		if _, err = run(nil, "read-tree", c.Base); err != nil {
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
		args = append(args, "-p", c.Base)
	}
	c.Commit, err = run(nil, args...)
	return err
}

type ChangeResult struct {
	Status     string
	SyncStatus string
}

// Save keeps the local receipt even if the requested transfer fails.
// Only the worker that actually committed may initiate that transfer.
func (j *Job) Save(ctx context.Context, e Edit) ChangeResult {
	if !e.Valid() {
		return ChangeResult{Status: Clarify}
	}
	j.dispatched = ""
	status := j.applyEdit(ctx, e)
	result := ChangeResult{Status: status}
	if e.SyncAfterSave {
		result.SyncStatus = "skipped"
		if status == Committed && j.dispatched != "" {
			result.SyncStatus = j.syncDirection(ctx, "sync", j.dispatched)
		}
	}
	return result
}

func (j *Job) applyEdit(ctx context.Context, e Edit) string {
	s := j.source
	db, err := s.lockRecovery()
	if err != nil {
		return Held
	}
	defer db.Close()
	if !j.live(ctx) {
		return Held
	}
	if s.repositoryKey("") != j.repository {
		return Held
	}
	evidence := Digest(j.id, e.Action, e.Original, e.Text, e.Target, e.Heading)
	if e.Category != "" || e.SyncAfterSave {
		evidence = Digest(evidence, e.Category, strconv.FormatBool(e.SyncAfterSave))
	}
	c, err := readCandidate(db, j.id)
	if err != nil {
		return Held
	}
	if c.Job != "" {
		if c.Evidence != evidence || c.Repository != j.repository || c.Base != j.base || c.Generation != j.generation || c.Branch != s.Branch {
			return Held
		}
		return c.commitLocalRetry(ctx, s, db, e.Action == "add")
	}
	base, err := s.localTip(ctx)
	if err != nil || base != j.base || e.Action != "add" && !s.unblocked() {
		return Held
	}
	p, err := j.patch(ctx, e)
	if err != nil {
		return Clarify
	}
	return j.stage(ctx, db, evidence, p, e.Action != "add", false)
}

func (j *Job) stage(ctx context.Context, db *bolt.DB, evidence string, p Patch, withdraw, maintenance bool, extra ...Patch) string {
	s, base := j.source, j.base
	if !s.changePath(p.path) || !j.live(ctx) {
		return Held
	}
	c := memoryCandidate{Maintenance: maintenance, active: maintenance, Job: j.id, Grant: s.writeGrant(), Evidence: evidence, Repository: j.repository, Branch: s.Branch, Base: base, Generation: j.generation}
	if c.Grant == "" {
		return Held
	}
	if !s.unblocked() {
		// A committed correction can still be suppressing an old alias.
		// Only independent notes may advance past that commit.
		w, err := s.pending()
		if err != nil || withdraw || w.Path == p.path || s.withdrawalCommit(ctx, db, w, base) == nil {
			return Held
		}
		for _, file := range extra {
			if file.path == w.Path {
				return Held
			}
		}
	}
	if s.checkCheckout(ctx, base) != nil {
		return "checkout_blocked"
	}
	for _, file := range extra {
		if !maintenance || !s.changePath(file.path) {
			return Held
		}
	}
	if c.build(ctx, s, p, extra...) != nil || !j.live(ctx) {
		return Held
	}
	if withdraw {
		original, err := s.git(ctx, 128, "rev-parse", "--verify", base+":"+p.path)
		if err != nil {
			return Held
		}
		c.Withdrawal = &primaryWithdrawal{s.Branch, base, p.path, strings.TrimSpace(string(original)), c.Blob}
	}
	// Stage the complete proposal before the withdrawal marker. Recovery
	// finishes the same transition if interrupted on either side of it.
	if !maintenance && !c.pin(ctx, s) || c.save(db) != nil || syncPrimaryDirectory(s.common) != nil {
		return Held
	}
	s.primary.observe("journaled")
	status := c.commitLocal(ctx, s, db)
	if c.started {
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

func (c *memoryCandidate) authorized(ctx context.Context, s *Source, dest string) bool {
	if c.Repository != s.repositoryKey(dest) {
		return false
	}
	if dest != "" {
		if current, err := s.destination(ctx); err != nil || current != dest {
			return false
		}
	}
	return c.authorizedCheckout(ctx, s)
}

// Reconciliation consumes local evidence only. An old origin can change
// after the exact attempted commit has reached this registered checkout.
func (c *memoryCandidate) authorizedCheckout(ctx context.Context, s *Source) bool {
	for _, file := range c.Extra {
		if !s.changePath(file.Path) {
			return false
		}
	}
	if c.Branch != s.Branch || c.Path != "" && !s.changePath(c.Path) || !s.rootBound() || ctx.Err() != nil {
		return false
	}
	j := Job{source: s, generation: c.Generation}
	if c.Withdrawal != nil && !s.unblocked() {
		w, e := s.pending()
		gen, ok := s.storeGeneration()
		return e == nil && w == *c.Withdrawal && ok && gen == c.Generation && s.writeBound() && !insideFeedback(s.Root)
	}
	return j.live(ctx)
}

func (c *memoryCandidate) writable(ctx context.Context, s *Source, dest string) bool {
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
	} else if w, err := s.withdrawalState(); err != nil || w.Path != "" && (c.Path == "" || w.Path == c.Path) {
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
func (c *syncTransfer) remote(ctx context.Context, s *Source, dest string) (string, error) {
	ref := "refs/heads/" + c.Branch
	out, err := c.transport(ctx, s, dest, 1024, "ls-remote", "--refs", "--", dest, ref)
	if err != nil || len(out) == 0 {
		return "", err
	}
	oid, name, ok := strings.Cut(strings.TrimSpace(string(out)), "\t")
	// An unborn startup pin has no local object ID to compare. Only
	// branch presence matters then. Explicit transfers supply a width.
	width := len(c.Commit)
	if width == 0 && (len(oid) == 40 || len(oid) == 64) {
		width = len(oid)
	}
	if !ok || name != ref || width == 0 || len(oid) != width || strings.Trim(oid, "0123456789abcdef") != "" {
		return "", errMemory
	}
	return oid, nil
}

func (c memoryCandidate) finishWithdrawal(ctx context.Context, s *Source, db *bolt.DB, head string) string {
	if s.reconcileLocked(ctx, *c.Withdrawal, head) != nil {
		return "committed_reconciliation_pending"
	}
	_ = db.Update(func(tx *bolt.Tx) error { return tx.Bucket([]byte("pending-publications")).Delete([]byte(c.Job)) })
	return Committed
}

// A lost receipt can be recovered from the exact attempted commit in
// local history. A matching edit or a remote tip alone is insufficient.
func (s *Source) withdrawalCommit(ctx context.Context, db *bolt.DB, w primaryWithdrawal, rev string) *memoryCandidate {
	if rev == "" || rev == w.Base {
		return nil
	}
	ids, err := pendingJobs(ctx, db)
	if err != nil {
		return nil
	}
	for _, id := range ids {
		c, err := readCandidate(db, id)
		if err != nil || (!c.Published && !c.Attempted) || c.Withdrawal == nil || *c.Withdrawal != w {
			continue
		}
		if !c.authorizedCheckout(ctx, s) {
			continue
		}
		if _, err := s.git(ctx, 128, "merge-base", "--is-ancestor", c.Commit, rev); err == nil {
			return &c
		}
	}
	return nil
}

func (ref *Reference) reconcileSynced(ctx context.Context) {
	s := ref.source
	pending, err := s.pending()
	if err != nil || ref.revision == "" || ref.revision == pending.Base || ctx.Err() != nil {
		return
	}
	db, err := s.lockRecovery()
	if err != nil {
		return
	}
	defer db.Close()
	w, err := s.pending()
	if err != nil || w != pending || ctx.Err() != nil {
		return
	}
	c := s.withdrawalCommit(ctx, db, w, ref.revision)
	if c != nil && c.finishWithdrawal(ctx, s, db, ref.revision) == Committed {
		if gen, ok := s.recoveryGeneration(); ok {
			ref.generation = gen
		}
	}
}

// A dedicated checkout has exactly one writer. Preserve any unexpected
// local edit and leave unfinished operations for the operator.
func (s *Source) checkCheckout(ctx context.Context, base string) error {
	if issue := s.checkoutIssue(ctx); issue != "" {
		return syncBlock(issue)
	}
	tip, err := s.localTip(ctx)
	if err != nil || tip != base {
		return syncBlock("checkout_blocked")
	}
	return nil
}

func (s *Source) checkoutIssue(ctx context.Context) string {
	for _, name := range []string{"MERGE_HEAD", "REBASE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "BISECT_START", "rebase-apply", "rebase-merge", "sequencer", "index.lock"} {
		if _, err := os.Lstat(filepath.Join(s.common, name)); !os.IsNotExist(err) {
			return "checkout_blocked"
		}
	}
	head, err := s.git(ctx, 1024, "symbolic-ref", "--quiet", "HEAD")
	if err == errDetachedHead {
		return "branch_mismatch"
	}
	branch := strings.TrimSpace(string(head))
	if err != nil || branch == "" {
		return "checkout_blocked"
	}
	if branch != "refs/heads/"+s.Branch {
		return "branch_mismatch"
	}
	if !s.registeredWorktree(ctx) {
		return "checkout_blocked"
	}
	out, err := s.git(ctx, 1, "status", "--porcelain=v1", "--untracked-files=normal", "--ignore-submodules=none")
	if err == errScanLimit || len(out) > 0 {
		return "dirty_checkout"
	}
	if err != nil {
		return "checkout_blocked"
	}
	if !s.syncBound() || ctx.Err() != nil {
		return "checkout_blocked"
	}
	return ""
}

func (s *Source) registeredWorktree(ctx context.Context) bool {
	top, err := s.git(ctx, 32768, "rev-parse", "--show-toplevel")
	if err != nil {
		return false
	}
	actual, err := os.Stat(strings.TrimRight(string(top), "\r\n"))
	return err == nil && os.SameFile(actual, s.identity)
}

// Both a prepared single-parent commit and a fetched descendant use Git's
// fast-forward checkout. Never reset the index or resolve a conflict.
func (s *Source) advance(ctx context.Context, base, oid string, check func() bool) error {
	return s.withCheckout(ctx, base, check, func() error {
		_, err := s.git(ctx, 4096, "--work-tree="+s.Root, "-c", "merge.autoStash=false", "-c", "core.hooksPath="+os.DevNull, "-c", "branch."+s.Branch+".mergeOptions=", "merge", "--ff-only", "--no-overwrite-ignore", "--no-edit", "--quiet", oid)
		return err
	})
}

// Only new local jobs can advance the branch. Old remote journal entries
// remain evidence and can never cause network activity during recovery.
func (c *memoryCandidate) commitLocal(ctx context.Context, s *Source, db *bolt.DB) string {
	return c.commitLocalRetry(ctx, s, db, false)
}

func (c *memoryCandidate) commitLocalRetry(ctx context.Context, s *Source, db *bolt.DB, retryAdd bool) string {
	if c.Repository != s.repositoryKey("") || !c.authorized(ctx, s, "") {
		return Held
	}
	tip, err := s.localTip(ctx)
	if err != nil {
		return Held
	}
	if tip == c.Commit && retryAdd && c.Attempted && !c.Published && !c.Maintenance && c.Withdrawal == nil {
		base := s.baseline.Load()
		if c.Grant == "" || c.Grant != s.writeGrant() || base == nil || base.commit != c.Base && base.commit != c.Commit {
			return Held
		}
		if base.commit == c.Base && base.commit != c.Commit && !s.adopt(c.Commit) {
			return Held
		}
	}
	if tip != c.Commit {
		if c.Published || c.Maintenance && !c.active || tip != c.Base || c.Grant != s.writeGrant() || s.checkCheckout(ctx, c.Base) != nil {
			return Held
		}
		if c.Withdrawal != nil && s.unblocked() {
			w, err := s.withdrawLocked(ctx, c.Base, c.Path, c.Blob)
			if err != nil || w != *c.Withdrawal {
				return Held
			}
		}
		c.Attempted = true
		if c.save(db) != nil {
			return Held
		}
		if s.advance(ctx, c.Base, c.Commit, func() bool { return c.writable(ctx, s, "") }) != nil {
			return Held
		}
		tip, err = s.localTip(ctx)
		if err != nil || tip != c.Commit {
			return Held
		}
		s.adopt(c.Commit)
		c.started = true
		s.primary.observe("committed")
	}
	c.Published = true
	if c.save(db) != nil {
		return Pending
	}
	if !c.Maintenance {
		_, _ = s.git(ctx, 128, "update-ref", "--no-deref", "-d", "refs/rio/pending/"+c.Job, c.Commit)
	}
	if c.Withdrawal != nil && !s.unblocked() {
		return c.finishWithdrawal(ctx, s, db, c.Commit)
	}
	return Committed
}

// Only an explicit current request may reach the remote. The model picks
// a direction, never a URL, ref, path or command line.
func (j *Job) Sync(ctx context.Context, action string) string {
	if action != "sync" && action != "push" && action != "pull" {
		return Clarify
	}
	return j.syncDirection(ctx, action, "")
}

func (j *Job) syncDirection(ctx context.Context, action, saved string) string {
	if !j.live(ctx) || j.repository != j.source.repositoryKey("") {
		return Held
	}
	return j.source.synchronize(ctx, action, saved, j.generation)
}

func (s *Source) synchronize(ctx context.Context, action, saved, generation string) string {
	if !s.syncBound() {
		return Held
	}
	db, err := s.lockCheckout()
	if err != nil {
		return Held
	}
	defer db.Close()
	c := syncTransfer{Branch: s.Branch, Generation: generation}
	if !c.live(ctx, s) || saved != "" && !s.writeBound() {
		return Held
	}
	base, err := s.localTip(ctx)
	if saved != "" && base != saved {
		return Held
	}
	if err != nil {
		return "checkout_blocked"
	}
	if issue := s.checkoutIssue(ctx); issue != "" {
		return issue
	}
	if action == "push" && !s.writable(false) {
		return "push_denied"
	}
	dest, err := s.destination(ctx)
	if err == errNoOrigin {
		if base == "" || !c.live(ctx, s) || !s.adopt(base) {
			return Held
		}
		return "local_only"
	}
	if err != nil {
		return "origin_unavailable"
	}
	c.Commit, c.Base, c.Repository = base, base, s.repositoryKey(dest)
	if c.Commit == "" {
		format, err := s.git(ctx, 64, "rev-parse", "--show-object-format")
		if err != nil {
			return Held
		}
		c.Commit = strings.Repeat("0", 40)
		if strings.TrimSpace(string(format)) == "sha256" {
			c.Commit = strings.Repeat("0", 64)
		}
	}
	head, err := c.remote(ctx, s, dest)
	if err != nil || ctx.Err() != nil {
		return syncFailure(err, "sync_failed")
	}
	if head == base {
		if !c.live(ctx, s) {
			return Held
		}
		return s.finishSync(base, "up_to_date")
	}
	ref := "refs/heads/" + s.Branch
	if head != "" {
		s.primary.observe("before-fetch")
		if fetched, err := c.transport(ctx, s, dest, 2048, "fetch", "--no-write-fetch-head", "--no-tags", "--no-recurse-submodules", "--refmap=", "--", dest, ref+":refs/rio/incoming"); err != nil || strings.TrimSpace(string(fetched)) != head {
			return syncFailure(err, "sync_failed")
		}
	}
	incoming, err := s.ancestor(ctx, base, head)
	if err != nil {
		return "sync_failed"
	}
	if incoming {
		if action == "push" {
			return "pull_required"
		}
		if err := s.advance(ctx, base, head, func() bool { return c.authorized(ctx, s, dest) }); err != nil {
			return syncFailure(err, "checkout_blocked")
		}
		return s.finishSync(head, "pulled")
	}
	outgoing, err := s.ancestor(ctx, head, base)
	if err != nil {
		return "sync_failed"
	}
	if !outgoing {
		return "diverged"
	}
	if action == "pull" || !s.writable(false) {
		if !c.live(ctx, s) {
			return Held
		}
		return s.finishSync(base, "local_ahead")
	}
	if _, err := c.transport(ctx, s, dest, 2048, "push", "--no-follow-tags", "--recurse-submodules=no", "--", dest, base+":"+ref); err != nil {
		return syncFailure(err, "sync_failed")
	}
	return s.finishSync(base, "pushed")
}

// A replaced registry can reconcile existing receipts but cannot send
// changes on behalf of the previous registration.
func (s *Source) writeGrant() string {
	r := s.primary.registry
	if !r.IsCurrent() || r.Revision == "" {
		return ""
	}
	return Digest(r.Path(), r.Revision, s.ID, s.Permission)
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
func (s *Source) recoverChanges(parent context.Context) {
	ctx, cancel := context.WithTimeout(parent, operationTimeout)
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
	for _, id := range ids {
		if ctx.Err() != nil {
			return
		}
		c, err := readCandidate(db, id)
		if err != nil || c.Job == "" {
			continue
		}
		if c.Repository == s.repositoryKey("") {
			c.commitLocal(ctx, s, db)
		}
	}
}

// Git cannot see Bolt entries during pruning. Protect the object before
// committing the journal entry, and never replace an existing different ref.
func (c *memoryCandidate) pin(ctx context.Context, s *Source) bool {
	ref := "refs/rio/pending/" + c.Job
	if _, err := s.git(ctx, 128, "update-ref", "--no-deref", ref, c.Commit, ""); err == nil {
		return true
	}
	actual, err := s.git(ctx, 128, "show-ref", "--verify", "--hash", ref)
	return err == nil && strings.TrimSpace(string(actual)) == c.Commit
}

type memoryPush struct {
	start func(func() error) error
}

// Transport gets the exact expanded origin, with no mutable remote names
// or URL rewrite rules. Only the object directory is shared with the user.
func (c *syncTransfer) transport(ctx context.Context, s *Source, dest string, limit int, args ...string) ([]byte, error) {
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
	if _, err := s.runMemoryGit(ctx, 128, dir, "", nil, env, nil, "init", "--quiet", "--bare", "--template=", "--object-format="+format); err != nil {
		return nil, err
	}
	env = append(env, "GIT_DIR="+dir, "GIT_OBJECT_DIRECTORY="+filepath.Join(s.common, "objects"))
	var dispatch *memoryPush
	if args[0] == "push" {
		// A local receive-pack inherits the sender environment. Restore its
		// normal Git policy without allowing URL expansion in the sender.
		if fixture == "" && (filepath.IsAbs(dest) || strings.HasPrefix(dest, "file://") || !strings.Contains(strings.SplitN(dest, "/", 2)[0], ":")) {
			const receiver = "--receive-pack=env -u GIT_CONFIG_NOSYSTEM -u GIT_CONFIG_GLOBAL git-receive-pack"
			args = append([]string{"push", receiver}, args[1:]...)
		}
		dispatch = &memoryPush{}
		dispatch.start = func(start func() error) error {
			return s.withCheckout(ctx, c.Base, func() bool {
				return s.writable(false) && c.authorized(ctx, s, dest)
			}, start)
		}
	} else if args[0] == "ls-remote" {
		if !c.live(ctx, s) {
			return nil, syncBlock(Held)
		}
	} else if !c.authorized(ctx, s, dest) {
		return nil, syncBlock(Held)
	}
	out, err := s.runMemoryGit(ctx, limit, s.Root, "", nil, env, dispatch, args...)
	if err == nil && args[0] == "fetch" {
		// Read the fetched ref before disposing of the isolated transport.
		return s.runMemoryGit(ctx, 128, dir, "", nil, env, nil, "show-ref", "--verify", "--hash", "refs/rio/incoming")
	}
	return out, err
}
