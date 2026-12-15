package voice

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/json"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync/atomic"
	"time"

	bolt "go.etcd.io/bbolt"
)

// Local recovery belongs to the checkout's common Git directory. It survives
// re-registration and linked worktrees but is never copied into a commit.
const pendingName = "rio-primary-pending.json"
const recoveryGenerationName = "rio-memory-generation"

// Advance an opaque generation before clearing the hold. Even an answer
// that never saw the pending file must not revive after reconciliation.
func (s *memorySource) advanceRecoveryGeneration(next string) error {
	f, err := os.CreateTemp(s.common, "rio-generation-*")
	if err != nil {
		return errMemory
	}
	defer os.Remove(f.Name())
	_, err = f.WriteString(next)
	if err == nil {
		err = f.Sync()
	}
	if e := f.Close(); e != nil || err != nil {
		return errMemory
	}
	if err := os.Rename(f.Name(), filepath.Join(s.common, recoveryGenerationName)); err != nil {
		return errMemory
	}
	return syncPrimaryDirectory(s.common)
}

// A new lookup may use unaffected documents while earlier scopes fail
// immediately. Reconciliation advances the durable generation again.
func (s *memorySource) recoveryGeneration() (string, bool) {
	gen, ok := s.storeGeneration()
	if !ok {
		return "", false
	}
	w, err := s.withdrawalState()
	if err != nil {
		return "", false
	}
	if w.Original != "" {
		gen = memoryDigest(gen, w.Base, w.Path, w.Original, w.Replacement)
	}
	return gen, true
}

func (s *memorySource) storeGeneration() (string, bool) {
	data, err := s.metadata(recoveryGenerationName, 64)
	if os.IsNotExist(err) {
		return "", true
	}
	return string(data), err == nil && len(data) > 0
}

type primaryStore struct {
	identity fs.FileInfo
	registry *memoryRegistry

	failed     atomic.Bool
	checkpoint func(string) // Controlled process boundaries for recovery tests.
}

func (p *primaryStore) observe(step string) {
	if p.checkpoint != nil {
		p.checkpoint(step)
	}
}

// Resolve the small Git pointer files again at use, including for a
// linked worktree. Checking the two directories separately misses retargeting.
func (s *memorySource) checkoutBound() bool {
	admin, info := checkoutIdentity(s.Root)
	return admin != nil && s.checkoutInfo != nil && os.SameFile(admin, s.checkoutInfo) && info != nil && s.commonInfo != nil && os.SameFile(info, s.commonInfo)
}

func checkoutIdentity(root string) (fs.FileInfo, fs.FileInfo) {
	dir := filepath.Join(root, ".git")
	info, err := os.Lstat(dir)
	if err != nil {
		return nil, nil
	}
	if info.Mode().IsRegular() {
		data, err := readMetadata(dir, 32768)
		name, ok := strings.CutPrefix(strings.TrimRight(string(data), "\r\n"), "gitdir: ")
		if err != nil || !ok || name == "" {
			return nil, nil
		}
		dir = resolveGitPath(root, name)
	} else if !info.IsDir() {
		return nil, nil
	}
	admin, err := os.Stat(dir)
	if err != nil || !admin.IsDir() {
		return nil, nil
	}
	data, err := readMetadata(filepath.Join(dir, "commondir"), 32768)
	if err == nil {
		name := strings.TrimRight(string(data), "\r\n")
		if name == "" {
			return nil, nil
		}
		dir = resolveGitPath(dir, name)
	} else if !os.IsNotExist(err) {
		return nil, nil
	}
	info, err = os.Stat(dir)
	if err != nil {
		return nil, nil
	}
	return admin, info
}

func resolveGitPath(dir, name string) string {
	if filepath.IsAbs(name) {
		return filepath.Clean(name)
	}
	return filepath.Join(dir, name)
}

// All Rio processes using this common Git directory must serialize
// creation and compare-and-remove, even across registry replacement.
func (s *memorySource) lockRecovery() (*bolt.DB, error) {
	if !s.maintainable() {
		return nil, errMemory
	}
	return s.lockCheckout()
}

func (s *memorySource) lockCheckout() (*bolt.DB, error) {
	if !s.rootBound() || !s.checkoutBound() {
		return nil, errMemory
	}
	path := filepath.Join(s.common, pendingName+".lock")
	if info, err := os.Lstat(path); err == nil && !info.Mode().IsRegular() || err != nil && !os.IsNotExist(err) {
		return nil, errMemory
	}
	return bolt.Open(path, 0600, &bolt.Options{Timeout: 250 * time.Millisecond})
}

func primaryPath(path string) bool {
	for part := range strings.SplitSeq(path, "/") {
		if strings.HasPrefix(part, ".") {
			return false
		}
		switch strings.ToLower(part) {
		case "inbox", "pending", "drafts":
			return false
		}
	}
	return true
}

