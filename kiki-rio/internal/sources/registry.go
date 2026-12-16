// Package sources owns Rio Memory registration policy and host commands.
// Reading a registry never binds a repository or starts a session.
package sources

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
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"sync/atomic"
	"unicode/utf8"
)

var validID = regexp.MustCompile("^[A-Za-z0-9_-]{1,64}$")

var ErrInvalid = errors.New("invalid or unavailable Rio memory source")

type Limits struct {
	Calls   int `json:"calls"`
	Sources int `json:"sources"`
	Query   int `json:"query_bytes"`
	Scan    int `json:"scan_bytes"`
	Entries int `json:"entries"`
	Hits    int `json:"hits"`
	Output  int `json:"result_bytes"`
	Millis  int `json:"timeout_ms"`
}

// InstructionRef identifies a declaration independently of the source grant.
type InstructionRef struct {
	Source string `json:"source"`
	Path   string `json:"path"`
	Role   string `json:"role"`
}

// Valid checks portable declaration syntax. The reading host additionally
// checks the local filename when binding the document.
func (ref InstructionRef) Valid() bool {
	return validID.MatchString(ref.Source) && portablePath(ref.Path) && utf8.RuneCountInString(ref.Path) <= 512 && strings.EqualFold(filepath.Ext(ref.Path), ".md") &&
		(ref.Role == "assistant" || ref.Role == "instructor" || ref.Role == "evaluator")
}

// SourceRef shares one registration lifetime across reads and writes.
// Repository bindings and pinned commits belong to storage.
type SourceRef struct {
	AllowInstructions  bool     `json:"allow_instructions,omitempty"`
	InstructionTargets []string `json:"instruction_targets,omitempty"`
	ID                 string   `json:"id"`
	Root               string   `json:"root"`
	Kind               string   `json:"kind"`
	Activity           string   `json:"activity"`
	Disabled           bool     `json:"disabled,omitempty"`
	Permission         string   `json:"permission,omitempty"`
	Branch             string   `json:"branch,omitempty"`
	registry           *Registry
}

func (s *SourceRef) Active() bool {
	return s != nil && !s.Disabled && s.registry.Current()
}

func (s *SourceRef) Writable(autonomous bool) bool {
	return s.Active() && s.Permission == "read_write" && (s.Kind == "primary" || !autonomous && s.Kind == "git")
}

type Registry struct {
	GeneralInstructions    []InstructionRef `json:"general_instructions,omitempty"`
	DisableMaintenance     bool             `json:"disable_maintenance,omitempty"`
	RetainActivityOutcomes []string         `json:"retain_activity_outcomes,omitempty"`
	Revision               string           `json:"revision,omitempty"`
	configDigest           string
	Sources                []*SourceRef `json:"sources"`
	Limits                 Limits       `json:"limits"`
	config                 string
	file                   fs.FileInfo
	retired                atomic.Bool
}

func (r *Registry) Path() string      { return r.config }
func (r *Registry) File() fs.FileInfo { return r.file }
func (r *Registry) Retire()           { r.retired.Store(true) }

// Decode rejects duplicate and noncanonical keys before Go can fold
// names or silently overwrite a grant. The top level must be one object.
func Decode(data []byte, dst any) bool {
	tokens := json.NewDecoder(bytes.NewReader(data))
	if first, err := tokens.Token(); err != nil || first != json.Delim('{') || !validFields(tokens, first) {
		return false
	}
	if _, err := tokens.Token(); err != io.EOF {
		return false
	}
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	return decoder.Decode(dst) == nil
}

func validFields(tokens *json.Decoder, start json.Token) bool {
	if start != json.Delim('{') && start != json.Delim('[') {
		return true
	}
	seen := make(map[string]bool)
	for tokens.More() {
		if start == json.Delim('{') {
			key, err := tokens.Token()
			name, ok := key.(string)
			if err != nil || !ok || seen[name] || name == "" || strings.Trim(name, "abcdefghijklmnopqrstuvwxyz_") != "" {
				return false
			}
			seen[name] = true
		}
		child, err := tokens.Token()
		if err != nil || !validFields(tokens, child) {
			return false
		}
	}
	_, err := tokens.Token()
	return err == nil
}

