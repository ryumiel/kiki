package voice

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"
	"unicode/utf8"
)

// The event is chosen by Rio before the conversational model sees its tools.
// A provider call ID may change on replay and is never an idempotency key.
type memoryJob struct {
	source                           *memorySource
	id, base, generation, repository string
}

func memoryDigest(parts ...string) string {
	raw, _ := json.Marshal(parts)
	sum := sha256.Sum256(raw)
	return hex.EncodeToString(sum[:])
}

func (m *memoryLookup) changeJob(operation, utterance string) *memoryJob {
	if m == nil || operation == "" || utterance == "" {
		return nil
	}
	for _, s := range m.sources {
		if !s.maintainable() || !s.writeBound() || insideFeedback(s.Root) {
			continue
		}
		ref, ok := m.refs[s]
		if !ok || ref.destination == "" || !ref.valid() {
			continue
		}
		return &memoryJob{s, memoryDigest("explicit-memory", operation, utterance), ref.revision, ref.generation, ref.destination}
	}
	return nil
}

type memoryEdit struct {
	Action   string `json:"action"`
	Original string `json:"original"`
	Text     string `json:"text"`
}

func parseMemoryEdit(raw string) (memoryEdit, bool) {
	var e memoryEdit
	if len(raw) > 16384 || !utf8.ValidString(raw) || !decodeMemory([]byte(raw), &e) || strings.ContainsAny(e.Original+e.Text, "\x00�") {
		return e, false
	}
	old, newText := strings.TrimSpace(e.Original), strings.TrimSpace(e.Text)
	switch e.Action {
	case "add":
		return e, e.Original == "" && newText != ""
	case "correct":
		return e, old != "" && newText != "" && e.Original != e.Text
	case "forget":
		return e, old != "" && e.Text == ""
	}
	return e, false
}

type memoryPatch struct {
	path, mode string
	data       []byte
}

// Search only the pinned Primary. Partial coverage cannot prove uniqueness.
// The model supplies literals, never file names, revisions or Git arguments.
func (j *memoryJob) patch(ctx context.Context, e memoryEdit) (memoryPatch, error) {
	s := j.source
	var p memoryPatch
	if e.Action == "add" {
		p = memoryPatch{"memories/" + j.id + ".md", "100644", []byte(e.Text + "\n")}
		if j.base != "" {
			entry, err := s.git(ctx, 32768, "ls-tree", "-z", j.base, "--", p.path)
			if err != nil || len(entry) != 0 {
				return memoryPatch{}, errMemory
			}
		}
		return p, nil
	}
	if j.base == "" {
		return p, errMemory
	}
	scan := memoryLookup{registry: s.registry, left: s.registry.Limits}
	err := scan.enumerate(ctx, s, j.base, func(path string) error {
		// A working-tree link cannot remove a committed match. Check the
		// selected path's working-tree containment separately before writing.
		if !s.permits(path) {
			return nil
		}
		data, _, err := s.document(ctx, path, j.base, scan.left.Scan)
		if err != nil || !utf8.Valid(data) {
			return errMemory
		}
		scan.left.Scan -= len(data)
		at := bytes.Index(data, []byte(e.Original))
		if at < 0 {
			return nil
		}
		if p.path != "" || bytes.Contains(data[at+1:], []byte(e.Original)) {
			return errMemory
		}
		entry, err := s.git(ctx, 32768, "ls-tree", "-z", j.base, "--", path)
		if err != nil || len(entry) < 7 {
			return errMemory
		}
		p = memoryPatch{path, string(entry[:6]), bytes.Replace(data, []byte(e.Original), []byte(e.Text), 1)}
		if e.Action == "forget" && len(bytes.TrimSpace(p.data)) == 0 {
			p.data = nil
		}
		return nil
	})
	if err != nil || p.path == "" {
		return memoryPatch{}, errMemory
	}
	return p, nil
}

