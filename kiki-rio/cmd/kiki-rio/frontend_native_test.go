//go:build windows || (darwin && cgo)

package main

import (
	"bufio"
	"context"
	"encoding/json"
	"net"
	"os"
	"os/exec"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

const frontendProcessFixture = "KIKI_TEST_FRONTEND_PROCESS_FIXTURE"

func TestFrontendNativeAcceptedSocketAndPipeEOF(t *testing.T) {
	for _, mode := range []string{"server", "relay"} {
		t.Run(mode, func(t *testing.T) { testNativeLauncher(t, mode) })
	}
}

func testNativeLauncher(t *testing.T, mode string) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 12*time.Second)
	defer cancel()
	server := exec.CommandContext(ctx, os.Args[0], "-test.run=^TestFrontendProcessFixture$")
	server.Env = append(os.Environ(), frontendProcessFixture+"="+mode)
	pipe, err := server.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	output, err := server.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	server.Stderr = os.Stderr
	if err := server.Start(); err != nil {
		t.Fatal(err)
	}
	waited := false
	defer func() {
		if !waited {
			cancel()
			_ = server.Wait()
		}
	}()
	line, err := bufio.NewReader(output).ReadString('\n')
	address, ok := strings.CutPrefix(strings.TrimSpace(line), "Kiki Rio v3 listening on ")
	if err != nil || !ok {
		t.Fatalf("owned fixture did not start: %q, %v", line, err)
	}

	outsider := exec.CommandContext(ctx, os.Args[0], "-test.run=^TestFrontendProcessFixture$")
	outsider.Env = append(os.Environ(), frontendProcessFixture+"="+address)
	if output, err := outsider.CombinedOutput(); err != nil {
		t.Fatalf("separate process fixture: %v\n%s", err, output)
	}

	conn, err := openFrontendTestStream(address, mode == "relay")
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	reader := bufio.NewReader(conn)
	line, err = reader.ReadString('\n')
	if err != nil || !strings.Contains(line, `"type":"hello_reply"`) {
		t.Fatalf("original launcher did not get Ready on its stream: %q, %v", line, err)
	}
	if mode == "relay" && !strings.Contains(line, "dcs-core-relay/2") {
		t.Fatalf("verified launcher received no relay grant: %s", line)
	}
	if err := pipe.Close(); err != nil {
		t.Fatal(err)
	}
	err = server.Wait()
	waited = true
	if err != nil {
		t.Fatalf("inherited stdin EOF did not retire the child: %v", err)
	}
}

func openFrontendTestStream(address string, relay bool) (net.Conn, error) {
	conn, err := net.DialTimeout("tcp4", address, time.Second)
	if err != nil {
		return nil, err
	}
	if err = conn.SetDeadline(time.Now().Add(time.Second)); err == nil {
		hello := map[string]any{"type": "hello", "request_id": 1, "version": 3}
		if relay {
			hello["optional_features"] = []string{"device-capabilities/2", "activity-selection/1", "dcs-core-relay/2", "client-activity/1", "core-activity-registration/1"}
		}
		err = json.NewEncoder(conn).Encode(hello)
	}
	if err != nil {
		conn.Close()
		return nil, err
	}
	return conn, nil
}

func TestFrontendProcessFixture(t *testing.T) {
	switch role := os.Getenv(frontendProcessFixture); role {
	case "":
		return
	case "relay":
		if err := run(context.Background(), []string{"--provider", "openai", "--integration-supervised-relay"},
			os.Stdin, os.Stdout, os.Stderr, func(string) string { return "" }, voice.ServeOpenAI, voice.ServeGrok, nil); err != nil {
			t.Fatal(err)
		}
	case "server":
		fixtureProvider := func(ctx context.Context, ln net.Listener, _ string) error {
			return voice.Serve(ctx, ln, voice.DeterministicReply)
		}
		if err := run(context.Background(), []string{"--frontend-supervised", "--provider", "grok"},
			os.Stdin, os.Stdout, os.Stderr, func(string) string { return "" }, nil, fixtureProvider, nil); err != nil {
			t.Fatal(err)
		}
	default:
		conn, err := net.DialTimeout("tcp4", role, time.Second)
		if err != nil {
			t.Fatal(err)
		}
		defer conn.Close()
		if err := conn.SetReadDeadline(time.Now().Add(time.Second)); err != nil {
			t.Fatal(err)
		}
		var b [1]byte
		n, err := conn.Read(b[:])
		if n != 0 || err == nil {
			t.Fatal("separate caller received data")
		}
		if timeout, ok := err.(net.Error); ok && timeout.Timeout() {
			t.Fatalf("separate caller was not disconnected: %v", err)
		}
	}
}
