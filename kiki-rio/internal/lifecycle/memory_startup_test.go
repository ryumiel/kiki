package lifecycle

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/rioapp"
	"github.com/ryumiel/kiki/kiki-rio/internal/testgit"
	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

func readStartupReport(t *testing.T, s *service, instance string) []memoryReport {
	t.Helper()
	a, b := net.Pipe()
	defer b.Close()
	go func() {
		defer a.Close()
		if s.handle(a) {
			t.Error("report acquired Stop ownership")
		}
	}()
	r := bufio.NewReaderSize(b, maxFrame)
	if _, err := query(b, r); err != nil {
		t.Fatal(err)
	}
	if err := writeFrame(b, request{Type: "memorystartup", Version: wireVersion, Instance: instance}); err != nil {
		t.Fatal(err)
	}
	var pages []memoryReport
	for {
		var page memoryReport
		if _, err := readFrame(r, &page); err != nil {
			if instance == s.instance {
				t.Fatal(err)
			}
			return pages
		}
		if page.Type != "memorystartup" || page.Version != 1 || page.Instance != instance || page.Results == nil {
			t.Fatal(page)
		}
		pages = append(pages, page)
		if page.State != "more" {
			return pages
		}
	}
}

func TestMemoryStartupReport(t *testing.T) {
	s := &service{state: "ready", instance: "123456789abcdeffedcba98765432100", address: "127.0.0.1:1234", config: Config{Provider: "deterministic", Listen: "127.0.0.1:0"}}
	read := func(instance string) []memoryReport { return readStartupReport(t, s, instance) }
	if got := read(s.instance); got[0].State != "pending" {
		t.Fatal(got)
	}
	s.recordMemoryStartup(map[string]string{"guide": "unverified", "notes": "unavailable", "other": "private Git error"})
	s.recordMemoryStartup(map[string]string{"reloaded": "remote_differs"})
	if got := read(strings.Repeat("0", 32)); len(got) != 0 {
		t.Fatal("wrong process", got)
	}
	for range 2 {
		page := read(s.instance)[0]
		if page.State != "complete" || len(page.Results) != 3 || page.Results[0] != (memoryOutcome{"guide", "unverified"}) ||
			page.Results[1] != (memoryOutcome{"notes", "unavailable"}) || page.Results[2].Code != "unavailable" {
			t.Fatal(page)
		}
	}
	s = &service{state: "ready", instance: strings.Repeat("a", 32), address: s.address, config: s.config}
	many := map[string]string{}
	for i := range 513 {
		many[fmt.Sprintf("%064d", i)] = "remote_missing"
	}
	s.recordMemoryStartup(many)
	got := read(s.instance)
	if len(got) != 2 || len(got[0].Results) != 512 || len(got[1].Results) != 1 || got[1].State != "complete" {
		t.Fatal("incomplete report")
	}
}

func TestMemoryStartupManagedReport(t *testing.T) {
	root, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	common := filepath.Join(root, ".git")
	if err := os.MkdirAll(filepath.Join(common, "objects"), 0700); err != nil {
		t.Fatal(err)
	}
	config := filepath.Join(t.TempDir(), "registry.json")
	data, err := json.Marshal(map[string]any{"sources": []map[string]string{
		{"id": "guide", "kind": "git", "root": root, "branch": "main"},
		{"id": "notes", "kind": "git", "root": filepath.Join(t.TempDir(), "missing"), "branch": "main"},
	}})
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(config, data, 0600); err != nil {
		t.Fatal(err)
	}
	t.Setenv("KIKI_RIO_MEMORY_SOURCES", config)
	const dest = "https://example.invalid/notes"
	g := testgit.New(t)
	g.Bind(root, "main")
	g.Tip(root, "main", strings.Repeat("a", 40), 1)
	g.Origin(root, dest, 1)
	before, check := g.Transfers(root, common, testgit.ListOrigin(dest, strings.Repeat("b", 40)))
	start := func(cmd *exec.Cmd) (func() memory.GitResult, error) {
		if err := before(cmd); err != nil {
			return nil, err
		}
		finish, err := g.Start(cmd)
		return func() memory.GitResult { return memory.GitResult(finish()) }, err
	}
	ctx, cancel := context.WithTimeout(context.WithValue(t.Context(), memory.GitStartKey{}, memory.GitStart(start)), 5*time.Second)
	defer cancel()
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	s := &service{state: "ready", instance: "123456789abcdeffedcba98765432100", address: ln.Addr().String(), config: Config{Provider: "openai", Listen: "127.0.0.1:0"}}
	err = rioapp.ServeManagedOpenAI(ctx, ln, "", voice.Lifecycle{MemoryStartup: func(results map[string]string) {
		s.recordMemoryStartup(results)
		cancel()
	}})
	if err != nil || len(s.memoryStartup) != 2 {
		t.Fatal(err, s.memoryStartup)
	}
	check()
	for range 2 {
		page := readStartupReport(t, s, s.instance)[0]
		if page.State != "complete" || len(page.Results) != 2 || page.Results[0] != (memoryOutcome{"guide", "remote_differs"}) || page.Results[1] != (memoryOutcome{"notes", "unavailable"}) {
			t.Fatal(page)
		}
	}
}