func (j *memoryJob) live(ctx context.Context) bool {
	s := j.source
	gen, ok := s.recoveryGeneration()
	return ok && gen == j.generation && s.writeBound() && !insideFeedback(s.Root) &&
		memoryObjectStore(ctx, filepath.Join(s.common, "objects")) && s.writeBound()
}

// Only a successful empty listing proves that the local branch is unborn.
func (s *memorySource) localTip(ctx context.Context) (string, error) {
	out, err := s.git(ctx, 512, "for-each-ref", "--format=%(refname)", "refs/heads/"+s.Branch)
	if err != nil {
		return "", errMemory
	}
	if len(out) == 0 {
		return "", nil
	}
	return s.resolveCommit(ctx)
}

// A Git path need not exist in the working tree. Check its nearest existing
// ancestor, without following a working-tree link into a private store.
func (s *memorySource) changePath(path string) bool {
	if !s.permits(path) || insideFeedback(s.Root) {
		return false
	}
	dir := s.Root
	for part := range strings.SplitSeq(path, "/") {
		dir = filepath.Join(dir, part)
		info, err := os.Lstat(dir)
		if os.IsNotExist(err) {
			return true
		}
		if err != nil || info.Mode()&os.ModeSymlink != 0 || insideFeedback(dir) {
			return false
		}
	}
	return true
}

var errDocumentProtection = errors.New("Rio cannot safely preserve file permissions. Edit refused and original file left unchanged.")

// Secondary changes target working files. A Git reference continues to
// serve its committed tree until the operator commits the working change.
func (r *memoryRegistry) changeDocument(ctx context.Context, s *memorySource, op, path, expected string, in io.Reader) error {
	if op != "create" && op != "edit" && op != "delete" || !s.writable(false) || s.Kind == "primary" || s.Activity != "" || !s.permits(path) || !r.current() {
		return errMemory
	}
	// A withdrawal can start and finish in a linked checkout while stdin
	// is blocked, leaving this checkout's HEAD and file bytes unchanged.
	ref := memoryReference{source: s}
	if s.common != "" {
		gen, ok := s.recoveryGeneration()
		if !ok {
			return errMemory
		}
		ref.generation = gen
	}
	initial, cancel := context.WithTimeout(ctx, generationTimeout)
	baseRevision, err := s.revision(initial)
	expired := initial.Err() != nil
	cancel()
	if err != nil || expired {
		return errMemory
	}
	dir, base := filepath.Split(filepath.FromSlash(path))
	parent := filepath.Join(s.Root, dir)
	resolved, err := filepath.EvalSymlinks(parent)
	if err != nil || resolved != parent {
		return errMemory
	}
	root, err := os.OpenRoot(parent)
	if err != nil {
		return errMemory
	}
	defer root.Close()
	identity, err := root.Stat(".")
	if err != nil {
		return errMemory
	}
	// Validate the working file with the same regular-file, link and digest
	// checks as a directory read, even in a Git checkout.
	local := *s
	local.Kind = "directory"
	var original os.FileInfo
	var protection string
	checkErr := errMemory
	stillAllowed := func(ctx context.Context) bool {
		return ctx.Err() == nil && s.rootBound() && (s.common == "" || ref.valid()) && !insideFeedback(parent) && r.current()
	}
	check := func() bool {
		if !s.writable(false) || !stillAllowed(ctx) {
			return false
		}
		access, cancel := context.WithTimeout(ctx, generationTimeout)
		defer cancel()
		if !s.checkChange(access, baseRevision, func() bool {
			if real, err := filepath.EvalSymlinks(parent); err != nil || real != parent {
				return false
			}
			if info, err := os.Stat(parent); err != nil || !os.SameFile(identity, info) {
				return false
			}
			for p := parent; p != s.Root; p = filepath.Dir(p) {
				if _, err := os.Lstat(filepath.Join(p, ".git")); !os.IsNotExist(err) {
					return false
				}
			}
			info, err := root.Lstat(base)
			if op == "create" {
				return expected == "new" && os.IsNotExist(err) && stillAllowed(access)
			}
			if err != nil || os.SameFile(info, r.file) {
				return false
			}
			if original == nil {
				original = info
			} else if !os.SameFile(original, info) || original.Mode() != info.Mode() {
				return false
			}
			if op == "edit" {
				accessID, err := documentAccess(root, base, original)
				if err != nil || protection != "" && protection != accessID {
					checkErr = errDocumentProtection
					return false
				}
				protection = accessID
			}
			_, version, err := local.document(access, path, "", r.Limits.Scan)
			return err == nil && version == expected
		}) || !stillAllowed(access) {
			return false
		}
		// Recheck cheap target metadata after the Git command. The final
		// link for create already requires the destination to be absent.
		if original == nil {
			return true
		}
		now, err := root.Lstat(base)
		return err == nil && os.SameFile(original, now) && original.Mode() == now.Mode() && original.Size() == now.Size() && original.ModTime().Equal(now.ModTime())
	}
	if !check() {
		return checkErr
	}
	if op == "delete" {
		return s.commitDocument(ctx, func() error {
			if !check() {
				return checkErr
			}
			return root.Remove(base)
		})
	}
	data, err := io.ReadAll(io.LimitReader(in, int64(r.Limits.Scan)+1))
	if err != nil || len(data) > r.Limits.Scan || !utf8.Valid(data) || bytes.IndexByte(data, 0) >= 0 || !check() {
		return checkErr
	}
	temp := ".rio-" + newConversationID()
	f, err := root.OpenFile(temp, os.O_CREATE|os.O_WRONLY|os.O_EXCL, 0600)
	if err != nil {
		return err
	}
	defer root.Remove(temp)
	// Compare actual access before exposing any replacement bytes. A new
	// file can inherit broader permissions from the parent directory.
	staged, err := f.Stat()
	if err == nil && op == "edit" {
		if err = f.Chmod(original.Mode().Perm()); err == nil {
			if accessID, e := memoryAccess(f); e != nil || accessID != protection {
				err = errDocumentProtection
			}
		} else {
			err = errDocumentProtection
		}
	}
	if err == nil {
		_, err = f.Write(data)
	}
	if err == nil {
		err = f.Sync()
	}
	closeErr := f.Close()
	if err == errDocumentProtection {
		return err
	}
	if err != nil || closeErr != nil {
		return errMemory
	}
	return s.commitDocument(ctx, func() error {
		if !check() {
			return checkErr
		}
		if accessID, err := documentAccess(root, temp, staged); err != nil || op == "edit" && accessID != protection {
			if op == "edit" {
				return errDocumentProtection
			}
			return errMemory
		}
		if op == "create" {
			return root.Link(temp, base)
		}
		return root.Rename(temp, base)
	})
}