// Writes compare the live branch even when the conversation pinned an older commit.
func (s *memorySource) primaryCurrent(rev string) bool {
	return s.primary != nil && !s.primary.failed.Load() && s.primaryHead(rev) && s.unblocked()
}

func (s *memorySource) unblocked() bool {
	_, err := os.Lstat(filepath.Join(s.common, pendingName))
	return os.IsNotExist(err)
}

func (s *memorySource) primaryHead(rev string) bool {
	return s.checkPrimaryHead(rev, s.resolveCommit)
}

func (s *memorySource) writeBound() bool {
	if !s.maintainable() || !s.readable() {
		return false
	}
	if !s.rootBound() {
		return false
	}
	info, err := os.Stat(s.common)
	// Check the registry last because a linked checkout reads pointer files.
	return err == nil && os.SameFile(info, s.primary.identity) && s.checkoutBound() && s.maintainable()
}

func (s *memorySource) checkPrimaryHead(rev string, resolve func(context.Context) (string, error)) bool {
	if (len(rev) != 40 && len(rev) != 64) || !s.writeBound() {
		return false
	}
	ctx, cancel := context.WithTimeout(context.Background(), generationTimeout)
	defer cancel()
	current, err := resolve(ctx)
	// Registry and checkout can change while the Git commands run.
	return err == nil && current == rev && s.writeBound()
}

func (s *memorySource) metadata(name string, limit int64) ([]byte, error) {
	return readMetadata(filepath.Join(s.common, name), limit)
}

func readMetadata(path string, limit int64) ([]byte, error) {
	info, err := os.Lstat(path)
	if err != nil {
		return nil, err
	}
	if !info.Mode().IsRegular() || info.Size() > limit {
		return nil, errMemory
	}
	f, err := os.Open(path)
	if err != nil {
		return nil, errMemory
	}
	defer f.Close()
	now, err := f.Stat()
	if err != nil || !os.SameFile(now, info) {
		return nil, errMemory
	}
	b, err := io.ReadAll(io.LimitReader(f, limit+1))
	if err != nil || int64(len(b)) != info.Size() {
		return nil, errMemory
	}
	return b, nil
}

// A withdrawal identifies the superseded path and blob across linked checkouts.
// Replacement is the expected Git blob ID, empty for deletion.
type primaryWithdrawal struct {
	Branch, Base, Path, Original, Replacement string
}

// Keep a torn record or a corrupted target from authorizing a retry.
type withdrawalRecord struct {
	Change   primaryWithdrawal
	Checksum [sha256.Size]byte
}

func (w primaryWithdrawal) record() withdrawalRecord {
	data, _ := json.Marshal(w)
	return withdrawalRecord{w, sha256.Sum256(data)}
}

func syncPrimaryDirectory(path string) error {
	if runtime.GOOS == "windows" {
		// FlushFileBuffers applies to the file on Windows.
		return nil
	}
	dir, err := os.Open(path)
	if err != nil {
		return err
	}
	defer dir.Close()
	return dir.Sync()
}

func (s *memorySource) maintainable() bool {
	return s.primary != nil && !s.Disabled && s.Permission == "read_write" && s.primary.registry.current()
}

func (s *memorySource) withdraw(ctx context.Context, base, path, replacement string) (primaryWithdrawal, error) {
	var empty primaryWithdrawal
	if !s.maintainable() || !s.permits(path) {
		return empty, errMemory
	}
	lock, err := s.lockRecovery()
	if err != nil {
		return empty, errMemory
	}
	defer lock.Close()
	return s.withdrawLocked(ctx, base, path, replacement)
}

func (s *memorySource) withdrawLocked(ctx context.Context, base, path, replacement string) (primaryWithdrawal, error) {
	var empty primaryWithdrawal
	rev, err := s.revision(ctx)
	if err != nil || rev != base {
		return empty, errMemory
	}
	if _, _, err := s.document(ctx, path, base, s.primary.registry.Limits.Scan); err != nil {
		return empty, errMemory
	}
	blob, err := s.git(ctx, 128, "rev-parse", "--verify", base+":"+path)
	original := strings.TrimSpace(string(blob))
	if err != nil || original == replacement || replacement != "" && (len(replacement) != len(base) || strings.Trim(replacement, "0123456789abcdef") != "") {
		return empty, errMemory
	}
	w := primaryWithdrawal{s.Branch, base, path, original, replacement}
	if !s.maintainable() || !s.primaryCurrent(base) || ctx.Err() != nil {
		return empty, errMemory
	}
	// Never expose a partially encoded hold to another process. The
	// checkout lock serializes installation with all other withdrawals.
	f, err := os.CreateTemp(s.common, "rio-withdrawal-*")
	if err != nil {
		s.primary.failed.Store(true)
		return empty, errMemory
	}
	defer os.Remove(f.Name())
	defer f.Close()
	s.primary.observe("marker-created")
	err = json.NewEncoder(f).Encode(w.record())
	if err == nil {
		err = f.Sync()
	}
	if e := f.Close(); e != nil || err != nil || !s.primaryCurrent(base) || ctx.Err() != nil {
		return empty, errMemory
	}
	if os.Rename(f.Name(), filepath.Join(s.common, pendingName)) != nil || syncPrimaryDirectory(s.common) != nil || !s.primaryHead(base) {
		return empty, errMemory
	}
	s.primary.observe("marker-synced")
	if !s.canPublish(w) {
		return empty, errMemory
	}
	return w, nil
}

