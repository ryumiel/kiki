package voice

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync/atomic"
)

var errScanLimit = errors.New("memory scan limit reached")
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
	ID         string `json:"id"`
	Root       string `json:"root"`
	Kind       string `json:"kind"`
	Activity   string `json:"activity"`
	Prefix     string `json:"prefix"`
	Disabled   bool   `json:"disabled,omitempty"`
	Permission string `json:"permission,omitempty"`
	Branch     string `json:"branch,omitempty"`
	primary    *primaryStore
	generation string
	identity   fs.FileInfo
	common     string
}

type memoryRegistry struct {
	Sources []*memorySource `json:"sources"`
	Limits  memoryLimits    `json:"limits"`
	config  string
	file    fs.FileInfo
	retired atomic.Bool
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
	r := &memoryRegistry{config: name, file: info, Limits: memoryLimits{6, 8, 256, 8 << 20, 4096, 16, 16 << 10, 5000}}
	if err != nil || !decodeMemory(raw, r) {
		return nil, errMemory
	}
	l := r.Limits
	if l.Calls < 1 || l.Calls > 254 || l.Sources < 1 || l.Query < 1 || l.Scan < 1 || l.Scan > 1<<30 || l.Entries < 1 || l.Hits < 1 || l.Output < 64 || l.Output > maxLine/2 || l.Millis < 1 || l.Millis > 60000 {
		return nil, errMemory
	}
	primary := false
	ctx, cancel := context.WithTimeout(ctx, generationTimeout)
	defer cancel()
	for i, s := range r.Sources {
		if s == nil || !isCapabilityID(s.ID) || s.Activity != "" && !isCapabilityID(s.Activity) || !filepath.IsAbs(s.Root) || s.Prefix != "" && !memoryPath(s.Prefix) {
			return nil, errMemory
		}
		if s.Permission != "" && s.Permission != "read_only" && s.Permission != "read_write" {
			return nil, errMemory
		}
		switch s.Kind {
		case "primary":
			if primary || s.Activity != "" || s.Prefix != "" || s.Branch != "" && !memoryPath(s.Branch) {
				return nil, errMemory
			}
			primary = true
		case "git", "directory":
			if s.Branch != "" {
				return nil, errMemory
			}
		default:
			return nil, errMemory
		}
		for _, other := range r.Sources[:i] {
			if other.ID == s.ID || configuredOverlap(other.Root, s.Root) {
				return nil, errMemory
			}
		}
		// Retain the configured path even if the disabled store is offline.
		if s.Disabled {
			continue
		}
		s.Root, err = filepath.EvalSymlinks(filepath.Clean(s.Root))
		if err != nil {
			return nil, errMemory
		}
		s.identity, err = os.Stat(s.Root)
		if err != nil || !s.identity.IsDir() {
			return nil, errMemory
		}
		s.generation = newConversationID()
		s.common, err = s.repository(ctx)
		if err != nil {
			return nil, errMemory
		}
		if s.Kind == "primary" && s.Branch != "" {
			if _, err = s.git(ctx, 128, "check-ref-format", "refs/heads/"+s.Branch); err != nil {
				return nil, errMemory
			}
			info, err := os.Stat(s.common)
			if err != nil {
				return nil, errMemory
			}
			s.primary = &primaryStore{identity: info, registry: r}
			if !s.checkoutBound() {
				return nil, errMemory
			}
		}
		for _, other := range r.Sources[:i] {
			if other.Disabled {
				continue
			}
			if memoryOverlap(s.Root, other.Root) || s.common != "" && other.common != "" && memoryOverlap(s.common, other.common) || s.common != "" && memoryOverlap(s.common, other.Root) || other.common != "" && memoryOverlap(other.common, s.Root) {
				return nil, errMemory
			}
		}
	}
	if !r.reservationsValid(ctx) {
		return nil, errMemory
	}
	return r, nil
}

// Preserve configured paths when physical identity is unavailable.
func configuredOverlap(a, b string) bool {
	for _, pair := range [][2]string{{a, b}, {b, a}} {
		if rel, err := filepath.Rel(filepath.Clean(pair[0]), filepath.Clean(pair[1])); err == nil && filepath.IsLocal(rel) {
			// Windows Rel folds case even on case-sensitive directories.
			// Missing metadata keeps the lexical reservation in force.
			return filepath.Join(pair[0], rel) == filepath.Clean(pair[1]) || memoryOverlap(pair[0], pair[1])
		}
	}
	return false
}

// Recheck reservations on lookup and provider workers, never on the audio path.
func (r *memoryRegistry) accessCurrent(ctx context.Context) bool {
	return r.checkAccess(ctx, nil)
}

