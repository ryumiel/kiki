package voice

import (
	"bytes"
	"context"
	"errors"
	"io"
	"os"
	"path/filepath"
	"unicode/utf8"
)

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
