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
	"runtime"
	"strings"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

// The event is chosen by Rio before the conversational model sees its tools.
// A provider call ID may change on replay and is never an idempotency key.
type memoryJob struct {
	noCandidate                      bool
	textDigest, syncReceipt          string
	dispatched                       string
	source                           *memorySource
	id, base, generation, repository string
	lookup                           *memoryLookup
	targets                          *[]memoryHit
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
		if !ok || ref.repository == "" || !ref.valid() {
			continue
		}
		return &memoryJob{source: s, id: memoryDigest("explicit-memory", operation, utterance), base: ref.revision, generation: ref.generation, repository: ref.repository, lookup: m}
	}
	return nil
}

type memoryEdit struct {
	Category      string `json:"category,omitempty"`
	SyncAfterSave bool   `json:"sync_after_save,omitempty"`
	Action        string `json:"action"`
	Target        string `json:"target"`
	Heading       string `json:"heading"`
	Original      string `json:"original"`
	Text          string `json:"text"`
}

func parseMemoryEdit(raw string) (memoryEdit, bool) {
	var e memoryEdit
	if len(raw) > 16384 || !utf8.ValidString(raw) || !sources.Decode([]byte(raw), &e) || e.Target != "" && e.Heading != "" || strings.ContainsAny(e.Original+e.Text+e.Target+e.Heading, "\x00�") {
		return e, false
	}
	// A JSON null silently becomes the Go zero value. It is neither an
	// omitted option nor an explicit boolean or category.
	var options map[string]json.RawMessage
	if json.Unmarshal([]byte(raw), &options) != nil || string(options["sync_after_save"]) == "null" {
		return e, false
	}
	if _, present := options["category"]; present && e.Category != "feedback" {
		return e, false
	}
	if e.Action != "add" && (e.Category != "" || e.SyncAfterSave) {
		return e, false
	}
	old, newText := strings.TrimSpace(e.Original), strings.TrimSpace(e.Text)
	switch e.Action {
	case "add":
		return e, e.Original == "" && newText != "" && e.Target == "" && e.Heading == ""
	case "correct":
		return e, old != "" && newText != "" && e.Original != e.Text
	case "forget":
		return e, old != "" && e.Text == ""
	}
	return e, false
}

const feedbackHeader = "---\ncategory: feedback\n---\n\n"

type memoryPatch struct {
	path, mode string
	data       []byte
}

// A citation is a selector, never authority. Unknown or stale IDs must not
// fall back to a different match for the same words.
func (j *memoryJob) passage(e memoryEdit, search func(string) object, read func(string) ([]byte, string, error)) (memoryHit, error) {
	if e.Target != "" {
		if j.targets != nil {
			for _, h := range *j.targets {
				if h.Target == e.Target && h.source == j.source && h.Generation == j.source.generation && h.Version == j.base {
					return h, nil
				}
			}
		}
		return memoryHit{}, errMemory
	}
	// Without a citation, use the ordinary bounded Primary lookup. A
	// partial list alone cannot establish that only one passage fits.
	query, _, multiline := strings.Cut(e.Original, "\n")
	if multiline {
		// Search compares trimmed lines. Verify the full literal below.
		query = strings.TrimSpace(query)
	}
	args, _ := json.Marshal(object{"source": j.source.ID, "query": query})
	result := search(string(args))
	if result["partial"] == true {
		return memoryHit{}, errMemory
	}
	hits, _ := result["matches"].([]memoryHit)
	var selected memoryHit
	span := strings.Count(e.Original, "\n")
	var path string
	var lines [][]byte
	for _, h := range hits {
		if e.Heading != "" && !strings.EqualFold(e.Heading, h.Title) && !strings.EqualFold(e.Heading, h.Section) {
			continue
		}
		// For an uncited multiline excerpt the search locates possible
		// starting lines. Compare the entire literal before counting a hit.
		if span > 0 {
			if h.Path != path {
				data, version, err := read(h.Path)
				if err != nil || version != h.Version {
					return memoryHit{}, errMemory
				}
				path, lines = h.Path, bytes.Split(data, []byte("\n"))
			}
			h.Last = h.First + span
			if h.Last > len(lines) || !bytes.Contains(bytes.Join(lines[h.First-1:h.Last], []byte("\n")), []byte(e.Original)) {
				continue
			}
		}
		if selected.source != nil {
			return memoryHit{}, errMemory
		}
		selected = h
	}
	if selected.source != j.source || selected.Version != j.base {
		return memoryHit{}, errMemory
	}
	return selected, nil
}

