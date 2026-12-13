package voice

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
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
	scan := memoryLookup{left: s.primary.registry.Limits}
	err := scan.enumerate(ctx, s, j.base, func(path string) error {
		if !s.changePath(path) {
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

func (j *memoryJob) live() bool {
	s := j.source
	gen, ok := s.recoveryGeneration()
	return ok && gen == j.generation && s.writeBound() && !insideFeedback(s.Root)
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
