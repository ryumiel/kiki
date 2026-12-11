package voice

import (
	"context"
	"io"
	"os"
	"path/filepath"
	"slices"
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
		if os.IsNotExist(err) || os.IsPermission(err) {
			return nil, errOpenAIAuthRequired
		}
		return nil, errPersonalSource
	}
	stat, ok := info.Sys().(*syscall.Stat_t)
	uid := uint32(os.Geteuid())
	if !ok {
		return nil, errPersonalSource
	}
	if stat.Uid != uid && stat.Uid != 0 {
		return nil, errOpenAIAuthRequired
	}
	mode := info.Mode()
	if leaf {
		if stat.Uid != uid || !mode.IsRegular() || mode.Perm()&0o077 != 0 {
			return nil, errOpenAIAuthRequired
		}
	} else if !mode.IsDir() || (mode.Perm()&0o022 != 0 && !(stat.Uid == 0 && mode&os.ModeSticky != 0)) {
		return nil, errOpenAIAuthRequired
	}
	if !darwinSourceACLPrivate(ctx, path, stat) {
		return nil, errPersonalSource
	}
	return info, nil
}

func sameDarwinSource(a, b os.FileInfo, leaf bool) bool {
	x, okX := a.Sys().(*syscall.Stat_t)
	y, okY := b.Sys().(*syscall.Stat_t)
	if !okX || !okY || !os.SameFile(a, b) || a.Mode() != b.Mode() || x.Uid != y.Uid {
		return false
	}
	return !leaf || (a.Size() == b.Size() && a.ModTime().Equal(b.ModTime()) && x.Ctimespec == y.Ctimespec)
}

const personalSourceSupported = true

func readPlatformPersonalSource(ctx context.Context, path string) (string, error) {
	return readDarwinPersonalSource(ctx, path, nil)
}

func readDarwinPersonalSource(ctx context.Context, path string, afterOpen func()) (string, error) {
	if !filepath.IsAbs(path) || filepath.Clean(path) != path || strings.ContainsAny(path, "\n\r") {
		return "", errOpenAIAuthRequired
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
			return "", err
		}
		before[i] = info
	}
	source, err := safeDarwinMetadata(ctx, path, true)
	if err != nil {
		return "", err
	}
	fd, err := syscall.Open(path, syscall.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_NONBLOCK|syscall.O_CLOEXEC, 0)
	if err != nil {
		if os.IsNotExist(err) || os.IsPermission(err) {
			return "", errOpenAIAuthRequired
		}
		return "", errPersonalSource
	}
	file := os.NewFile(uintptr(fd), "personal-source")
	defer file.Close()
	opened, err := file.Stat()
	if err != nil || !sameDarwinSource(source, opened, true) {
		return "", errPersonalSource
	}
	if opened.Size() > maxPersonalSourceBytes {
		return "", errOpenAIAuthRequired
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