func (j *memoryJob) patch(ctx context.Context, e memoryEdit) (memoryPatch, error) {
	s := j.source
	var p memoryPatch
	if e.Action == "add" {
		if e.Category == "feedback" {
			e.Text = feedbackHeader + e.Text
		}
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
	search := func(args string) object {
		result := j.lookup.call(ctx, "memory_search", args)
		if !j.lookup.verifyReply(ctx, result) {
			return object{"partial": true}
		}
		return result
	}
	read := func(path string) ([]byte, string, error) {
		return s.document(ctx, path, j.base, s.registry.Limits.Scan)
	}
	mode := func(path string) (string, error) {
		entry, err := s.git(ctx, 32768, "ls-tree", "-z", j.base, "--", path)
		if err != nil || len(entry) < 7 {
			return "", errMemory
		}
		return string(entry[:6]), nil
	}
	return j.editPassage(e, search, read, mode)
}

func (j *memoryJob) editPassage(e memoryEdit, search func(string) object, read func(string) ([]byte, string, error), mode func(string) (string, error)) (memoryPatch, error) {
	var p memoryPatch
	h, err := j.passage(e, search, read)
	if err != nil {
		return p, err
	}
	data, version, err := read(h.Path)
	if err != nil || version != h.Version || !utf8.Valid(data) {
		return p, errMemory
	}
	lines := bytes.Split(data, []byte("\n"))
	if h.First < 1 || h.Last < h.First || h.Last > len(lines) {
		return p, errMemory
	}
	passage := bytes.Join(lines[h.First-1:h.Last], []byte("\n"))
	old := []byte(e.Original)
	at := bytes.Index(passage, old)
	if at < 0 || bytes.Contains(passage[at+1:], old) {
		return p, errMemory
	}
	fileMode, err := mode(h.Path)
	if err != nil {
		return p, errMemory
	}
	lines[h.First-1] = bytes.Replace(passage, old, []byte(e.Text), 1)
	data = bytes.Join(append(lines[:h.First], lines[h.Last:]...), []byte("\n"))
	// An empty classified record has no body left to keep.
	if e.Action == "forget" && len(bytes.TrimSpace(bytes.TrimPrefix(data, []byte(feedbackHeader)))) == 0 {
		data = nil
	}
	return memoryPatch{h.Path, fileMode, data}, nil
}

func (j *memoryJob) live(ctx context.Context) bool {
	s := j.source
	gen, ok := s.recoveryGeneration()
	return ok && gen == j.generation && s.writeBound() && !insideFeedback(s.Root) &&
		memoryObjectStore(ctx, filepath.Join(s.common, "objects")) && s.writeBound()
}

// An empty tip means Git also confirmed the branch is absent by direct lookup.
func (s *memorySource) localTip(ctx context.Context) (string, error) {
	// for-each-ref also matches descendants. The exact ref sorts first
	// when present, and a descendant alone does not establish this branch.
	ref := "refs/heads/" + s.Branch
	// Read the spelling and object together. On Windows, show-ref --verify
	// can resolve a loose ref even when its case differs from the registration.
	const listingLimit = 1024 + 1 + 64 // ref line, separator, and up to a SHA-256 object ID
	out, err := s.git(ctx, listingLimit, "for-each-ref", "--count=1", "--sort=refname", "--format=%(refname) %(objectname)", ref)
	if err != nil {
		return "", errMemory
	}
	name, rev, _ := strings.Cut(strings.TrimRight(string(out), "\r\n"), " ")
	if name != ref {
		// A case-folding checkout may still resolve this spelling during a merge.
		if _, err := s.git(ctx, 0, "show-ref", "--exists", ref); err != errMissingRef {
			return "", errMemory
		}
		return "", nil
	}
	if _, err := hex.DecodeString(rev); err != nil || len(rev) != 40 && len(rev) != 64 {
		return "", errMemory
	}
	return rev, s.verifyCommit(ctx, rev)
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
	// A withdrawal can start and finish in a shared checkout while stdin
	// is blocked, leaving this checkout's HEAD and file bytes unchanged.
	gen, ok := s.recoveryGeneration()
	if !ok {
		return errMemory
	}
	ref := memoryReference{source: s, generation: gen}
	initial, cancel := context.WithTimeout(ctx, generationTimeout)
	baseRevision, err := s.workingRevision(initial)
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
	var original os.FileInfo
	var protection string
	checkErr := errMemory
	stillAllowed := func(ctx context.Context) bool {
		return ctx.Err() == nil && s.rootBound() && ref.valid() && !insideFeedback(parent) && r.current()
	}
	check := func() bool {
		w, err := s.withdrawalState()
		if err != nil || !s.writable(false) || !stillAllowed(ctx) {
			return false
		}
		access, cancel := context.WithTimeout(ctx, generationTimeout)
		defer cancel()
		if w.Original != "" {
			if path == w.Path || runtime.GOOS == "windows" && strings.EqualFold(path, w.Path) {
				return false
			}
		}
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
			if err != nil || os.SameFile(info, r.File()) {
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
			_, version, err := s.workingDocument(access, path, r.Limits.Scan)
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
	// Serialize with Primary withdrawal and reconciliation across shared
	// registrations. Take the registry lock last, after input and staging.
	lock, err := s.lockCheckout()
	if err != nil {
		return errMemory
	}
	defer lock.Close()
	return s.registry.Commit(ctx, publish)
}

// File changes land in the checkout, so HEAD must still name the ref
// whose tip was verified. A detached HEAD at the same commit is insufficient.
func (s *memorySource) workingRevision(ctx context.Context) (string, error) {
	rev, err := s.revision(ctx)
	if err != nil {
		return "", err
	}
	head, err := s.git(ctx, 1024, "symbolic-ref", "--quiet", "--no-recurse", "HEAD")
	if err != nil || strings.TrimSpace(string(head)) != "refs/heads/"+s.Branch {
		return "", errMemory
	}
	return rev, nil
}

func (s *memorySource) checkChange(ctx context.Context, base string, fileOK func() bool) bool {
	if !fileOK() {
		return false
	}
	// External Git operations do not take the Rio lock. Resolve the live
	// revision after the potentially slow working-file digest.
	now, err := s.workingRevision(ctx)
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
