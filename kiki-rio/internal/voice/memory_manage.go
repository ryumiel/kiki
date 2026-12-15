package voice

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"slices"
)

var errSourceUsage = errors.New("use sources list | instruction-target <id> <path> <role> | add <source-json> | remove/enable/disable <id> | permission <id> read_only/read_write | create/edit/delete <id> <revision> <path> <expected-sha256-or-new>")

// ManageSources accepts direct host requests only. No provider, document or
// Supporting Task can call it through the conversational tool registry.
func ManageSources(ctx context.Context, name string, args []string, in io.Reader, out io.Writer) error {
	if name == "" || len(args) == 0 {
		return errSourceUsage
	}
	info, err := os.Lstat(name)
	if err != nil || !info.Mode().IsRegular() {
		return errMemory
	}
	r, err := readRegistrations(name)
	if err != nil || !r.current() {
		return errMemory
	}
	if args[0] == "list" && len(args) == 1 {
		for _, src := range r.Sources {
			if src.Permission == "" {
				src.Permission = "read_only"
			}
		}
		return json.NewEncoder(out).Encode(r)
	}
	if len(args) < 2 {
		return errSourceUsage
	}
	var selected int
	if args[0] == "add" {
		selected = len(r.Sources)
		var src memorySource
		if len(args) != 2 || !decodeMemory([]byte(args[1]), &src) {
			return errSourceUsage
		}
		r.Sources = append(r.Sources, &src)
	} else {
		i := slices.IndexFunc(r.Sources, func(s *memorySource) bool { return s.ID == args[1] })
		if i < 0 {
			return errMemory
		}
		selected = i
		src := r.Sources[i]
		switch args[0] {
		case "instruction-target":
			if len(args) != 4 || src.Kind != "git" {
				return errSourceUsage
			}
			ref := instructionRef{src.ID, args[2], args[3]}
			if !ref.valid() {
				return errSourceUsage
			}
			if err := r.bindSource(ctx, src); err != nil {
				return err
			}
			target, err := src.instructionTarget(ref)
			if err != nil {
				return err
			}
			_, err = fmt.Fprintln(out, target)
			return err
		case "create", "edit", "delete":
			if len(args) != 5 || args[2] != r.Revision {
				return errSourceUsage
			}
			if err := r.bindSource(ctx, src); err != nil {
				return err
			}
			return r.changeDocument(ctx, src, args[0], args[3], args[4], in)
		case "permission":
			if len(args) != 3 || args[2] != "read_only" && args[2] != "read_write" {
				return errSourceUsage
			}
			src.Permission = args[2]
		case "remove", "disable", "enable":
			if len(args) != 2 {
				return errSourceUsage
			}
			if args[0] == "remove" {
				r.Sources = slices.Delete(r.Sources, i, i+1)
			} else {
				src.Disabled = args[0] == "disable"
			}
		default:
			return errSourceUsage
		}
	}
	r.Revision = newConversationID()
	data, err := json.MarshalIndent(r, "", "  ")
	if err != nil || len(data) > 1<<20 {
		return errMemory
	}
	candidate, err := parseRegistry(name, r.file, data)
	if err != nil {
		return err
	}
	f, err := os.CreateTemp(filepath.Dir(name), ".sources-*")
	if err != nil {
		return err
	}
	defer os.Remove(f.Name())
	if _, err = f.Write(data); err == nil {
		err = f.Sync()
	}
	if closeErr := f.Close(); err != nil || closeErr != nil {
		return errMemory
	}
	err = r.commit(ctx, func() error {
		// Resolve the proposed roots under the publication lock. Withdrawals
		// and permission changes must remain possible with an offline root.
		if args[0] == "add" || args[0] == "enable" {
			if args[0] == "add" {
				candidate.Sources[selected].Disabled = false
			}
			if err := candidate.bindSource(ctx, candidate.Sources[selected]); err != nil {
				return err
			}
			src := candidate.Sources[selected]
			if _, err := src.registrationTip(ctx); err != nil {
				return errMemory
			}
			if args[0] == "add" {
				candidate.detectOverlaps()
			}
		}
		if ctx.Err() != nil || !r.current() {
			return errMemory
		}
		return os.Rename(f.Name(), name)
	})
	if err != nil || args[0] != "add" {
		return err
	}
	// Report only overlaps involving this Add, once and outside the lock.
	added := candidate.Sources[len(candidate.Sources)-1].ID
	for _, pair := range candidate.overlaps {
		if pair[0] == added || pair[1] == added {
			if _, err := fmt.Fprintf(out, "warning: registered %s with overlapping material (%s, %s). Each source keeps its own permissions.\n", added, pair[0], pair[1]); err != nil {
				return fmt.Errorf("source registered but warning output failed: %w", err)
			}
			break
		}
	}
	return nil
}

// Serialize the final policy check and publication across host CLI processes.
// Never wait behind a pending content read to apply a revocation.
func (r *memoryRegistry) commit(ctx context.Context, publish func() error) error {
	lock := r.config + ".lock"
	if err := os.Mkdir(lock, 0700); err != nil {
		return err
	}
	defer os.Remove(lock)
	fresh, err := readRegistrations(r.config)
	if err != nil || fresh.configDigest != r.configDigest || ctx.Err() != nil || !r.current() {
		return errMemory
	}
	return publish()
}

func (s *memorySource) writable(autonomous bool) bool {
	if s.unavailable || s.registry == nil || !s.registry.current() || s.Disabled || s.Permission != "read_write" {
		return false
	}
	if s.Kind == "primary" {
		return s.maintainable()
	}
	return !autonomous && s.Kind == "git"
}
