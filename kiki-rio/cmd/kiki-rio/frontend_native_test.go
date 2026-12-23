//go:build windows || (darwin && cgo)

package main

import (
	"bufio"
	"context"
	"encoding/json"
	"github.com/ryumiel/kiki/kiki-rio/internal/voicetest"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/rioapp"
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
	if product := os.Getenv("KIKI_TEST_RIO_PRODUCT"); product != "" {
		if !filepath.IsAbs(product) {
			t.Fatal("Rio product must be an absolute build artifact")
		}
		flag := "--frontend-supervised"
		if mode == "relay" {
			flag = "--integration-supervised-relay"
		}
		server = exec.CommandContext(ctx, product, "--provider", "openai", flag)
		server.Env = append(os.Environ(), "RIO_CODEX_AUTH_PATH="+filepath.Join(t.TempDir(), "absent.json"))
	}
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
	address, ok := strings.CutPrefix(strings.TrimSpace(line), "Kiki Rio v4 listening on ")
	if err != nil || !ok {
		t.Fatalf("owned fixture did not start: %q, %v", line, err)
	}

	outsider := exec.CommandContext(ctx, os.Args[0], "-test.run=^TestFrontendProcessFixture$")
	outsider.Env = append(os.Environ(), frontendProcessFixture+"="+address)
	if output, err := outsider.CombinedOutput(); err != nil {
		t.Fatalf("separate process fixture: %v\n%s", err, output)
	}

	conn, err := openFrontendTestStream(t, address, mode == "relay")
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	reader := conn
	raw, err := reader.Message()
	line = string(raw)
	if err != nil || !strings.Contains(line, `"type":"hello_reply"`) {
		t.Fatalf("original launcher did not get Ready on its stream: %q, %v", line, err)
	}
	var hello map[string]any
	if err := json.Unmarshal([]byte(line), &hello); err != nil {
		t.Fatal(err)
	}
	features, _ := hello["optional_features"].([]any)
	if slices.Contains(features, any("scoped-relay/1")) != (mode == "relay") {
		t.Fatalf("unexpected relay authority: %v", hello)
	}
	if !slices.Contains(features, any("general-definition/1")) {
		t.Fatalf("verified launcher received no client-owned General support: %v", hello)
	}
	read := func(kind string) map[string]any {
		t.Helper()
		for {
			var frame map[string]any
			line, err := reader.Message()
			if err != nil || json.Unmarshal(line, &frame) != nil {
				t.Fatalf("waiting for %s: %v", kind, err)
			}
			if frame["type"] == kind {
				return frame
			}
		}
	}
	conversation := read("conversation_ready")["conversation_id"]
	write := conn
	base := map[string]any{"type": "base_definition_request", "request_id": 2, "conversation_id": conversation, "op": "status"}
	if err := write.Encode(base); err != nil {
		t.Fatal(err)
	}
	if got := read("base_definition_reply"); got["result"] != "definition_required" {
		t.Fatal(got)
	}
	base["request_id"], base["op"] = 3, "register"
	base["definition"] = map[string]any{"instructions": "", "tools": []any{}, "output_profile": "provider_audio"}
	if err := write.Encode(base); err != nil {
		t.Fatal(err)
	}
	if got := read("base_definition_reply"); got["result"] != "ok" || got["revision"] == nil {
		t.Fatal(got)
	}
	if mode == "relay" {
		publication := `{"type":"core_relay_publish_v2","request_id":4,
			"source_instance_id":"fixture-workspace","context":{},"availability":"available",
            "context_scope_id":"one","transition_revision":"1","observation_revision":"1","observation_validity":{},
            "activity_definition":{"execution_profile":"scoped-relay/1","activity_id":"dcs","definition_revision":"00000000000000000000000000000002",
				"instructions":"Reflect the fixture workspace state."},
			"capabilities":[{"id":"workspace_probe","readOnly":true,
				"tool":{"type":"function","name":"workspace_probe","description":"Read the fixture workspace.",
					"parameters":{"type":"object","properties":{"selector":{"type":"object"}},
						"required":["selector"],"additionalProperties":false}}}],
			"module_capabilities":[{"capability":{"id":"workspace_page","readOnly":false,
				"tool":{"type":"function","name":"workspace_page","description":"Read another fixture page.",
					"parameters":{"type":"object","properties":{"page":{"type":"integer","minimum":1}},
						"required":["page"],"additionalProperties":false}}},"read_continuation":true}]}`
		if err := write.Encode(json.RawMessage(publication)); err != nil {
			t.Fatal(err)
		}
		if got := read("core_relay_publish_reply"); got["result"] != "ok" || got["publication_id"] == nil {
			t.Fatal(got)
		}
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

func openFrontendTestStream(t *testing.T, address string, relay bool) (*voicetest.Peer, error) {
	conn, err := net.DialTimeout("tcp4", address, time.Second)
	if err != nil {
		return nil, err
	}
	var peer *voicetest.Peer
	if err = conn.SetDeadline(time.Now().Add(time.Second)); err == nil {
		hello := map[string]any{"type": "hello", "request_id": 1, "version": 4}
		features := []string{"base-definition/1", "general-definition/1", "voice-handoff/1"}
		if relay {
			features = append(features, "device-capabilities/2", "activity-selection/2", "scoped-relay/1", "client-activity/1",
				"core-activity-registration/1", "core-relay-notices/1", "core-relay-records/2")
		}
		hello["optional_features"] = features
		peer = voicetest.Upgrade(t, conn)
		err = peer.Encode(hello)
	}
	if err != nil {
		conn.Close()
		return nil, err
	}
	return peer, nil
}

func TestFrontendProcessFixture(t *testing.T) {
	switch role := os.Getenv(frontendProcessFixture); role {
	case "":
		return
	case "relay":
		if err := run(context.Background(), []string{"--provider", "openai", "--integration-supervised-relay"},
			os.Stdin, os.Stdout, os.Stderr, func(string) string { return "" }, rioapp.ServeOpenAI, rioapp.ServeGrok, nil); err != nil {
			t.Fatal(err)
		}
	case "server":
		if err := run(context.Background(), []string{"--frontend-supervised", "--provider", "openai"},
			os.Stdin, os.Stdout, os.Stderr, func(string) string { return "" }, rioapp.ServeOpenAI, rioapp.ServeGrok, nil); err != nil {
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
