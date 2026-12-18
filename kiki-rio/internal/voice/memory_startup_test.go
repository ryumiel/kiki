package voice

import (
	"bufio"
	"context"
	"net"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/testgit"
)

func TestMemoryStartupManagedReconnect(t *testing.T) {
	g := newGitRequests(t)
	s := stationFiles(t, "guide", "available")
	gitDirectory(t, s)
	missing := stationFiles(t, "notes", "missing")
	missing.Root = filepath.Join(t.TempDir(), "offline")
	t.Setenv("KIKI_RIO_MEMORY_SOURCES", memoryConfig(t, s, missing))
	const dest = "https://example.invalid/notes"
	g.Bind(s.Root, "main")
	g.Tip(s.Root, "main", strings.Repeat("a", 40), 2)
	g.Clean(s.Root, 1)
	g.Origin(s.Root, dest, 1)
	list := testgit.ListOrigin(dest, "")
	list.Output, list.ExitCode = "", 128
	before, check := g.Transfers(s.Root, filepath.Join(s.Root, ".git"), list)
	start := func(cmd *exec.Cmd) (func() memory.GitResult, error) {
		if err := before(cmd); err != nil {
			return nil, err
		}
		return g.start(cmd)
	}
	ctx, cancel := context.WithCancel(context.WithValue(t.Context(), memory.GitStartKey{}, memory.GitStart(start)))
	defer cancel()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	var reports []map[string]string
	done := make(chan error, 1)
	go func() {
		provider := OpenAI("", &Lifecycle{MemoryStartup: func(results map[string]string) {
			reports = append(reports, results)
		}})
		defer provider.Close()
		done <- serveVoice(ctx, ln, provider.config)
	}()
	for range 2 {
		conn, err := net.DialTimeout("tcp", ln.Addr().String(), 3*time.Second)
		if err != nil {
			t.Fatal(err)
		}
		if err := conn.SetDeadline(time.Now().Add(3 * time.Second)); err != nil {
			t.Fatal(err)
		}
		p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
		p.send(object{"type": "hello", "request_id": 1, "version": 3})
		p.read("hello_reply")
		p.status(nil, false, false)
		conn.Close()
	}
	cancel()
	if err := <-done; err != nil {
		t.Fatal(err)
	}
	check()
	if len(reports) != 1 || reports[0]["guide"] != "sync_failed" || reports[0]["notes"] != "unavailable" {
		t.Fatal(reports)
	}
}
