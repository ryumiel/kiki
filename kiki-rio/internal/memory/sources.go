// Package memory owns source snapshots, document access, local publication,
// recovery and explicitly requested transfers for Rio.
package memory

import (
	"bytes"
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"io"
	"io/fs"
	"log"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync/atomic"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

const operationTimeout = 30 * time.Second

func newID() string {
	var id [16]byte
	rand.Read(id[:])
	return hex.EncodeToString(id[:])
}

var errLinkedMemory = errors.New("Rio Memory does not support linked Git worktrees. Use the main working directory or an independent clone")
var errScanLimit = errors.New("memory scan limit reached")
var errMissingRef = errors.New("Git reference does not exist")
var ErrScanLimit = errScanLimit
var errMemory = sources.ErrInvalid

type Source struct {
	*sources.SourceRef
	configuredRoot string
	unavailable    bool
	registry       *Registry
	baseline       *memoryBinding
	primary        *primaryStore
	generation     string
	identity       fs.FileInfo
	common         string
	commonInfo     fs.FileInfo
	checkoutInfo   fs.FileInfo
}

// Only the in-process agent harness binds an isolated local Git origin.
// It cannot be enabled by registry JSON or provider input.
type FixtureOriginKey struct{}

type Registry struct {
	*sources.Registry
	designations  atomic.Pointer[instructionDesignations]
	allowsRole    func(string, string) bool
	fixtureOrigin string
	StartGit      GitStart
	Sources       []*Source
	Overlaps      [][2]string
}

// Open performs local recovery before publishing the initial baselines.
func Open(ctx context.Context, name string, policy InstructionPolicy) (*Registry, error) {
	if name == "" {
		return nil, nil
	}
	r, err := readRegistrations(name)
	if err != nil {
		return nil, err
	}
	// A valid registration can point to a missing or damaged checkout.
	// Isolate it just as Reload does, before recovery or publication.
	if err := r.bindSources(ctx, true); err != nil {
		return nil, err
	}
	for _, s := range r.Sources {
		if s.writable(true) {
			s.recoverChanges(ctx)
		}
	}
	r.initializeBaselines(ctx, nil)
	if err := r.restoreDesignations(policy); err != nil {
		return nil, err
	}
	return r, nil
}

func readRegistrations(name string) (*Registry, error) {
	reg, err := sources.Read(name)
	if err != nil {
		return nil, err
	}
	return memoryBindings(reg), nil
}

func memoryBindings(reg *sources.Registry) *Registry {
	r := &Registry{Registry: reg}
	for _, ref := range reg.Sources {
		r.Sources = append(r.Sources, &Source{SourceRef: ref, configuredRoot: filepath.Clean(ref.Root)})
	}
	return r
}

func (r *Registry) bindSources(ctx context.Context, partial bool) error {
	r.fixtureOrigin, _ = ctx.Value(FixtureOriginKey{}).(string)
	for _, s := range r.Sources {
		if s.Disabled {
			continue
		}
		if err := r.bindSource(ctx, s); err != nil {
			if errors.Is(err, errLinkedMemory) {
				log.Printf("memory source %s inactive: %v", s.ID, err)
			} else if !partial || ctx.Err() != nil {
				return err
			}
			// A failed binding never acquires a grant. Keep it in the
			// coverage calculation so a healthy lookup reports partial.
			s.unavailable = true
		}
	}
	r.detectOverlaps()
	return nil
}

func (r *Registry) bindSource(ctx context.Context, s *Source) error {
	if s.Disabled {
		return errMemory
	}
	ctx, cancel := context.WithTimeout(ctx, operationTimeout)
	defer cancel()
	var err error
	s.registry = r
	r.StartGit, _ = ctx.Value(GitStartKey{}).(GitStart)
	s.configuredRoot = filepath.Clean(s.Root)
	s.Root, err = filepath.EvalSymlinks(s.configuredRoot)
	if err != nil {
		return errMemory
	}
	s.identity, err = os.Stat(s.Root)
	if err != nil || !s.identity.IsDir() {
		return errMemory
	}
	s.generation = newID()
	s.common, err = s.repository(ctx)
	if err != nil {
		return err
	}
	s.checkoutInfo, s.commonInfo = checkoutIdentity(s.Root)
	expected, err := os.Stat(s.common)
	if err != nil || s.commonInfo == nil || !os.SameFile(expected, s.commonInfo) {
		return errMemory
	}
	s.baseline = &memoryBinding{root: s.identity, checkout: s.checkoutInfo, common: s.commonInfo}
	if _, err = s.git(ctx, 128, "check-ref-format", "refs/heads/"+s.Branch); err != nil {
		return errMemory
	}
	if s.Kind == "primary" {
		s.primary = &primaryStore{identity: s.commonInfo, registry: r}
		if !s.checkoutBound() {
			return errMemory
		}
	}
	return ctx.Err()
}

// Duplicate material is advisory. Lookup and recovery use the selected
// registration's own identity and grants, never this list.
func (r *Registry) detectOverlaps() {
	roots := make([]string, len(r.Sources))
	common := make([]fs.FileInfo, len(r.Sources))
	for i, s := range r.Sources {
		roots[i] = filepath.Clean(s.Root)
		common[i] = s.commonInfo
		if s.identity == nil {
			if real, err := filepath.EvalSymlinks(roots[i]); err == nil {
				roots[i] = real
				_, common[i] = checkoutIdentity(real)
			}
		}
	}
	for i, s := range r.Sources {
		for j, other := range r.Sources[:i] {
			shared := common[i] != nil && common[j] != nil && os.SameFile(common[i], common[j])
			if shared || memoryOverlap(roots[i], roots[j]) {
				r.Overlaps = append(r.Overlaps, [2]string{other.ID, s.ID})
			}
		}
	}
}

func (r *Registry) IsCurrent() bool {
	return r != nil && r.Registry.Current()
}

func memoryOverlap(a, b string) bool {
	for _, pair := range [][2]string{{a, b}, {b, a}} {
		// A missing volume still permits an exact or nested path warning.
		rel, relErr := filepath.Rel(pair[0], pair[1])
		lexical := relErr == nil && filepath.IsLocal(rel)
		root, err := os.Stat(pair[0])
		if err != nil {
			if lexical {
				return true
			}
			continue
		}
		for p := pair[1]; ; p = filepath.Dir(p) {
			info, err := os.Stat(p)
			if err != nil {
				if lexical {
					return true
				}
				break
			}
			if os.SameFile(info, root) {
				return true
			}
			if filepath.Dir(p) == p {
				break
			}
		}
	}
	return false
}

func (s *Source) readable() bool {
	if s.unavailable || !s.Active() {
		return false
	}
	if s.Kind == "primary" {
		return s.primary != nil && !s.primary.failed.Load()
	}
	_, err := s.withdrawalState()
	return err == nil
}

func (s *Source) permits(p string) bool {
	return s.readable() && (s.Kind != "primary" || primaryPath(p)) && sources.ValidPath(p) && strings.EqualFold(filepath.Ext(p), ".md")
}

func (s *Source) git(ctx context.Context, limit int, args ...string) ([]byte, error) {
	return s.gitInput(ctx, limit, "", nil, args...)
}

func (s *Source) gitInput(ctx context.Context, limit int, index string, input []byte, args ...string) ([]byte, error) {
	var env []string
	if s.registry != nil && s.registry.fixtureOrigin != "" {
		env = []string{"GIT_CONFIG_NOSYSTEM=1", "GIT_CONFIG_GLOBAL=" + os.DevNull, "GIT_ALLOW_PROTOCOL=file"}
	}
	return s.runMemoryGit(ctx, limit, s.Root, index, input, env, nil, args...)
}

// A registration may observe the fully prepared command in process. Keep
// start separate from completion: only start belongs under the push lock.
type GitStartKey struct{}
type GitStart func(*exec.Cmd) (func() GitResult, error)

type GitResult struct {
	Output   []byte
	ReadErr  error
	WaitErr  error
	ExitCode int
}

func (s *Source) runMemoryGit(ctx context.Context, limit int, root, index string, input []byte, env []string, dispatch *memoryPush, args ...string) ([]byte, error) {
	cmd := exec.CommandContext(ctx, "git", append([]string{"--no-lazy-fetch", "--no-replace-objects", "--literal-pathspecs", "-C", root}, args...)...)
	cmd.Env = []string{}
	for _, v := range os.Environ() {
		if !strings.HasPrefix(strings.ToUpper(v), "GIT_") {
			cmd.Env = append(cmd.Env, v)
		}
	}
	cmd.Env = append(cmd.Env, "GIT_OPTIONAL_LOCKS=0", "GIT_NO_LAZY_FETCH=1", "GIT_TERMINAL_PROMPT=0")
	cmd.Env = append(cmd.Env, env...)
	if index != "" {
		cmd.Env = append(cmd.Env, "GIT_INDEX_FILE="+index)
	}
	if input != nil {
		cmd.Stdin = bytes.NewReader(input)
	}
	var finish func() GitResult
	start := func() error {
		var err error
		finish, err = s.registry.StartGit(cmd)
		return err
	}
	var out io.ReadCloser
	var err error
	if s.registry == nil || s.registry.StartGit == nil {
		out, err = cmd.StdoutPipe()
		if err != nil {
			return nil, errMemory
		}
		start = cmd.Start
	}
	if dispatch != nil {
		// The caller holds the checkout lock. Serialize only process start
		// with policy replacement, never the network round trip.
		err = dispatch.start(start)
	} else {
		err = start()
	}
	if err != nil {
		if out != nil {
			out.Close()
		}
		if _, ok := err.(syncBlock); ok {
			return nil, err
		}
		return nil, errMemory
	}
	var result GitResult
	if out != nil {
		// A transport child can retain the pipe after Git exits on cancellation.
		stop := context.AfterFunc(ctx, func() { out.Close() })
		result.Output, result.ReadErr = io.ReadAll(io.LimitReader(out, int64(limit)+1))
		stop()
		out.Close()
		if len(result.Output) > limit {
			_ = cmd.Process.Kill()
		}
		result.WaitErr = cmd.Wait()
		if exit, ok := result.WaitErr.(*exec.ExitError); ok {
			result.ExitCode = exit.ExitCode()
		}
	} else {
		result = finish()
	}
	if len(result.Output) > limit {
		return nil, errScanLimit
	}
	if result.ReadErr == nil && ctx.Err() == nil {
		if result.ExitCode == 1 && len(args) == 3 && args[0] == "symbolic-ref" && args[1] == "--quiet" && args[2] == "HEAD" {
			return nil, errDetachedHead
		}
		if result.ExitCode == 1 && len(args) == 4 && args[0] == "merge-base" && args[1] == "--is-ancestor" {
			return nil, errNotAncestor
		}
		if result.ExitCode == 2 && len(args) == 4 && args[0] == "remote" && args[1] == "get-url" {
			return nil, errNoOrigin
		}
	}
	// Only show-ref --exists distinguishes a missing ref (2) from a lookup error (1).
	if result.ExitCode == 2 && result.ReadErr == nil && ctx.Err() == nil &&
		len(args) == 3 && args[0] == "show-ref" && args[1] == "--exists" {
		return nil, errMissingRef
	}
	if result.WaitErr != nil || result.ExitCode != 0 || result.ReadErr != nil {
		return nil, errMemory
	}
	return result.Output, nil
}

func (s *Source) repository(ctx context.Context) (string, error) {
	raw, err := s.git(ctx, 32768, "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir")
	admin, shared, ok := strings.Cut(strings.TrimSuffix(string(raw), "\n"), "\n")
	if err != nil || !ok || shared == "" || strings.Contains(shared, "\n") {
		return "", errMemory
	}
	// Only a linked worktree has a different per-worktree Git directory.
	if admin != shared {
		return "", errLinkedMemory
	}
	common, err := filepath.EvalSymlinks(shared)
	if err != nil || common == "" {
		return "", errMemory
	}
	top, err := s.git(ctx, 32768, "rev-parse", "--show-toplevel")
	if err != nil {
		return "", errMemory
	}
	info, err := os.Stat(strings.TrimRight(string(top), "\r\n"))
	if err != nil || !os.SameFile(info, s.identity) {
		return "", errMemory
	}
	return common, nil
}

// Keep the selected registration bound to the same directory even if
// its configured alias moves while the original checkout remains intact.
func (s *Source) rootBound() bool {
	if s.configuredRoot != "" && s.configuredRoot != s.Root {
		info, err := os.Stat(s.configuredRoot)
		if err != nil || !os.SameFile(info, s.identity) {
			return false
		}
	}
	// The resolved directory itself must not become a symlink back to the
	// moved checkout, even though following it still yields the same ID.
	info, err := os.Lstat(s.Root)
	return err == nil && info.IsDir() && os.SameFile(info, s.identity)
}

func (s *Source) revision(ctx context.Context) (string, error) {
	if !s.readable() {
		return "", errMemory
	}
	if ctx.Err() != nil {
		return "", ctx.Err()
	}
	if !s.rootBound() {
		return "", errMemory
	}
	if common, err := s.repository(ctx); err != nil || common != s.common || common != "" && !s.checkoutBound() {
		return "", errMemory
	}
	rev, err := s.resolveCommit(ctx)
	if err != nil || !s.readable() {
		return "", errMemory
	}
	return rev, nil
}

func (s *Source) resolveCommit(ctx context.Context) (string, error) {
	rev, err := s.localTip(ctx)
	if err != nil || rev == "" {
		return "", errMemory
	}
	return rev, nil
}

func (s *Source) verifyCommit(ctx context.Context, rev string) error {
	kind, err := s.git(ctx, 128, "cat-file", "-t", rev)
	if err != nil || strings.TrimSpace(string(kind)) != "commit" {
		return errMemory
	}
	return nil
}

func privateReportRoot() string {
	root, err := os.UserConfigDir()
	if err != nil {
		return ""
	}
	return filepath.Join(root, "Kiki", "Rio", "Feedback")
}

func insideFeedback(dir string) bool {
	// The configuration root can move or be unavailable after a restart.
	// A host ledger still identifies a private store under its original path.
	var private os.FileInfo
	if root := privateReportRoot(); root != "" {
		private, _ = os.Stat(root)
	}
	for p := dir; ; p = filepath.Dir(p) {
		if private != nil {
			info, err := os.Stat(p)
			if err != nil || os.SameFile(info, private) {
				return true
			}
		}
		if name := filepath.Base(p); len(name) == 2*sha256.Size {
			if _, err := hex.DecodeString(name); err == nil {
				if _, err = os.Lstat(filepath.Join(p, "outbox.db")); !os.IsNotExist(err) {
					return true
				}
			}
		}
		if filepath.Dir(p) == p {
			return false
		}
	}
}

func (s *Source) document(ctx context.Context, path, rev string, limit int) ([]byte, string, error) {
	if !s.permits(path) {
		return nil, "", errMemory
	}
	return s.regularBlob(ctx, path, rev, limit)
}

// ActivityDefinition is a separate, explicit read. It never supplies a
// document handle to search, citation or maintenance.
func (ref Reference) ActivityDefinition(ctx context.Context, path string, limit int) ([]byte, error) {
	s := ref.source
	if s == nil || s.Kind != "git" || !s.AllowInstructions || !ref.Valid() ||
		!sources.ValidPath(path) || filepath.Base(path) != "activity.yaml" {
		return nil, errMemory
	}
	b, _, err := s.regularBlob(ctx, path, ref.revision, limit)
	return b, err
}

func (s *Source) regularBlob(ctx context.Context, path, rev string, limit int) ([]byte, string, error) {
	if rev == "" || limit < 1 || ctx.Err() != nil {
		return nil, "", errMemory
	}
	entry, err := s.git(ctx, 32768, "ls-tree", "-z", rev, "--", path)
	if err != nil || !bytes.HasPrefix(entry, []byte("100")) || !bytes.HasSuffix(entry, []byte("\t"+path+"\x00")) {
		return nil, "", errMemory
	}
	b, err := s.git(ctx, limit, "cat-file", "blob", rev+":"+path)
	if err != nil {
		return nil, "", err
	}
	b, err = s.visibleDocument(ctx, path, b, limit)
	return b, rev, err
}

func (s *Source) workingDocument(ctx context.Context, path string, limit int) ([]byte, string, error) {
	if !s.permits(path) || limit < 1 || ctx.Err() != nil {
		return nil, "", errMemory
	}
	root, err := os.OpenRoot(s.Root)
	if err != nil {
		return nil, "", errMemory
	}
	defer root.Close()
	if info, err := root.Stat("."); err != nil || !os.SameFile(info, s.identity) {
		return nil, "", errMemory
	}
	var before fs.FileInfo
	var name string
	for part := range strings.SplitSeq(path, "/") {
		if ctx.Err() != nil {
			return nil, "", ctx.Err()
		}
		name = filepath.Join(name, part)
		info, err := root.Lstat(name)
		before = info
		if err == nil && info.IsDir() {
			if _, e := root.Lstat(filepath.Join(name, ".git")); !os.IsNotExist(e) {
				return nil, "", errMemory
			}
		}
		if err != nil || info.Mode()&os.ModeSymlink != 0 || name == filepath.FromSlash(path) && !info.Mode().IsRegular() {
			return nil, "", errMemory
		}
	}
	if ctx.Err() != nil {
		return nil, "", ctx.Err()
	}
	f, err := root.Open(name)
	if err != nil {
		return nil, "", errMemory
	}
	defer f.Close()
	info, err := f.Stat()
	if err == nil && info.Size() > int64(limit) {
		return nil, "", errScanLimit
	}
	if err != nil || !info.Mode().IsRegular() || !memorySingleLink(f, info) || insideFeedback(filepath.Dir(filepath.Join(s.Root, path))) {
		return nil, "", errMemory
	}
	if ctx.Err() != nil {
		return nil, "", ctx.Err()
	}
	b, err := io.ReadAll(io.LimitReader(f, int64(limit)+1))
	after, e := root.Lstat(name)
	if err != nil || e != nil || len(b) > limit || !os.SameFile(info, before) || !os.SameFile(info, after) || info.Size() != int64(len(b)) || !after.ModTime().Equal(info.ModTime()) {
		return nil, "", errMemory
	}
	sum := sha256.Sum256(b)
	b, err = s.visibleDocument(ctx, path, b, limit)
	return b, hex.EncodeToString(sum[:]), err
}

// Keep only target identity and the revision through temporary loss of access.
// A replacement registry always supplies its own live grants.
type memoryBinding struct {
	root, checkout, common fs.FileInfo
	atomic.Pointer[memoryBaseline]
}

// A nil baseline means unavailable. An empty commit records a verified
// missing branch. Only an unborn Primary can use it for a first save.
type memoryBaseline struct {
	commit, store, next string
	pending             *primaryWithdrawal
}

func (s *Source) registrationTip(ctx context.Context) (string, error) {
	if s.Kind == "primary" {
		return s.localTip(ctx)
	}
	return s.resolveCommit(ctx)
}

func (s *Source) adopt(commit string) bool {
	if store, ok := s.storeGeneration(); ok && s.rootBound() && s.checkoutBound() {
		s.baseline.Store(&memoryBaseline{commit: commit, store: store})
		return true
	}
	return false
}

func (s *Source) previousBinding(old *Registry) *memoryBinding {
	if old == nil {
		return nil
	}
	for _, prev := range old.Sources {
		b := prev.baseline
		if b == nil || prev.ID != s.ID || prev.Kind != s.Kind || prev.Branch != s.Branch ||
			prev.configuredRoot != s.configuredRoot {
			continue
		}
		if s.Disabled || s.unavailable || (os.SameFile(b.root, s.identity) && os.SameFile(b.checkout, s.checkoutInfo) && os.SameFile(b.common, s.commonInfo)) {
			return b
		}
	}
	return nil
}

func (r *Registry) initializeBaselines(parent context.Context, old *Registry) {
	// Recovery on a new Primary must see all retained bindings regardless
	// of registration order.
	var fresh []*Source
	for _, s := range r.Sources {
		if prev := s.previousBinding(old); prev != nil {
			s.baseline = prev
			continue
		}
		if !s.Disabled && !s.unavailable {
			fresh = append(fresh, s)
		}
	}
	for _, s := range fresh {
		// Journal recovery or an earlier Primary in this loop may already
		// have verified and installed this Secondary's startup revision.
		if s.Kind == "git" && s.baseline.Load() != nil {
			continue
		}
		ctx, cancel := context.WithTimeout(parent, operationTimeout)
		s.initializeBaseline(ctx)
		cancel()
	}
}

func (s *Source) initializeBaseline(ctx context.Context) {
	// Read the withdrawal generation first. A concurrent forget must never
	// pair a pre-withdrawal commit with the new generation.
	store, ok := s.storeGeneration()
	if !ok {
		return
	}
	tip, err := s.registrationTip(ctx)
	if err != nil || !s.rootBound() || !s.checkoutBound() {
		return
	}
	if s.primary != nil {
		s.primary.observe("baseline-resolved")
	}
	s.baseline.Store(&memoryBaseline{commit: tip, store: store})
	if s.Maintainable() && !s.unblocked() {
		ref := Reference{source: s, revision: tip}
		ref.reconcileSynced(ctx)
	}
}

// Reload preserves pins for matching registrations. On a designation
// failure the caller may observe denials but must not install the result.
func Reload(ctx context.Context, name string, old *Registry, policy InstructionPolicy) (*Registry, error) {
	r, err := readRegistrations(name)
	if err != nil {
		return nil, err
	}
	if err := r.bindSources(ctx, true); err != nil {
		return nil, err
	}
	r.initializeBaselines(ctx, old)
	if err := r.restoreDesignations(policy); err != nil {
		return r, err
	}
	return r, nil
}

// Rebind keeps the original pin across a registry replacement. The
// replacement must still describe the same checkout and registration.
func (ref Reference) Rebind(s *Source) (Reference, bool) {
	if ref.source == nil || s.ID != ref.source.ID || s.baseline == nil || s.baseline != ref.source.baseline {
		return Reference{}, false
	}
	ref.source = s
	return ref, true
}

// RebindRead also requires the original Activity and ordinary read grant.
// Instruction callers separately check their role and target grant.
func (r *Registry) RebindRead(ref Reference) (Reference, bool) {
	for _, s := range r.Sources {
		if next, ok := ref.Rebind(s); ok && s.Activity == ref.source.Activity && s.Permission == ref.source.Permission {
			return next, true
		}
	}
	return Reference{}, false
}