func (s *memorySource) pending() (primaryWithdrawal, error) {
	var w primaryWithdrawal
	if !s.maintainable() {
		return w, errMemory
	}
	w, err := s.withdrawalState()
	if err != nil || w.Branch != s.Branch || !s.permits(w.Path) {
		return primaryWithdrawal{}, errMemory
	}
	return w, nil
}

// A Secondary must honor withdrawal even if Primary has been disabled.
func (s *memorySource) withdrawalState() (primaryWithdrawal, error) {
	var w primaryWithdrawal
	if s.common == "" {
		return w, nil
	}
	data, err := s.metadata(pendingName, 64<<10)
	if os.IsNotExist(err) {
		return w, nil
	}
	var record withdrawalRecord
	if err != nil || json.Unmarshal(data, &record) != nil || record != record.Change.record() {
		return w, errMemory
	}
	w = record.Change
	if w.Branch == "" || !memoryPath(w.Path) || !primaryPath(w.Path) || w.Original == "" || w.Base == "" {
		return primaryWithdrawal{}, errMemory
	}
	return w, nil
}

// Reject work from before a withdrawal or a change of registration.
func (s *memorySource) canPublish(w primaryWithdrawal) bool {
	pending, err := s.pending()
	return err == nil && pending == w && s.primaryHead(w.Base)
}

// Require the current local branch tip and the exact intended effect.
func (s *memorySource) reconcile(ctx context.Context, w primaryWithdrawal, confirmed string) error {
	if !s.maintainable() {
		return errMemory
	}
	lock, err := s.lockRecovery()
	if err != nil {
		return errMemory
	}
	defer lock.Close()
	return s.reconcileLocked(ctx, w, confirmed)
}

func (s *memorySource) reconcileLocked(ctx context.Context, w primaryWithdrawal, confirmed string) error {
	current, err := s.pending()
	if err != nil || current != w || confirmed == w.Base || !s.primaryHead(confirmed) {
		return errMemory
	}
	if _, err = s.git(ctx, 128, "merge-base", "--is-ancestor", w.Base, confirmed); err != nil {
		return errMemory
	}
	if !s.withdrawalTree(ctx, confirmed, w, w.Path) {
		return errMemory
	}
	// Both the retained revision and the next startup tip must be free of
	// identical copies before we retire the checkout-wide suppression marker.
	retained := make(map[*memoryBinding]string)
	tips := make(map[string]string)
	for _, other := range s.registry.Sources {
		if other.Kind != "git" {
			continue
		}
		b := other.baseline
		bound := b != nil && os.SameFile(b.common, s.commonInfo) && os.SameFile(b.checkout, s.checkoutInfo)
		if bound {
			if other.Branch == s.Branch {
				retained[b] = confirmed
				continue
			}
			if base := b.Load(); base != nil {
				retained[b] = base.commit
			}
		} else {
			// Disabled registrations have no live binding. Match aliases by
			// filesystem identity without opening the source for reads.
			root, err := os.Stat(other.configuredRoot)
			if other.Branch == s.Branch || other.configuredRoot != s.configuredRoot && (err != nil || !os.SameFile(root, s.identity)) {
				continue
			}
		}
		branch := memorySource{Root: s.Root, registry: s.registry, Branch: other.Branch}
		tip, err := branch.localTip(ctx)
		if err != nil || tip != "" && !s.withdrawalTree(ctx, tip, w, "") {
			return errMemory
		}
		tips[other.Branch] = tip
		if bound && b.Load() == nil && !other.Disabled && !other.unavailable {
			// Startup may reconcile before this registration initializes.
			// Bind exactly the verified tip, never a later ref observation.
			// An absent branch stays unreadable for this registration.
			retained[b] = tip
		}
		if pin := retained[b]; pin != "" && pin != tip && !s.withdrawalTree(ctx, pin, w, "") {
			return errMemory
		}
	}
	// A branch can move while a different tree is being checked.
	for name, tip := range tips {
		branch := memorySource{Root: s.Root, registry: s.registry, Branch: name}
		if now, err := branch.localTip(ctx); err != nil || now != tip {
			return errMemory
		}
	}
	if current, err = s.pending(); err != nil || current != w || !s.primaryHead(confirmed) || ctx.Err() != nil {
		return errMemory
	}
	previous, ok := s.storeGeneration()
	if !ok {
		return errMemory
	}
	next := newConversationID()
	// If retirement stops after the generation is visible, keep unrelated
	// documents readable only under this exact pending withdrawal.
	if err := s.advanceRecoveryGeneration(next); err != nil {
		s.retainPending(w, previous, next, retained)
		return errMemory
	}
	s.primary.observe("generation-written")
	if !s.primaryHead(confirmed) || ctx.Err() != nil {
		s.retainPending(w, previous, next, retained)
		return errMemory
	}
	s.primary.observe("withdrawal-verified")
	if err := os.Remove(filepath.Join(s.common, pendingName)); err != nil || syncPrimaryDirectory(s.common) != nil {
		s.retainPending(w, previous, next, retained)
		return errMemory
	}
	if !s.adopt(confirmed) {
		return errMemory
	}
	// Invalidate prior handles without advancing other branches.
	verified := s.baseline.Load()
	for b, commit := range retained {
		b.Store(&memoryBaseline{commit: commit, store: verified.store})
	}
	return nil
}

