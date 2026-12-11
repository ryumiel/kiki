package externalmemory

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"syscall"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/externalmemory/testfixture"
)

func TestExternalMemoryGitEnforcesReplacementSize(t *testing.T) {
	fixture := testfixture.New(t)
	body := "Reply detail: brief\n\n"
	base := fixture.Edit(body + strings.Repeat("x", maxMarkdown-len(body)))
	config := Config{
		Repository: fixture.Origin, Branch: "main", Path: testfixture.Path,
		StateFile: filepath.Join(t.TempDir(), "memory.db"),
		Publisher: &Publisher{Name: testfixture.WorkerName, Email: testfixture.WorkerEmail},
	}
	runtime, err := New(config)
	if err != nil {
		t.Fatal(err)
	}
	repo, cleanup, err := openGit(t.Context(), config)
	if err != nil {
		t.Fatal(err)
	}
	defer cleanup()
	if err := runtime.cycle(t.Context(), repo, nil); err != nil {
		t.Fatal(err)
	}
	if err := config.saveObservations([]Observation{{Snapshot: runtime.Snapshot()}}); err != nil {
		t.Fatal(err)
	}
	candidate := Candidate{
		ID: "oversized-replacement", Base: base, Source: "turn-1",
		Issue: "https://github.com/example/synthetic/issues/1", Detail: Detailed,
	}
	if err := config.Submit(candidate); err != nil {
		t.Fatal(err)
	}
	if err := runtime.cycle(t.Context(), repo, func(context.Context, string, string) error {
		t.Fatal("oversized replacement reached publication")
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	got, err := config.Status(candidate.ID)
	if err != nil || got.Candidate.State != heldInvalid || fixture.Head() != base {
		t.Fatalf("oversized proposal status = %+v, err %v", got.Candidate, err)
	}
}

func TestExternalMemoryGitCancellationRetiresReceiveHook(t *testing.T) {
	fixture := testfixture.New(t)
	base := fixture.Head()
	config := Config{
		Repository: fixture.Origin, Branch: "main", Path: testfixture.Path,
		Publisher: &Publisher{Name: testfixture.WorkerName, Email: testfixture.WorkerEmail},
	}
	repo, cleanup, err := openGit(t.Context(), config)
	if err != nil {
		t.Fatal(err)
	}
	defer cleanup()
	if _, err := repo.fetch(t.Context(), ""); err != nil {
		t.Fatal(err)
	}
	markdown, err := repo.readMarkdown(t.Context(), base)
	if err != nil {
		t.Fatal(err)
	}
	candidate := Candidate{ID: "cancel-fixture", Base: base, Source: "turn-1",
		Issue: "https://github.com/example/synthetic/issues/1", Detail: Detailed}
	revision, err := repo.commitCandidate(t.Context(), candidate, markdown, Brief)
	if err != nil {
		t.Fatal(err)
	}

	hooks := filepath.Join(fixture.Origin, "hooks")
	if err := os.MkdirAll(hooks, 0700); err != nil {
		t.Fatal(err)
	}
	// Exec the test binary in place of the shell. The hook keeps its socket
	// open while blocked on a single read, with no independent exit timer.
	listener, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	script := fmt.Sprintf("#!/bin/sh\nexec '%s' -test.run='^TestReceiveHookProcess$' -- %s\n",
		strings.ReplaceAll(filepath.ToSlash(exe), "'", "'\\''"), listener.Addr())
	if err := os.WriteFile(filepath.Join(hooks, "pre-receive"), []byte(script), 0700); err != nil {
		t.Fatal(err)
	}
	t.Setenv("KIKI_MEMORY_TEST_SENTINEL", "synthetic credential sentinel")
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	done := make(chan error, 1)
	go func() {
		defer close(done)
		done <- repo.push(ctx, base, revision)
	}()
	// Join even when the readiness handshake fails, before removing the repository.
	defer func() {
		cancel()
		select {
		case <-done:
		case <-time.After(3 * time.Second):
			t.Error("Git push did not stop during cleanup")
		}
	}()
	if err := listener.SetDeadline(time.Now().Add(6 * time.Second)); err != nil {
		t.Fatal(err)
	}
	conn, err := listener.Accept()
	if err != nil {
		t.Fatal("hook readiness: ", err)
	}
	defer conn.Close()
	if err := conn.SetReadDeadline(time.Now().Add(6 * time.Second)); err != nil {
		t.Fatal(err)
	}
	var signal [1]byte
	if _, err := io.ReadFull(conn, signal[:]); err != nil || signal[0] != 'R' {
		t.Fatalf("hook readiness or environment isolation failed: %v %q", err, signal)
	}
	cancel()
	deadline := time.Now().Add(3 * time.Second)
	if err := conn.SetReadDeadline(deadline); err != nil {
		t.Fatal(err)
	}
	// No release is sent. A surviving hook cannot close its end or reach EOF.
	n, err := conn.Read(signal[:])
	// Winsock reports WSAECONNRESET on abrupt process termination.
	reset := errors.Is(err, syscall.ECONNRESET) || (runtime.GOOS == "windows" && errors.Is(err, syscall.Errno(10054)))
	if n != 0 || (!errors.Is(err, io.EOF) && !reset) {
		t.Fatalf("hook did not retire on cancellation: %d %v", n, err)
	}
	select {
	case err := <-done:
		if err == nil {
			t.Fatal("canceled push returned success")
		}
	case <-time.After(time.Until(deadline)):
		t.Fatal("canceled push did not retire")
	}
}

func TestReceiveHookProcess(t *testing.T) {
	if len(os.Args) < 3 || os.Args[len(os.Args)-2] != "--" {
		t.Skip("receive hook subprocess only")
	}
	address := os.Args[len(os.Args)-1]
	if !strings.HasPrefix(address, "127.0.0.1:") {
		t.Fatal("expected loopback fixture")
	}
	conn, err := net.Dial("tcp4", address)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if _, leaked := os.LookupEnv("KIKI_MEMORY_TEST_SENTINEL"); leaked {
		t.Fatal("unexpected inherited sentinel")
	}
	if _, err := conn.Write([]byte{'R'}); err != nil {
		t.Fatal(err)
	}
	var release [1]byte
	_, _ = conn.Read(release[:])
	t.Fatal("receive hook survived until fixture cleanup")
}
