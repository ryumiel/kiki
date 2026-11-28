package voice

import (
	"context"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"syscall"
	"time"
)

func safeDarwinMetadata(ctx context.Context, path string, leaf bool) (os.FileInfo, error) {
	if setupExpiredAt(ctx, time.Now()) {
		return nil, errPersonalSource
	}
	info, err := os.Lstat(path)
	if err != nil {
		return nil, errPersonalSource
	}
	stat, ok := info.Sys().(*syscall.Stat_t)
	uid := uint32(os.Geteuid())
	if !ok || (stat.Uid != uid && stat.Uid != 0) {
		return nil, errPersonalSource
	}
	mode := info.Mode()
	if leaf {
		if stat.Uid != uid || !mode.IsRegular() || mode.Perm()&0o077 != 0 {
			return nil, errPersonalSource
		}
	} else if !mode.IsDir() || (mode.Perm()&0o022 != 0 && !(stat.Uid == 0 && mode&os.ModeSticky != 0)) {
		return nil, errPersonalSource
	}
	aclCtx, cancel := context.WithTimeout(ctx, 500*time.Millisecond)
	defer cancel()
	var acl sourceOutput
	acl.limit = 8192
	cmd := exec.CommandContext(aclCtx, "/bin/ls", "-lde", path)
	cmd.Env = []string{"LC_ALL=C"}
	cmd.Stdout, cmd.Stderr = &acl, io.Discard
	if cmd.Run() != nil || !darwinACLIsPrivate(acl.buf.String()) {
		return nil, errPersonalSource
	}
	return info, nil
}

func darwinACLIsPrivate(output string) bool {
	body, ok := strings.CutSuffix(output, "\n")
	if !ok {
		return false
	}
	rows := strings.Split(body, "\n")
	first := rows[0]
	if len(first) <= 10 || !strings.ContainsRune("-d", rune(first[0])) ||
		!strings.ContainsRune(" +@", rune(first[10])) ||
		(first[10] == '+' && len(rows) == 1) || (first[10] == ' ' && len(rows) != 1) {
		return false
	}
	for _, mode := range first[1:10] {
		if !strings.ContainsRune("rwxStTs-", mode) {
			return false
		}
	}
	rights := []string{"delete", "readattr", "writeattr", "readextattr", "writeextattr", "readsecurity",
		"writesecurity", "chown", "list", "search", "add_file", "add_subdirectory", "delete_child",
		"read", "write", "append", "execute"}
	for i, row := range rows[1:] {
		fields := strings.Fields(row)
		if len(fields) != 4 || fields[0] != strconv.Itoa(i)+":" || fields[2] != "deny" {
			return false
		}
		kind, name, found := strings.Cut(fields[1], ":")
		if !found || name == "" || strings.Contains(name, ":") || (kind != "user" && kind != "group") {
			return false
		}
		for _, right := range strings.Split(fields[3], ",") {
			if !slices.Contains(rights, right) {
				return false
			}
		}
	}
	return true
}

func sameDarwinSource(a, b os.FileInfo, leaf bool) bool {
	x, okX := a.Sys().(*syscall.Stat_t)
	y, okY := b.Sys().(*syscall.Stat_t)
	if !okX || !okY || !os.SameFile(a, b) || a.Mode() != b.Mode() || x.Uid != y.Uid {
		return false
	}
	return !leaf || (a.Size() == b.Size() && a.ModTime().Equal(b.ModTime()) && x.Ctimespec == y.Ctimespec)
}

func readPlatformPersonalSource(ctx context.Context, path string) (string, error) {
	return readDarwinPersonalSource(ctx, path, nil)
}

func readDarwinPersonalSource(ctx context.Context, path string, afterOpen func()) (string, error) {
	if !filepath.IsAbs(path) || filepath.Clean(path) != path || strings.ContainsAny(path, "\n\r") {
		return "", errPersonalSource
	}
	components := []string{}
	for dir := filepath.Dir(path); ; dir = filepath.Dir(dir) {
		components = append(components, dir)
		if dir == "/" {
			break
		}
	}
	slices.Reverse(components)
	before := make([]os.FileInfo, len(components))
	for i, dir := range components {
		info, err := safeDarwinMetadata(ctx, dir, false)
		if err != nil {
			return "", errPersonalSource
		}
		before[i] = info
	}
	source, err := safeDarwinMetadata(ctx, path, true)
	if err != nil {
		return "", errPersonalSource
	}
	fd, err := syscall.Open(path, syscall.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_NONBLOCK|syscall.O_CLOEXEC, 0)
	if err != nil {
		return "", errPersonalSource
	}
	file := os.NewFile(uintptr(fd), "personal-source")
	defer file.Close()
	opened, err := file.Stat()
	if err != nil || !sameDarwinSource(source, opened, true) || opened.Size() > maxPersonalSourceBytes {
		return "", errPersonalSource
	}
	if afterOpen != nil {
		afterOpen()
	}
	raw, err := io.ReadAll(io.LimitReader(file, maxPersonalSourceBytes+1))
	if err != nil || len(raw) > maxPersonalSourceBytes {
		return "", errPersonalSource
	}
	for i, dir := range components {
		info, err := safeDarwinMetadata(ctx, dir, false)
		if err != nil || !sameDarwinSource(before[i], info, false) {
			return "", errPersonalSource
		}
	}
	after, err := safeDarwinMetadata(ctx, path, true)
	if err != nil || !sameDarwinSource(opened, after, true) {
		return "", errPersonalSource
	}
	held, err := file.Stat()
	if err != nil || !sameDarwinSource(opened, held, true) {
		return "", errPersonalSource
	}
	return decodePersonalSource(raw)
}