// The caller holds the recovery lock. Rebind only verified pins from
// this checkout, without advancing their commits or authorizing a retry.
func (s *memorySource) retainPending(w primaryWithdrawal, previous, next string, retained map[*memoryBinding]string) {
	if !s.rootBound() || !s.checkoutBound() {
		return
	}
	if active, err := s.withdrawalState(); err != nil || active != w {
		return
	}
	if current, ok := s.storeGeneration(); !ok || current != next {
		return
	}
	retain := func(b *memoryBinding) {
		if pin := b.Load(); pin != nil && pin.store == previous && pin.pending == nil {
			b.CompareAndSwap(pin, &memoryBaseline{commit: pin.commit, store: next, pending: &w})
		}
	}
	retain(s.baseline)
	for b := range retained {
		retain(b)
	}
}

// Every tree must exclude the original blob. Only the Primary tree
// must also prove the requested replacement at the target path.
func (s *memorySource) withdrawalTree(ctx context.Context, commit string, w primaryWithdrawal, target string) bool {
	tree, err := s.git(ctx, s.primary.registry.Limits.Scan, "ls-tree", "-rz", commit)
	if err != nil {
		return false
	}
	seen := ""
	for line := range bytes.SplitSeq(tree, []byte{0}) {
		if len(line) == 0 {
			continue
		}
		meta, path, ok := strings.Cut(string(line), "\t")
		fields := strings.Fields(meta)
		if !ok || len(fields) != 3 || fields[2] == w.Original {
			return false
		}
		if path == target {
			if !strings.HasPrefix(fields[0], "100") {
				return false
			}
			seen = fields[2]
		}
	}
	return target == "" || seen == w.Replacement
}

// Discard the superseded version and byte-identical aliases. For a
// partial correction expose only unchanged lines, never the unsynced
// replacement or a stale excerpt. Preserve original line numbers.
func (s *memorySource) visibleDocument(ctx context.Context, path string, data []byte, limit int) ([]byte, error) {
	w, err := s.withdrawalState()
	if err != nil {
		return nil, errMemory
	}
	if w.Original == "" {
		return data, nil
	}
	oid, err := s.gitInput(ctx, 128, "", data, "hash-object", "--stdin")
	if err != nil {
		return nil, errMemory
	}
	blob := strings.TrimSpace(string(oid))
	if blob != w.Original {
		// A distinct blob read under a Secondary's own grant is fresh
		// external evidence. Its path is relative to that registration.
		if s.primary != nil && path == w.Path && blob != w.Replacement {
			return nil, errMemory
		}
		return data, nil
	}
	if w.Replacement == "" {
		return nil, errMemory
	}
	updated, err := s.git(ctx, limit, "cat-file", "blob", w.Replacement)
	if err != nil {
		return nil, errMemory
	}
	old, next := bytes.Split(data, []byte("\n")), bytes.Split(updated, []byte("\n"))
	first := 0
	for first < len(old) && first < len(next) && bytes.Equal(old[first], next[first]) {
		first++
	}
	end, n := len(old), len(next)
	for end > first && n > first && bytes.Equal(old[end-1], next[n-1]) {
		end--
		n--
	}
	clear(old[first:end])
	return bytes.Join(old, []byte("\n")), nil
}
