package voice

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"log"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync/atomic"
)

var errLinkedMemory = errors.New("Rio Memory does not support linked Git worktrees. Use the main working directory or an independent clone")
var errScanLimit = errors.New("memory scan limit reached")
var errMissingRef = errors.New("Git reference does not exist")
var errMemory = errors.New("invalid or unavailable Rio memory source")

type memoryLimits struct {
	Calls   int `json:"calls"`
	Sources int `json:"sources"`
	Query   int `json:"query_bytes"`
	Scan    int `json:"scan_bytes"`
	Entries int `json:"entries"`
	Hits    int `json:"hits"`
	Output  int `json:"result_bytes"`
	Millis  int `json:"timeout_ms"`
}

type memorySource struct {
	AllowInstructions  bool     `json:"allow_instructions,omitempty"`
	InstructionTargets []string `json:"instruction_targets,omitempty"`
	configuredRoot     string
	unavailable        bool
	registry           *memoryRegistry
	ID                 string `json:"id"`
	Root               string `json:"root"`
	Kind               string `json:"kind"`
	Activity           string `json:"activity"`
	baseline           *memoryBinding
	Disabled           bool   `json:"disabled,omitempty"`
	Permission         string `json:"permission,omitempty"`
	Branch             string `json:"branch,omitempty"`
	primary            *primaryStore
	generation         string
	identity           fs.FileInfo
	common             string
	commonInfo         fs.FileInfo
	checkoutInfo       fs.FileInfo
}

// Only the in-process agent harness binds an isolated local Git origin.
// It cannot be enabled by registry JSON or provider input.
type fixtureOriginKey struct{}

type memoryRegistry struct {
	GeneralInstructions    []instructionRef `json:"general_instructions,omitempty"`
	designations           atomic.Pointer[instructionDesignations]
	fixtureOrigin          string
	DisableMaintenance     bool     `json:"disable_maintenance,omitempty"`
	RetainActivityOutcomes []string `json:"retain_activity_outcomes,omitempty"`
	Revision               string   `json:"revision,omitempty"`
	configDigest           string
	Sources                []*memorySource `json:"sources"`
	Limits                 memoryLimits    `json:"limits"`
	config                 string
	file                   fs.FileInfo
	retired                atomic.Bool
	overlaps               [][2]string
}

// Go's JSON struct binding folds names even with DisallowUnknownFields.
// The operator and tool schemas use only lowercase ASCII keys. Check the
// decoded names (including escaped letters) before binding any policy.
func canonicalMemoryKeys(value any) bool {
	switch v := value.(type) {
	case map[string]any:
		for key, child := range v {
			if key == "" || strings.Trim(key, "abcdefghijklmnopqrstuvwxyz_") != "" || !canonicalMemoryKeys(child) {
				return false
			}
		}
	case []any:
		for _, child := range v {
			if !canonicalMemoryKeys(child) {
				return false
			}
		}
	}
	return true
}

func decodeMemory(data []byte, dst any) bool {
	var fields map[string]any
	if json.Unmarshal(data, &fields) != nil || fields == nil || !canonicalMemoryKeys(fields) {
		return false
	}
	d := json.NewDecoder(bytes.NewReader(data))
	d.DisallowUnknownFields()
	return uniqueCapabilityFields(data) && d.Decode(dst) == nil
}

func loadMemory(ctx context.Context, name string) (*memoryRegistry, error) {
	if name == "" {
		return nil, nil
	}
	r, err := readRegistrations(name)
	if err != nil {
		return nil, err
	}
	if err := r.bindSources(ctx, false); err != nil {
		return nil, err
	}
	for _, s := range r.Sources {
		if s.writable(true) {
			s.recoverChanges(ctx)
		}
	}
	r.initializeBaselines(ctx, nil)
	if err := r.restoreDesignations(); err != nil {
		return nil, err
	}
	return r, nil
}

// Reading the stored policy must not require mounting any of its roots.
// Only bindSources grants access to the actual files.
func readRegistrations(name string) (*memoryRegistry, error) {
	f, err := os.Open(name)
	if err != nil {
		return nil, errMemory
	}
	defer f.Close()
	info, err := f.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Size() > 1<<20 {
		return nil, errMemory
	}
	raw, err := io.ReadAll(io.LimitReader(f, 1<<20))
	if err != nil {
		return nil, errMemory
	}
	r, err := parseRegistry(name, info, raw)
	if err != nil {
		return nil, err
	}
	// Include the file identity as well as the whole policy. A persisted
	// revision may be absent or copied between independently managed files.
	identity, err := memoryFileID(f, info)
	if err != nil {
		return nil, err
	}
	digest := sha256.New()
	fmt.Fprintf(digest, "%s:%d:", identity, info.ModTime().UnixNano())
	digest.Write(raw)
	r.configDigest = hex.EncodeToString(digest.Sum(nil))
	r.Revision = r.configDigest
	return r, nil
}