func (r *memoryRegistry) checkAccess(ctx context.Context, watch reservationSnapshot) bool {
	if ctx.Err() != nil || !r.current() {
		return false
	}
	for _, source := range r.Sources {
		if source.Disabled {
			ctx, cancel := context.WithTimeout(ctx, providerIOTimeout)
			defer cancel()
			return r.checkReservations(ctx, watch) && ctx.Err() == nil && r.current()
		}
	}
	return true
}

// A linked worktree may be outside the disabled registration's path.
// Ask only the enabled checkout for its aliases, in either registration order.
func (r *memoryRegistry) reservationsValid(ctx context.Context) bool {
	return r.checkReservations(ctx, nil)
}

func (r *memoryRegistry) checkReservations(ctx context.Context, watch reservationSnapshot) bool {
	// A failed Git command or an expired deadline rejects this attempt only.
	conflict := func() bool {
		if ctx.Err() == nil {
			r.retired.Store(true)
		}
		return false
	}
	var disabled, reachable []string
	for _, s := range r.Sources {
		if s.Disabled {
			watch.record(s.Root, disabledRoot)
			disabled = append(disabled, s.Root)
			// Keep the configured reservation even when its target is offline.
			if real, err := filepath.EvalSymlinks(filepath.Clean(s.Root)); err == nil {
				if real != s.Root {
					disabled = append(disabled, real)
				}
				if _, err := os.Stat(real); err != nil {
					continue
				}
				for _, other := range reachable {
					if memoryOverlap(real, other) {
						return conflict()
					}
				}
				reachable = append(reachable, real)
			}
		}
	}
	if len(disabled) == 0 {
		return true
	}
	reserved := func(path string) bool {
		for _, root := range disabled {
			if configuredOverlap(path, root) {
				return true
			}
		}
		// A listed Git worktree may be offline. Compare reachable paths by
		// identity because resolving links need not normalize their case.
		if real, err := filepath.EvalSymlinks(filepath.Clean(path)); err == nil {
			if _, err := os.Stat(real); err != nil {
				return false
			}
			for _, root := range reachable {
				if memoryOverlap(real, root) {
					return true
				}
			}
		}
		return false
	}
	for _, s := range r.Sources {
		if s.Disabled {
			continue
		}
		watch.record(s.Root, checkoutRoot)
		if reserved(s.Root) {
			return conflict()
		}
		if s.common == "" {
			continue
		}
		watch.record(filepath.Join(s.common, "worktrees"), worktreeList)
		data, err := s.git(ctx, 1<<20, "worktree", "list", "--porcelain", "-z")
		if err != nil {
			return false
		}
		for field := range bytes.SplitSeq(data, []byte{0}) {
			if ctx.Err() != nil {
				return false
			}
			if path, ok := strings.CutPrefix(string(field), "worktree "); ok {
				watch.record(filepath.FromSlash(path), checkoutRoot)
				if reserved(path) {
					return conflict()
				}
			}
		}
	}
	return true
}

// Queued output can outlive the worker's last reservation check. Watch
// disabled directory identity and enabled worktree membership using metadata.
type reservationPath uint8

const (
	disabledRoot reservationPath = iota
	checkoutRoot
	worktreeList
)

type reservationStamp struct {
	kind reservationPath
	info fs.FileInfo
}

type reservationSnapshot map[string]reservationStamp

func (kind reservationPath) stat(path string) fs.FileInfo {
	// A link replacing a checkout can still point at the same moved folder.
	if kind == checkoutRoot {
		info, _ := os.Lstat(path)
		return info
	}
	info, _ := os.Stat(path)
	return info
}

func (watch reservationSnapshot) record(path string, kind reservationPath) {
	if watch == nil {
		return
	}
	if _, seen := watch[path]; !seen {
		watch[path] = reservationStamp{kind, kind.stat(path)}
	}
}

