package sources

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"slices"
)

var errSourceUsage = errors.New("use sources list | instruction-target <id> <path> <role> | add <source-json> | remove/enable/disable <id> | permission <id> read_only/read_write | create/edit/delete <id> <revision> <path> <expected-sha256-or-new>")

// Storage binds only the selected registration for a host operation.
type Storage interface {
	InstructionTarget(ctx context.Context, registry *Registry, selected int, ref InstructionRef) (string, error)
	Check(ctx context.Context, registry *Registry, selected int, overlaps bool) ([][2]string, error)
	Edit(ctx context.Context, registry *Registry, selected int, op, path, expected string, in io.Reader) error
}

// Manage accepts direct host requests only. No provider, document or
// Supporting Task can call it through the conversational tool registry.
func Manage(ctx context.Context, name string, args []string, in io.Reader, out io.Writer, storage Storage) error {
	if name == "" || len(args) == 0 {
		return errSourceUsage
	}
	info, err := os.Lstat(name)
	if err != nil || !info.Mode().IsRegular() {
		return ErrInvalid
	}
	r, err := Read(name)
	if err != nil || !r.Current() {
		return ErrInvalid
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
		var src SourceRef
		if len(args) != 2 || !Decode([]byte(args[1]), &src) {
			return errSourceUsage
		}
		r.Sources = append(r.Sources, &src)
	} else {
		i := slices.IndexFunc(r.Sources, func(s *SourceRef) bool { return s.ID == args[1] })
		if i < 0 {
			return ErrInvalid
		}
		selected = i
		src := r.Sources[i]
		switch args[0] {
		case "instruction-target":
			if len(args) != 4 || src.Kind != "git" {
				return errSourceUsage
			}
			ref := InstructionRef{Source: src.ID, Path: args[2], Role: args[3]}
			if !ref.Valid() {
				return errSourceUsage
			}
			target, err := storage.InstructionTarget(ctx, r, i, ref)
			if err != nil {
				return err
			}
			_, err = fmt.Fprintln(out, target)
			return err
		case "create", "edit", "delete":
			if len(args) != 5 || args[2] != r.Revision {
				return errSourceUsage
			}
			return storage.Edit(ctx, r, i, args[0], args[3], args[4], in)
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
	var id [16]byte
	rand.Read(id[:])
	r.Revision = hex.EncodeToString(id[:])
	data, err := json.MarshalIndent(r, "", "  ")
	if err != nil || len(data) > 1<<20 {
		return ErrInvalid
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
		return ErrInvalid
	}
	var overlaps [][2]string
	err = r.Commit(ctx, func() error {
		// Resolve the proposed roots under the publication lock. Withdrawals
		// and permission changes must remain possible with an offline root.
		if args[0] == "add" || args[0] == "enable" {
			if args[0] == "add" {
				candidate.Sources[selected].Disabled = false
			}
			var err error
			overlaps, err = storage.Check(ctx, candidate, selected, args[0] == "add")
			if err != nil {
				return err
			}
		}
		if ctx.Err() != nil || !r.Current() {
			return ErrInvalid
		}
		return os.Rename(f.Name(), name)
	})
	if err != nil || args[0] != "add" {
		return err
	}
	// Report only overlaps involving this Add, once and outside the lock.
	added := candidate.Sources[len(candidate.Sources)-1].ID
	for _, pair := range overlaps {
		if pair[0] == added || pair[1] == added {
			if _, err := fmt.Fprintf(out, "warning: registered %s with overlapping material (%s, %s). Each source keeps its own permissions.\n", added, pair[0], pair[1]); err != nil {
				return fmt.Errorf("source registered but warning output failed: %w", err)
			}
			break
		}
	}
	return nil
}
