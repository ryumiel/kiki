package voice

import (
	"context"
	"regexp"
	"slices"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"go.yaml.in/yaml/v4"
)

type definitionBinding struct {
	scope, source, path string
	designations        []instructionRef
}

type conversationOutput struct {
	Voices       map[string]string `yaml:"voices"`
	Announcement string            `yaml:"announcement_role"`
}

type conversationDefinition struct {
	// Keep null sequence entries visible so a blank item fails the whole read.
	Instructions []*struct{ Path, Role string }
	References   []*string
	Output       conversationOutput `yaml:",inline"`
}

type activityReference struct {
	Path string `json:"path"`
	Text string `json:"text"`
}

type conversationBundle struct {
	guidance   *instructionSet
	references []activityReference
	output     conversationOutput
	revision   string
}

var outputRole = regexp.MustCompile(`^[a-z][a-z0-9_]{0,63}$`)

func (out conversationOutput) valid() bool {
	if out.Voices == nil {
		return out.Announcement == ""
	}
	for role, voice := range out.Voices {
		if !outputRole.MatchString(role) || (voice != "instructor" && voice != "tower") {
			return false
		}
	}
	return out.Voices[out.Announcement] != ""
}

func readActivityBundle(parent context.Context, r *memory.Registry, binding definitionBinding) (*conversationBundle, error) {
	if !r.IsCurrent() {
		return nil, errInstructionPermission
	}
	ctx, cancel := context.WithTimeout(parent, time.Duration(r.Limits.Millis)*time.Millisecond)
	defer cancel()
	for _, src := range r.Sources {
		if src.ID != binding.source || src.Activity != binding.scope || src.Kind != "git" || !src.AllowInstructions {
			continue
		}
		pins := r.SnapshotSources(ctx, binding.scope, []*memory.Source{src})
		pin, ok := pins[src]
		if !ok {
			return nil, errInstructionRead
		}
		data, err := pin.ActivityDefinition(ctx, binding.path, r.Limits.Output)
		if err != nil {
			return nil, errInstructionRead
		}
		return resolveActivity(ctx, r, binding, pin, data)
	}
	return nil, errInstructionPermission
}

func resolveActivity(ctx context.Context, r *memory.Registry, binding definitionBinding, pin memory.Reference, data []byte) (*conversationBundle, error) {
	var docs []conversationDefinition
	if !utf8.Valid(data) || yaml.Load(data, &docs, yaml.WithKnownFields(), yaml.WithAllDocuments()) != nil || len(docs) != 1 {
		return nil, errInstructionRead
	}
	def := docs[0]
	if !def.Output.valid() || len(def.Instructions) == 0 || len(def.References) == 0 {
		return nil, errInstructionRead
	}
	var refs []instructionRef
	for _, entry := range def.Instructions {
		if entry == nil {
			return nil, errInstructionRead
		}
		ref := instructionRef{Source: binding.source, Path: entry.Path, Role: entry.Role}
		if !slices.Contains(binding.designations, ref) || !r.Excluded(ref.Source, ref.Path) {
			return nil, errInstructionPermission
		}
		refs = append(refs, ref)
	}
	var paths []string
	for _, path := range def.References {
		if path == nil {
			return nil, errInstructionRead
		}
		paths = append(paths, *path)
	}
	return readConversationDocuments(ctx, r, binding.scope, pin, refs, paths, def.Output, r.Limits.Output-len(data))
}

func readConversationDocuments(ctx context.Context, r *memory.Registry, scope string, pin memory.Reference, refs []instructionRef, paths []string, output conversationOutput, remaining int) (*conversationBundle, error) {
	pins := memory.Snapshot{pin.Source(): pin}
	set, err := loadPinnedInstructions(r, ctx, scope, refs, pins, remaining)
	if err != nil {
		return nil, err
	}
	bundle := &conversationBundle{guidance: set, output: output, revision: pin.Revision()}
	remaining = set.remaining
	for _, path := range paths {
		if r.Excluded(pin.Source().ID, path) {
			return nil, errInstructionPermission
		}
		body, _, err := pin.Document(ctx, path, remaining)
		if err != nil || !utf8.Valid(body) || strings.TrimSpace(string(body)) == "" {
			return nil, errInstructionRead
		}
		remaining -= len(body)
		bundle.references = append(bundle.references, activityReference{path, string(body)})
	}
	if ctx.Err() != nil || !set.valid() {
		return nil, errInstructionRead
	}
	return bundle, nil
}