func (watch reservationSnapshot) unchanged() bool {
	for path, stamp := range watch {
		now := stamp.kind.stat(path)
		if now == nil || stamp.info == nil {
			if now != stamp.info {
				return false
			}
			continue
		}
		if !os.SameFile(now, stamp.info) || stamp.kind == worktreeList && !now.ModTime().Equal(stamp.info.ModTime()) {
			return false
		}
	}
	return true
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
		root, err := os.Stat(pair[0])
		if err != nil {
			return true
		}
		for p := pair[1]; ; p = filepath.Dir(p) {
			info, err := os.Stat(p)
			if err != nil || os.SameFile(info, root) {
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
	if p == "." || !fs.ValidPath(p) || !filepath.IsLocal(p) || strings.ContainsAny(p, "\\:\x00\r\n") {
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
	if s.Disabled {
		return false
	}
	if s.Kind == "primary" {
		return s.primary != nil
	}
	// Re-registering the same checkout as a reference must not bypass a hold.
	return s.common == "" || s.unblocked()
}

func (s *memorySource) permits(p string) bool {
	return s.readable() && (s.Kind != "primary" || primaryPath(p)) && memoryPath(p) && strings.EqualFold(filepath.Ext(p), ".md") && (s.Prefix == "" || strings.HasPrefix(p, s.Prefix+"/"))
}

func (s *memorySource) git(ctx context.Context, limit int, args ...string) ([]byte, error) {
	cmd := exec.CommandContext(ctx, "git", append([]string{"--no-lazy-fetch", "--no-replace-objects", "--literal-pathspecs", "-C", s.Root}, args...)...)
	cmd.Env = []string{}
	for _, v := range os.Environ() {
		if !strings.HasPrefix(strings.ToUpper(v), "GIT_") {
			cmd.Env = append(cmd.Env, v)
		}
	}
	cmd.Env = append(cmd.Env, "GIT_OPTIONAL_LOCKS=0", "GIT_NO_LAZY_FETCH=1", "GIT_TERMINAL_PROMPT=0")
	out, err := cmd.StdoutPipe()
	if err != nil || cmd.Start() != nil {
		return nil, errMemory
	}
	b, err := io.ReadAll(io.LimitReader(out, int64(limit)+1))
	out.Close()
	if len(b) > limit {
		_ = cmd.Process.Kill()
		_ = cmd.Wait()
		return nil, errScanLimit
	}
	if cmd.Wait() != nil || err != nil {
		return nil, errMemory
	}
	return b, nil
}

func (s *memorySource) repository(ctx context.Context) (string, error) {
	if s.Kind == "directory" {
		// Plain directories need no Git installation. A checkout or a subdirectory
		// of one still participates in common-directory alias checks.
		for p := s.Root; ; p = filepath.Dir(p) {
			if _, err := os.Lstat(filepath.Join(p, ".git")); err == nil {
				break
			} else if !os.IsNotExist(err) {
				return "", errMemory
			}
			if filepath.Dir(p) == p {
				return "", nil
			}
		}
	}
	raw, err := s.git(ctx, 32768, "rev-parse", "--path-format=absolute", "--git-common-dir")
	if err != nil {
		return "", err
	}
	common, err := filepath.EvalSymlinks(strings.TrimRight(string(raw), "\r\n"))
	if err != nil || common == "" {
		return "", errMemory
	}
	if s.Kind != "directory" {
		// A distinct checkout can still borrow objects from a reserved store.
		// Require a self-contained object directory at registration and reuse.
		objects := filepath.Join(common, "objects")
		resolved, e := filepath.EvalSymlinks(objects)
		if e != nil || resolved != objects {
			return "", errMemory
		}
		if !memoryObjectStore(ctx, objects) {
			return "", errMemory
		}
		if _, e = os.Lstat(filepath.Join(objects, "info", "alternates")); !os.IsNotExist(e) {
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
	}
	return common, nil
}

func (s *memorySource) revision(ctx context.Context) (string, error) {
	if !s.readable() {
		return "", errMemory
	}
	if ctx.Err() != nil {
		return "", ctx.Err()
	}
	info, err := os.Stat(s.Root)
	if err != nil || !os.SameFile(info, s.identity) {
		return "", errMemory
	}
	if common, err := s.repository(ctx); err != nil || common != s.common {
		return "", errMemory
	}
	if s.Kind == "directory" {
		return "", nil
	}
	ref := "HEAD"
	if s.primary != nil {
		ref = "refs/heads/" + s.Branch
	}
	data, err := s.git(ctx, 128, "rev-parse", "--verify", ref+"^{commit}")
	rev := strings.TrimSpace(string(data))
	if _, e := hex.DecodeString(rev); err != nil || e != nil || len(rev) != 40 && len(rev) != 64 {
		return "", errMemory
	}
	if s.primary != nil && !s.primaryCurrent(rev) {
		return "", errMemory
	}
	return rev, nil
}

func (s *memorySource) document(ctx context.Context, path, rev string, limit int) ([]byte, string, error) {
	if !s.permits(path) || limit < 1 || ctx.Err() != nil {
		return nil, "", errMemory
	}
	if s.primary != nil && !s.primaryCurrent(rev) {
		return nil, "", errMemory
	}
	if s.Kind != "directory" {
		entry, err := s.git(ctx, 32768, "ls-tree", "-z", rev, "--", path)
		if err != nil || !bytes.HasPrefix(entry, []byte("100")) || !bytes.HasSuffix(entry, []byte("\t"+path+"\x00")) {
			return nil, "", errMemory
		}
		b, err := s.git(ctx, limit, "cat-file", "blob", rev+":"+path)
		return b, rev, err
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
	if err != nil || !info.Mode().IsRegular() || !memorySingleLink(f, info) {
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
	return b, hex.EncodeToString(sum[:]), nil
}

// Git can follow links below objects even for a regular Markdown tree entry.
// Inspect metadata only, without following directory links or opening blobs for reading.
func memoryObjectStore(ctx context.Context, root string) bool {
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
