package voice

import (
	"bytes"
	"context"
	"io"
	"os"
	"path/filepath"
	"unicode/utf8"
)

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
	stillAllowed := func(ctx context.Context) bool {
		return ctx.Err() == nil && (s.common == "" || ref.valid()) && !insideFeedback(parent) && r.current()
	}
	check := func() bool {
		if !s.writable(false) || !stillAllowed(ctx) {
			return false
		}
		access, cancel := context.WithTimeout(ctx, generationTimeout)
		defer cancel()
		if now, err := s.revision(access); err != nil || now != baseRevision {
			return false
		}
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
		_, version, err := local.document(access, path, "", r.Limits.Scan)
		return err == nil && version == expected && stillAllowed(access)
	}
	if !check() {
		return errMemory
	}
	if op == "delete" {
		return s.commitDocument(ctx, func() error {
			if !check() {
				return errMemory
			}
			return root.Remove(base)
		})
	}
	data, err := io.ReadAll(io.LimitReader(in, int64(r.Limits.Scan)+1))
	if err != nil || len(data) > r.Limits.Scan || !utf8.Valid(data) || bytes.IndexByte(data, 0) >= 0 || !check() {
		return errMemory
	}
	temp := ".rio-" + newConversationID()
	f, err := root.OpenFile(temp, os.O_CREATE|os.O_WRONLY|os.O_EXCL, 0600)
	if err != nil {
		return err
	}
	defer root.Remove(temp)
	if _, err = f.Write(data); err == nil && op == "edit" {
		err = f.Chmod(original.Mode().Perm())
	}
	if err == nil {
		err = f.Sync()
	}
	if closeErr := f.Close(); err != nil || closeErr != nil {
		return errMemory
	}
	return s.commitDocument(ctx, func() error {
		if !check() {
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
