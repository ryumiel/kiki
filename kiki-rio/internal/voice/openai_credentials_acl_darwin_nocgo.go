//go:build darwin && !cgo

package voice

import (
	"context"
	"io"
	"os/exec"
	"slices"
	"strconv"
	"strings"
	"syscall"
	"time"
)

// The unmanaged non-cgo build retains its existing credential reader.
func darwinSourceACLPrivate(ctx context.Context, path string, _ *syscall.Stat_t) bool {
	aclCtx, cancel := context.WithTimeout(ctx, 500*time.Millisecond)
	defer cancel()
	var acl sourceOutput
	acl.limit = 8192
	cmd := exec.CommandContext(aclCtx, "/bin/ls", "-lde", path)
	cmd.Env = []string{"LC_ALL=C"}
	cmd.Stdout, cmd.Stderr = &acl, io.Discard
	if cmd.Run() != nil || !darwinACLIsPrivate(acl.buf.String()) {
		return false
	}
	return true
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