func parseRegistry(name string, info fs.FileInfo, raw []byte) (*memoryRegistry, error) {
	r := &memoryRegistry{config: name, file: info, Limits: memoryLimits{6, 8, 256, 8 << 20, 4096, 16, 16 << 10, 5000}}
	if !decodeMemory(raw, r) || len(r.GeneralInstructions) > 16 {
		return nil, errMemory
	}
	l := r.Limits
	if l.Calls < 1 || l.Calls > 254 || l.Sources < 1 || l.Query < 1 || l.Scan < 1 || l.Scan > 1<<30 || l.Entries < 1 || l.Hits < 1 || l.Output < 64 || l.Output > maxLine/2 || l.Millis < 1 || l.Millis > 60000 {
		return nil, errMemory
	}
	for _, id := range r.RetainActivityOutcomes {
		if !isCapabilityID(id) {
			return nil, errMemory
		}
	}
	primary := false
	for i, s := range r.Sources {
		if s == nil || !isCapabilityID(s.ID) || s.Activity != "" && !isCapabilityID(s.Activity) || !filepath.IsAbs(s.Root) {
			return nil, errMemory
		}
		if s.Permission != "" && s.Permission != "read_only" && s.Permission != "read_write" || !memoryPath(s.Branch) || strings.HasPrefix(s.Branch, "-") || strings.HasPrefix(s.Branch, "refs/") {
			return nil, errMemory
		}
		switch s.Kind {
		case "primary":
			if primary || s.Activity != "" {
				return nil, errMemory
			}
			primary = true
		case "git":
		default:
			return nil, errMemory
		}
		s.configuredRoot = filepath.Clean(s.Root)
		for _, other := range r.Sources[:i] {
			if other.ID == s.ID {
				return nil, errMemory
			}
		}
	}
	return r, nil
}

func (r *memoryRegistry) bindSources(ctx context.Context, partial bool) error {
	r.fixtureOrigin, _ = ctx.Value(fixtureOriginKey{}).(string)
	// Partial reload may tolerate missing checkouts, never invalid policy.
	// Ask Git about the ref without opening the configured root.
	if partial {
		for _, s := range r.Sources {
			check, cancel := context.WithTimeout(ctx, generationTimeout)
			_, err := (&memorySource{Root: "."}).git(check, 128, "check-ref-format", "refs/heads/"+s.Branch)
			cancel()
			if err != nil {
				return errMemory
			}
		}
	}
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

func (r *memoryRegistry) bindSource(ctx context.Context, s *memorySource) error {
	if s.Disabled {
		return errMemory
	}
	ctx, cancel := context.WithTimeout(ctx, generationTimeout)
	defer cancel()
	var err error
	s.registry = r
	s.configuredRoot = filepath.Clean(s.Root)
	s.Root, err = filepath.EvalSymlinks(s.configuredRoot)
	if err != nil {
		return errMemory
	}
	s.identity, err = os.Stat(s.Root)
	if err != nil || !s.identity.IsDir() {
		return errMemory
	}
	s.generation = newConversationID()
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
func (r *memoryRegistry) detectOverlaps() {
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
				r.overlaps = append(r.overlaps, [2]string{other.ID, s.ID})
			}
		}
	}
}

