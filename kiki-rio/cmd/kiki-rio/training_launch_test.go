package main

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
)

func TestStandaloneTrainingThroughCLI(t *testing.T) {
	product := os.Getenv("KIKI_TEST_RIO_PRODUCT")
	if product == "" {
		t.Skip("set KIKI_TEST_RIO_PRODUCT to the built Rio executable")
	}
	ctx, cancel := context.WithTimeout(t.Context(), 8*time.Second)
	defer cancel()
	child := exec.CommandContext(ctx, product, "-provider", "openai", "-mode", "training")
	child.Env = append(child.Environ(), "RIO_CODEX_AUTH_PATH="+filepath.Join(t.TempDir(), "absent.json"))
	stdout, err := child.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	child.Stderr = os.Stderr
	if err := child.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() {
		cancel()
		_ = child.Wait()
	}()
	line, err := bufio.NewReader(stdout).ReadString('\n')
	if err != nil {
		t.Fatalf("read readiness announcement: %v", err)
	}
	address, ok := strings.CutPrefix(strings.TrimSpace(line), "Kiki Rio v3 listening on ")
	endpoint, parseErr := net.ResolveTCPAddr("tcp", address)
	if !ok || parseErr != nil || !endpoint.IP.IsLoopback() || endpoint.Port == 0 {
		t.Fatalf("unexpected readiness announcement %q", line)
	}
	conn, err := (&net.Dialer{}).DialContext(ctx, "tcp", address)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	deadline, _ := ctx.Deadline()
	if err := conn.SetDeadline(deadline); err != nil {
		t.Fatal(err)
	}
	decoder := json.NewDecoder(conn)
	send := func(request string) {
		t.Helper()
		if _, err := fmt.Fprintln(conn, request); err != nil {
			t.Fatal(err)
		}
	}
	read := func(kind string, request any) map[string]any {
		t.Helper()
		for {
			var frame map[string]any
			if err := decoder.Decode(&frame); err != nil {
				t.Fatalf("read %s: %v", kind, err)
			}
			if frame["type"] == kind && frame["request_id"] == request {
				return frame
			}
		}
	}
	send(`{"type":"hello","request_id":1,"version":3}`)
	if hello := read("hello_reply", float64(1)); hello["result"] != "ok" || hello["mode"] != "training" {
		t.Fatalf("Training hello: %#v", hello)
	}
	if status := read("status", nil); status["core"] != "not_applicable" || status["mode"] != "training" {
		t.Fatalf("initial Training status: %#v", status)
	}
	send(`{"type":"media_ready","request_id":2,"ready":true}`)
	if media := read("reply", float64(2)); media["result"] != "ok" {
		t.Fatalf("media readiness: %#v", media)
	}
	send(`{"type":"start","request_id":3}`)
	if start := read("reply", float64(3)); start["result"] != "not_ready" ||
		start["reason"] != "activity_owner_required" || start["operation_id"] != nil {
		t.Fatalf("fixture must refuse Start without admitting an operation: %#v", start)
	}
	send(`{"type":"heartbeat"}`)
	read("heartbeat", nil)
}