func (s *memorySource) commitDocument(ctx context.Context, publish func() error) error {
	if s.Kind == "primary" || s.Activity != "" || !s.writable(false) || !s.rootBound() {
		return errMemory
	}
	// Serialize with Primary withdrawal and reconciliation across linked
	// checkouts. Take the registry lock last, after input and staging.
	if s.common != "" {
		lock, err := s.lockCheckout()
		if err != nil {
			return errMemory
		}
		defer lock.Close()
	}
	return s.registry.commit(ctx, publish)
}

func (s *memorySource) checkChange(ctx context.Context, base string, fileOK func() bool) bool {
	if !fileOK() {
		return false
	}
	// External Git operations do not take the Rio lock. Resolve the live
	// revision after the potentially slow working-file digest.
	now, err := s.revision(ctx)
	return err == nil && now == base && ctx.Err() == nil && s.writable(false)
}

func documentAccess(root *os.Root, name string, expected os.FileInfo) (string, error) {
	info, err := root.Lstat(name)
	if err != nil || !info.Mode().IsRegular() || !os.SameFile(expected, info) {
		return "", errMemory
	}
	f, err := root.Open(name)
	if err != nil {
		return "", err
	}
	defer f.Close()
	info, err = f.Stat()
	if err != nil || !os.SameFile(info, expected) || !memorySingleLink(f, info) {
		return "", errMemory
	}
	return memoryAccess(f)
}