// A configuration is a single registration lifetime. Replacing the file
// withdraws the entire snapshot. A restart assigns fresh generations.
func (r *memoryRegistry) current() bool {
	if r == nil || r.retired.Load() {
		return false
	}
	info, err := os.Stat(r.config)
	if err != nil || !os.SameFile(info, r.file) || info.Size() != r.file.Size() || !info.ModTime().Equal(r.file.ModTime()) {
		r.retired.Store(true)
		return false
	}
	return true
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

func memoryPath(p string) bool {
	return portableMemoryPath(p) && filepath.IsLocal(p)
}

// Wire syntax is portable. The reading host also checks its local filenames.
func portableMemoryPath(p string) bool {
	if p == "." || !fs.ValidPath(p) || strings.ContainsAny(p, "\\:\x00\r\n") {
		return false
	}
	for part := range strings.SplitSeq(p, "/") {
		if strings.EqualFold(part, ".git") {
			return false
		}
	}
	return true
}

func (s *memorySource) readable() bool {
	if s.unavailable || s.Disabled || s.registry != nil && !s.registry.current() {
		return false
	}
	if s.Kind == "primary" {
		return s.primary != nil && !s.primary.failed.Load()
	}
	_, err := s.withdrawalState()
	return err == nil
}

func (s *memorySource) permits(p string) bool {
	return s.readable() && (s.Kind != "primary" || primaryPath(p)) && memoryPath(p) && strings.EqualFold(filepath.Ext(p), ".md")
}

func (s *memorySource) git(ctx context.Context, limit int, args ...string) ([]byte, error) {
	return s.gitInput(ctx, limit, "", nil, args...)
}

func (s *memorySource) gitInput(ctx context.Context, limit int, index string, input []byte, args ...string) ([]byte, error) {
	var env []string
	if s.registry != nil && s.registry.fixtureOrigin != "" {
		env = []string{"GIT_CONFIG_NOSYSTEM=1", "GIT_CONFIG_GLOBAL=" + os.DevNull, "GIT_ALLOW_PROTOCOL=file"}
	}
	return runMemoryGit(ctx, limit, s.Root, index, input, env, nil, args...)
}

func runMemoryGit(ctx context.Context, limit int, root, index string, input []byte, env []string, dispatch func(func() error) error, args ...string) ([]byte, error) {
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
	out, err := cmd.StdoutPipe()
	if err != nil {
		return nil, errMemory
	}
	if dispatch != nil {
		// The caller holds the checkout lock. Serialize only process start
		// with policy replacement, never the network round trip.
		err = dispatch(cmd.Start)
	} else {
		err = cmd.Start()
	}
	if err != nil {
		out.Close()
		return nil, errMemory
	}
	// A transport child can retain the pipe after Git exits on cancellation.
	stop := context.AfterFunc(ctx, func() { out.Close() })
	b, err := io.ReadAll(io.LimitReader(out, int64(limit)+1))
	stop()
	out.Close()
	if len(b) > limit {
		_ = cmd.Process.Kill()
		_ = cmd.Wait()
		return nil, errScanLimit
	}
	waitErr := cmd.Wait()
	// Only show-ref --exists distinguishes a missing ref (2) from a lookup error (1).
	if exit, ok := waitErr.(*exec.ExitError); ok && exit.ExitCode() == 2 && err == nil && ctx.Err() == nil &&
		len(args) == 3 && args[0] == "show-ref" && args[1] == "--exists" {
		return nil, errMissingRef
	}
	if waitErr != nil || err != nil {
		return nil, errMemory
	}
	return b, nil
}

func (s *memorySource) repository(ctx context.Context) (string, error) {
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
	// A distinct checkout can still borrow objects from a reserved store.
	// Require a self-contained object directory at registration and reuse.
	objects := filepath.Join(common, "objects")
	if !memoryObjectStore(ctx, objects) {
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
func (s *memorySource) rootBound() bool {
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

func (s *memorySource) revision(ctx context.Context) (string, error) {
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

func (s *memorySource) resolveCommit(ctx context.Context) (string, error) {
	rev, err := s.localTip(ctx)
	if err != nil || rev == "" {
		return "", errMemory
	}
	return rev, nil
}

func (s *memorySource) verifyCommit(ctx context.Context, rev string) error {
	kind, err := s.git(ctx, 128, "cat-file", "-t", rev)
	if err != nil || strings.TrimSpace(string(kind)) != "commit" {
		return errMemory
	}
	return nil
}

func insideFeedback(dir string) bool {
	// The configuration root can move or be unavailable after a restart.
	// A host ledger still identifies a private store under its original path.
	var private os.FileInfo
	if root := feedbackRoot(); root != "" {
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

func (s *memorySource) document(ctx context.Context, path, rev string, limit int) ([]byte, string, error) {
	if !s.permits(path) || limit < 1 || ctx.Err() != nil {
		return nil, "", errMemory
	}
	if rev == "" {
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

func (s *memorySource) workingDocument(ctx context.Context, path string, limit int) ([]byte, string, error) {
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

// Git can follow links below objects even for a regular Markdown tree entry.
// Inspect metadata only, without following directory links or opening blobs for reading.
func memoryObjectStore(ctx context.Context, root string) bool {
	resolved, err := filepath.EvalSymlinks(root)
	if err != nil || resolved != root {
		return false
	}
	if _, err := os.Lstat(filepath.Join(root, "info", "alternates")); !os.IsNotExist(err) {
		return false
	}
	return filepath.WalkDir(root, func(path string, entry fs.DirEntry, err error) error {
		if err != nil || ctx.Err() != nil || entry.Type()&os.ModeSymlink != 0 {
			return errMemory
		}
		if entry.IsDir() {
			return nil
		}
		before, err := entry.Info()
		if err != nil || !before.Mode().IsRegular() {
			return errMemory
		}
		f, err := os.Open(path)
		if err != nil {
			return errMemory
		}
		defer f.Close()
		info, err := f.Stat()
		if err != nil || !os.SameFile(before, info) || !memorySingleLink(f, info) {
			return errMemory
		}
		return nil
	}) == nil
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

func (s *memorySource) registrationTip(ctx context.Context) (string, error) {
	if s.Kind == "primary" {
		return s.localTip(ctx)
	}
	return s.resolveCommit(ctx)
}

func (s *memorySource) adopt(commit string) bool {
	if store, ok := s.storeGeneration(); ok && s.rootBound() && s.checkoutBound() {
		s.baseline.Store(&memoryBaseline{commit: commit, store: store})
		return true
	}
	return false
}

func (s *memorySource) previousBinding(old *memoryRegistry) *memoryBinding {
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

func (r *memoryRegistry) initializeBaselines(parent context.Context, old *memoryRegistry) {
	// Recovery on a new Primary must see all retained bindings regardless
	// of registration order.
	var fresh []*memorySource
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
		ctx, cancel := context.WithTimeout(parent, generationTimeout)
		s.initializeBaseline(ctx)
		cancel()
	}
}

func (s *memorySource) initializeBaseline(ctx context.Context) {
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
	if s.maintainable() && !s.unblocked() {
		ref := memoryReference{source: s, revision: tip}
		ref.reconcileSynced(ctx)
	}
}
