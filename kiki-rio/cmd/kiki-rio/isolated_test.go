package main

import (
	"bytes"
	"context"
	"encoding/json"
	"github.com/ryumiel/kiki/kiki-rio/internal/voicetest"
	"io"
	"net"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/lifecycle"
)

func runIsolatedTest(t *testing.T, ctx context.Context, args []string, output io.Writer) error {
	t.Helper()
	return run(ctx, args, strings.NewReader(""), output, io.Discard,
		func(string) string {
			t.Error("isolated launch consulted process settings")
			return ""
		}, nil, nil,
		func(context.Context, lifecycle.Config, string, func(string)) error {
			t.Error("isolated launch entered managed discovery")
			return nil
		})
}

func TestIsolatedForegroundBindsAndServesUntilCanceled(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	output := make(launchAnnouncement, 1)
	done := make(chan error, 1)
	go func() {
		done <- runIsolatedTest(t, ctx, []string{"--isolated", "-provider", "deterministic", "-listen", "127.0.0.1:0"}, output)
	}()
	address := launchAddress(t, ctx, output)
	conn, err := net.DialTimeout("tcp", address, time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if err := conn.SetDeadline(time.Now().Add(time.Second)); err != nil {
		t.Fatal(err)
	}
	peer := voicetest.Upgrade(t, conn)
	if err := peer.Encode(json.RawMessage(`{"type":"hello","request_id":1,"version":4}`)); err != nil {
		t.Fatal(err)
	}
	raw, err := peer.Message()
	line := string(raw)
	if err != nil || !strings.Contains(line, `"type":"hello_reply"`) || !strings.Contains(line, `"result":"ok"`) {
		t.Fatalf("isolated listener did not answer v4 hello: %q (%v)", line, err)
	}
	cancel()
	select {
	case err := <-done:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("isolated listener did not stop with its owner")
	}
	if replacement, err := net.DialTimeout("tcp", address, 250*time.Millisecond); err == nil {
		replacement.Close()
		t.Fatal("isolated listener remained reachable after its owner stopped")
	}
}

func TestIsolatedForegroundRejectsMisconfigurationAndOccupiedAddress(t *testing.T) {
	occupied, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer occupied.Close()
	for _, test := range []struct {
		name string
		args []string
		want string
	}{
		{"occupied", []string{"--isolated", "-listen", occupied.Addr().String()}, "bind isolated Rio"},
		{"managed", []string{"start", "--isolated"}, "isolated mode requires"},
		{"managed child", []string{"_serve", "--isolated"}, "isolated mode requires"},
		{"provider", []string{"--isolated", "-provider", "openai"}, "isolated mode requires"},
		{"pairing", []string{"--isolated", "-pairing-profile", "test"}, "isolated mode requires"},
		{"DCS", []string{"--isolated", "--connect-core"}, coreMigration},
		{"positional", []string{"--isolated", "stray"}, "isolated mode requires"},
		{"nonlocal", []string{"--isolated", "-listen", "0.0.0.0:0"}, "loopback IP"},
	} {
		t.Run(test.name, func(t *testing.T) {
			var output bytes.Buffer
			ctx, cancel := context.WithTimeout(t.Context(), time.Second)
			defer cancel()
			err := runIsolatedTest(t, ctx, test.args, &output)
			if err == nil || !strings.Contains(err.Error(), test.want) || output.Len() != 0 {
				t.Fatalf("isolated launch reported readiness or wrong failure: %v, %q", err, output.String())
			}
		})
	}
}