// FileID exposes the same host identity used to bind registrations.
func FileID(f *os.File) (string, error) {
	info, err := f.Stat()
	if err != nil {
		return "", err
	}
	return memoryFileID(f, info)
}

// Reading the stored policy must not require mounting any of its roots.
func Read(name string) (*Registry, error) {
	f, err := os.Open(name)
	if err != nil {
		return nil, ErrInvalid
	}
	defer f.Close()
	info, err := f.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Size() > 1<<20 {
		return nil, ErrInvalid
	}
	raw, err := io.ReadAll(io.LimitReader(f, 1<<20))
	if err != nil {
		return nil, ErrInvalid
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

func parseRegistry(name string, info fs.FileInfo, raw []byte) (*Registry, error) {
	r := &Registry{config: name, file: info, Limits: Limits{6, 8, 256, 8 << 20, 4096, 16, 16 << 10, 5000}}
	if !Decode(raw, r) {
		return nil, ErrInvalid
	}
	l := r.Limits
	if l.Calls < 1 || l.Calls > 254 || l.Sources < 1 || l.Query < 1 || l.Scan < 1 || l.Scan > 1<<30 || l.Entries < 1 || l.Hits < 1 || l.Output < 64 || l.Output > 32<<10 || l.Millis < 1 || l.Millis > 60000 {
		return nil, ErrInvalid
	}
	for _, id := range r.RetainActivityOutcomes {
		if !validID.MatchString(id) {
			return nil, ErrInvalid
		}
	}
	primary := false
	for i, s := range r.Sources {
		if s == nil || !validID.MatchString(s.ID) || s.Activity != "" && !validID.MatchString(s.Activity) || !filepath.IsAbs(s.Root) {
			return nil, ErrInvalid
		}
		if s.Permission != "" && s.Permission != "read_only" && s.Permission != "read_write" || !validBranch(s.Branch) {
			return nil, ErrInvalid
		}
		switch s.Kind {
		case "primary":
			if primary || s.Activity != "" {
				return nil, ErrInvalid
			}
			primary = true
		case "git":
		default:
			return nil, ErrInvalid
		}
		s.registry = r
		for _, other := range r.Sources[:i] {
			if other.ID == s.ID {
				return nil, ErrInvalid
			}
		}
	}
	return r, nil
}

// A configuration is a single registration lifetime. Replacing the file
// withdraws the entire snapshot. A restart assigns fresh generations.
func (r *Registry) Current() bool {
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

// Apply the refs/heads/<branch> syntax rules even for disabled and
// offline registrations. Binding still verifies the actual local ref.
func validBranch(branch string) bool {
	if !ValidPath(branch) || strings.HasPrefix(branch, "-") || strings.HasPrefix(branch, "refs/") ||
		strings.HasSuffix(branch, ".") || strings.Contains(branch, "..") || strings.Contains(branch, "@{") ||
		strings.ContainsAny(branch, "~^?*[") {
		return false
	}
	for _, c := range branch {
		if c <= ' ' || c == 0x7f {
			return false
		}
	}
	for part := range strings.SplitSeq(branch, "/") {
		if strings.HasPrefix(part, ".") || strings.HasSuffix(part, ".lock") {
			return false
		}
	}
	return true
}

func ValidPath(p string) bool {
	return portablePath(p) && filepath.IsLocal(p)
}

func portablePath(p string) bool {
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

// Serialize the final policy check and publication across host CLI processes.
// Never wait behind a pending content read to apply a revocation.
func (r *Registry) Commit(ctx context.Context, publish func() error) error {
	lock := r.config + ".lock"
	if err := os.Mkdir(lock, 0700); err != nil {
		return err
	}
	defer os.Remove(lock)
	fresh, err := Read(r.config)
	if err != nil || fresh.configDigest != r.configDigest || ctx.Err() != nil || !r.Current() {
		return ErrInvalid
	}
	return publish()
}
