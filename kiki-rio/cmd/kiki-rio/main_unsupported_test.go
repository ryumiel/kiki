//go:build !windows && (!darwin || !cgo)

package main

import (
	"context"
	"encoding/json"
	"github.com/ryumiel/kiki/kiki-rio/internal/voicetest"
	"io"
	"net"
	"strings"
	"testing"
	"time"
)

func TestForegroundWithoutNativeManagement(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	lookup := func(string) string { return "" }
	for _, command := range []string{"start", "status", "stop", "_serve"} {
		err := run(ctx, []string{command}, strings.NewReader("y\n"), io.Discard, io.Discard, lookup, nil, nil, launchStandalone)
		if err == nil || !strings.Contains(err.Error(), "managed local Rio requires") {
			t.Fatalf("%s with no native adapter returned %v", command, err)
		}
	}

	output := make(launchAnnouncement, 1)
	done := make(chan error, 1)
	go func() {
		done <- run(ctx, nil, strings.NewReader(""), output, io.Discard, lookup, nil, nil, launchStandalone)
	}()
	conn, err := (&net.Dialer{}).DialContext(ctx, "tcp", launchAddress(t, ctx, output))
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	deadline, _ := ctx.Deadline()
	if err := conn.SetDeadline(deadline); err != nil {
		t.Fatal(err)
	}
	peer := voicetest.Upgrade(t, conn)
	if err := peer.Encode(json.RawMessage(`{"type":"hello","request_id":1,"version":4}`)); err != nil {
		t.Fatal(err)
	}
	raw, err := peer.Message()
	reply := string(raw)
	if err != nil || !strings.Contains(reply, `"type":"hello_reply"`) {
		t.Fatalf("foreground voice hello returned %q, %v", reply, err)
	}
	cancel()
	select {
	case err := <-done:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(time.Second):
		t.Fatal("foreground service did not stop after cancel")
	}
}
