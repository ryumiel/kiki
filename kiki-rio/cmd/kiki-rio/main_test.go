package main

import (
	"bufio"
	"context"
	"fmt"
	"io"
	"net"
	"strings"
	"testing"
	"time"
)

type launchAnnouncement chan string

func (ch launchAnnouncement) Write(p []byte) (int, error) {
	ch <- string(p)
	return len(p), nil
}

func launchAddress(t *testing.T, ctx context.Context, output launchAnnouncement) string {
	t.Helper()
	select {
	case line := <-output:
		addr, ok := strings.CutPrefix(strings.TrimSpace(line), "Kiki Rio v3 listening on ")
		if !ok {
			t.Fatalf("unexpected startup output: %q", line)
		}
		return addr
	case <-ctx.Done():
		t.Fatal("no standby listener announced")
		return ""
	}
}

func TestCommandDeterministicDefaultAndExplicit(t *testing.T) {
	for _, args := range [][]string{nil, {"-provider", "deterministic"}} {
		t.Run(fmt.Sprint(args), func(t *testing.T) {
			ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
			defer cancel()
			output := make(launchAnnouncement, 1)
			done := make(chan error, 1)
			go func() {
				done <- run(ctx, args, output, io.Discard, func(string) string {
					t.Error("deterministic command looked up personal configuration")
					return ""
				}, func(context.Context, net.Listener, string) error {
					t.Error("deterministic command activated OpenAI")
					return nil
				}, func(context.Context, net.Listener, string) error {
					t.Error("deterministic command activated Grok")
					return nil
				})
			}()
			conn, err := net.DialTimeout("tcp", launchAddress(t, ctx, output), time.Second)
			if err != nil {
				t.Fatal(err)
			}
			defer conn.Close()
			conn.SetDeadline(time.Now().Add(time.Second))
			reader := bufio.NewReader(conn)
			send := func(value string) {
				t.Helper()
				if _, err := fmt.Fprintln(conn, value); err != nil {
					t.Fatal(err)
				}
			}
			expect := func(fragment string) {
				t.Helper()
				line, err := reader.ReadString('\n')
				if err != nil || !strings.Contains(line, fragment) {
					t.Fatalf("expected %q, got %q (%v)", fragment, line, err)
				}
			}
			send(`{"type":"hello","request_id":1,"version":3}`)
			expect(`"type":"hello_reply"`)
			expect(`"provider":"unavailable"`)
			send(`{"type":"media_ready","request_id":2,"ready":true}`)
			expect(`"result":"ok"`)
			expect(`"type":"status"`)
			send(`{"type":"start","request_id":3}`)
			expect(`"reason":"operation_started"`)
			expect(`"provider":"ready"`)
			cancel()
			select {
			case err := <-done:
				if err != nil {
					t.Fatal(err)
				}
			case <-time.After(time.Second):
				t.Fatal("command did not stop with its context")
			}
		})
	}
}

func TestCommandExplicitOpenAISelection(t *testing.T) {
	lookups, calls := 0, 0
	const fixturePath = "synthetic-selected-path"
	output := make(launchAnnouncement, 1)
	err := run(context.Background(), []string{"-provider", "openai"}, output, io.Discard, func(key string) string {
		lookups++
		if key != "RIO_CODEX_AUTH_PATH" {
			t.Error("unexpected process setting lookup")
		}
		return fixturePath
	}, func(_ context.Context, listener net.Listener, path string) error {
		calls++
		if !listener.Addr().(*net.TCPAddr).IP.IsLoopback() || path != fixturePath {
			t.Error("explicit configuration did not reach the loopback serving boundary")
		}
		return nil
	}, nil)
	if err != nil || lookups != 1 || calls != 1 {
		t.Fatalf("explicit selection dispatch: lookups=%d calls=%d err=%v", lookups, calls, err)
	}
	if strings.Contains(<-output, fixturePath) {
		t.Fatal("startup announcement included the private configured path")
	}
}

func TestCommandExplicitGrokSelection(t *testing.T) {
	const fixtureKey = "synthetic-grok-key"
	output := make(launchAnnouncement, 1)
	calls := 0
	err := run(context.Background(), []string{"-provider", "grok"}, output, io.Discard, func(key string) string {
		if key != "XAI_API_KEY" {
			t.Errorf("unexpected process setting lookup: %s", key)
		}
		return fixtureKey
	}, func(context.Context, net.Listener, string) error {
		t.Error("Grok selection activated OpenAI")
		return nil
	}, func(_ context.Context, listener net.Listener, key string) error {
		calls++
		if !listener.Addr().(*net.TCPAddr).IP.IsLoopback() || key != fixtureKey {
			t.Error("Grok selection did not pass its credential to the loopback serving boundary")
		}
		return nil
	})
	if err != nil || calls != 1 {
		t.Fatalf("Grok selection: calls=%d err=%v", calls, err)
	}
	if strings.Contains(<-output, fixtureKey) {
		t.Fatal("startup announcement included the credential")
	}
}

func TestCommandRejectsUnknownProviderAndNonLoopback(t *testing.T) {
	for _, args := range [][]string{{"-provider", "unknown"}, {"-provider", "openai", "-listen", "0.0.0.0:0"}} {
		err := run(context.Background(), args, io.Discard, io.Discard, func(string) string {
			t.Error("invalid launch looked up a sensitive setting")
			return ""
		}, func(context.Context, net.Listener, string) error {
			t.Error("invalid launch entered OpenAI serving")
			return nil
		}, nil)
		if err == nil {
			t.Fatal("invalid launch accepted")
		}
	}
}
func TestCommandDCSRejectsUnsupportedProviderBeforeLookup(t *testing.T) {
	for _, args := range [][]string{{"-dcs"}, {"-provider", "grok", "-dcs"}} {
		if err := run(context.Background(), args, io.Discard, io.Discard, func(key string) string {
			t.Fatalf("unsupported DCS launch looked up %s", key)
			return ""
		}, nil, nil); err == nil || !strings.Contains(err.Error(), "-provider openai") {
			t.Fatalf("unsupported DCS launch returned %v", err)
		}
	}
}
func TestCommandTrainingRequiresOpenAI(t *testing.T) {
	for _, args := range [][]string{{"-mode", "training"}, {"-mode", "unknown"}, {"-mode", "training", "-provider", "openai", "-dcs"}} {
		if err := run(context.Background(), args, io.Discard, io.Discard, func(string) string { return "" }, nil, nil); err == nil {
			t.Fatalf("accepted %v", args)
		}
	}
}
