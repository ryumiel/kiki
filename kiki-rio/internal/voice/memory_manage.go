package voice

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"slices"
)

var errSourceUsage = errors.New("use sources list | add <source-json> | remove/enable/disable <id> | permission <id> read_only/read_write | create/edit/delete <id> <revision> <path> <expected-sha256-or-new>")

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
	r, err := loadMemory(ctx, name)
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
	if args[0] == "add" {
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
		src := r.Sources[i]
		switch args[0] {
		case "create", "edit", "delete":
			if len(args) != 5 || args[2] != r.Revision {
				return errSourceUsage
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
	if _, err = parseRegistry(ctx, name, r.file, data); err != nil {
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
	return r.commit(ctx, func() error { return os.Rename(f.Name(), name) })
}

// Serialize the final policy check and publication across host CLI processes.
// Never wait behind a pending content read to apply a revocation.
func (r *memoryRegistry) commit(ctx context.Context, publish func() error) error {
	lock := r.config + ".lock"
	if err := os.Mkdir(lock, 0700); err != nil {
		return err
	}
	defer os.Remove(lock)
	if ctx.Err() != nil || !r.current() {
		return errMemory
	}
	return publish()
}

func (s *memorySource) writable(autonomous bool) bool {
	if s.registry == nil || !s.registry.current() || s.Disabled || s.Permission != "read_write" {
		return false
	}
	if s.Kind == "primary" {
		return s.Branch != ""
	}
	return !autonomous && (s.Kind == "directory" || s.Kind == "git")
}
