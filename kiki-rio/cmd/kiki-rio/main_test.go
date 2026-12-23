package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"github.com/ryumiel/kiki/kiki-rio/internal/voicetest"
	"io"
	"net"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"testing/synctest"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/lifecycle"
	"github.com/ryumiel/kiki/kiki-rio/internal/rioapp"
	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

func runTest(ctx context.Context, args []string, stdout, stderr io.Writer, lookup func(string) string, openAI, grok providerServer) error {
	return run(ctx, args, strings.NewReader(""), stdout, stderr, lookup, openAI, grok,
		func(ctx context.Context, config lifecycle.Config, command string, onReady func(string)) error {
			if command != "" {
				return fmt.Errorf("unexpected managed test command %q", command)
			}
			ln, err := net.Listen("tcp", config.Listen)
			if err != nil {
				return err
			}
			onReady(ln.Addr().String())
			return rioapp.ServeManaged(ctx, ln, voice.DeterministicReply, voice.Lifecycle{})
		})
}

type launchAnnouncement chan string

func (ch launchAnnouncement) Write(p []byte) (int, error) {
	ch <- string(p)
	return len(p), nil
}

func launchAddress(t *testing.T, ctx context.Context, output launchAnnouncement) string {
	t.Helper()
	select {
	case line := <-output:
		addr, ok := strings.CutPrefix(strings.TrimSpace(line), "Kiki Rio v4 listening on ")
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
				done <- runTest(ctx, args, output, io.Discard, func(string) string {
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
			reader := voicetest.Upgrade(t, conn)
			send := func(value string) {
				t.Helper()
				if err := reader.Encode(json.RawMessage(value)); err != nil {
					t.Fatal(err)
				}
			}
			expect := func(fragment string) {
				t.Helper()
				raw, err := reader.Message()
				line := string(raw)
				if err != nil || !strings.Contains(line, fragment) {
					t.Fatalf("expected %q, got %q (%v)", fragment, line, err)
				}
			}
			send(`{"type":"hello","request_id":1,"version":4}`)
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

func TestCommandProtectedProviderDispatch(t *testing.T) {
	for _, tc := range []struct {
		name         string
		args         []string
		wantProvider string
		wantError    string
	}{
		{"openai", []string{"start", "-provider", "openai", "-pairing-profile", "fixture"}, "openai", ""},
		{"grok", []string{"-provider", "grok", "-pairing-profile", "fixture"}, "grok", ""},
		{"detached grok", []string{"start", "-provider", "grok", "-pairing-profile", "fixture"}, "grok", ""},
		{"empty foreground profile", []string{"-provider", "openai", "-pairing-profile", ""}, "", "pairing profile must not be empty"},
		{"positional before profile", []string{"-provider", "openai", "extra", "-pairing-profile="}, "", "unexpected arguments"},
		{"flag terminator before profile", []string{"-provider", "grok", "--", "-pairing-profile="}, "", "unexpected arguments"},
		{"empty managed profile", []string{"start", "-provider", "openai", "-pairing-profile="}, "", "pairing profile must not be empty"},
		{"managed grok without pairing", []string{"start", "-provider", "grok"}, "", realtimeMigration},
		{"protected DCS", []string{"-provider", "grok", "--connect-core", "-pairing-profile", "fixture"}, "", coreMigration},
		{"protected Training", []string{"-provider", "openai", "-mode", "training", "-pairing-profile", "fixture"}, "", trainingMigration},
		{"detached Training", []string{"start", "-provider", "openai", "-mode", "training", "-pairing-profile", "fixture"}, "", trainingMigration},
		{"protected wildcard", []string{"-provider", "openai", "-listen", "0.0.0.0:0", "-pairing-profile", "fixture"}, "", "listen address must use a loopback IP"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			calls := 0
			err := run(context.Background(), tc.args, strings.NewReader(""), io.Discard, io.Discard, func(key string) string {
				t.Fatalf("managed launch unexpectedly consulted %s", key)
				return ""
			}, unreachableProvider, unreachableProvider, func(ctx context.Context, config lifecycle.Config, _ string, _ func(string)) error {
				calls++
				if config.PairingProfile != "fixture" || config.Provider != tc.wantProvider || config.Listen != "127.0.0.1:0" {
					t.Errorf("unexpected managed configuration: %#v", config)
				}
				return nil
			})
			if tc.wantError != "" {
				if err == nil || err.Error() != tc.wantError || calls != 0 {
					t.Fatalf("unsupported launch reached managed service: %v", err)
				}
			} else if err != nil || calls != 1 {
				t.Fatalf("protected launch did not reach managed service: %v", err)
			}
		})
	}
}

func unreachableProvider(context.Context, net.Listener, string) error {
	return errors.New("unexpected foreground provider")
}

func TestCommandRejectsUnknownProviderAndNonLoopback(t *testing.T) {
	for _, args := range [][]string{{"-provider", "unknown"}, {"-provider", "openai", "-listen", "0.0.0.0:0"}} {
		err := runTest(context.Background(), args, io.Discard, io.Discard, func(string) string {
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
func TestManagedStartProviderSelection(t *testing.T) {
	lookup := func(key string) string {
		t.Fatalf("managed launch unexpectedly consulted %s", key)
		return ""
	}
	var launched []string
	launch := func(_ context.Context, config lifecycle.Config, command string, ready func(string)) error {
		launched = append(launched, config.Provider)
		if command != "start" || !config.ListenExplicit {
			t.Fatalf("unexpected managed startup: %#v, %q", config, command)
		}
		ready("127.0.0.1:4000")
		return nil
	}
	if err := run(t.Context(), []string{"start", "-listen", "127.0.0.1:0"}, strings.NewReader(""),
		io.Discard, io.Discard, lookup, nil, nil, launch); err != nil {
		t.Fatal(err)
	}
	if err := run(t.Context(), []string{"start", "-provider", "openai", "-pairing-profile", "fixture", "-listen", "127.0.0.1:0"}, strings.NewReader(""),
		io.Discard, io.Discard, lookup, nil, nil, launch); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		args []string
		want string
	}{
		{[]string{"start", "-provider", "grok"}, realtimeMigration},
		{[]string{"start", "-provider", "openai", "-mode", "training"}, trainingMigration},
		{[]string{"_serve", "-provider", "openai", "--connect-core"}, coreMigration},
	} {
		if err := run(t.Context(), tc.args, strings.NewReader(""), io.Discard, io.Discard, lookup, nil, nil, launch); err == nil || err.Error() != tc.want {
			t.Fatalf("%v: got %v, want %q", tc.args, err, tc.want)
		}
	}
	if strings.Join(launched, ",") != "deterministic,openai" {
		t.Fatalf("managed launches = %v, want deterministic and openai", launched)
	}
}

func TestConfirmationExpiresWithIdleInput(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		input, writer := io.Pipe()
		defer input.Close()
		defer writer.Close()
		ctx, cancel := context.WithTimeout(context.Background(), 20*time.Millisecond)
		defer cancel()
		if ok, err := readConfirmation(ctx, input); ok || !errors.Is(err, context.DeadlineExceeded) {
			t.Fatalf("idle prompt result: %v, %v", ok, err)
		}
	})
}

type partialPreviewWriter struct {
	t   *testing.T
	err error
}

func (w partialPreviewWriter) Write(p []byte) (int, error) {
	w.t.Helper()
	roster := strings.Index(string(p), "Unpaired")
	if roster < 0 {
		w.t.Fatalf("preview did not contain the client roster: %q", p)
	}
	return roster, w.err
}

func TestStopRequiresCompletePreviewBeforeReadingConfirmation(t *testing.T) {
	clients := []lifecycle.Client{{ID: "1", Label: "Unpaired"}}
	status := lifecycle.Status{Impact: "Stopping Rio ends the conversation for everyone.", Clients: &clients}
	failure := errors.New("injected output failure")
	for _, tc := range []struct {
		name  string
		cause error
		want  error
	}{
		{name: "write error in roster", cause: failure, want: failure},
		{name: "short write in roster", want: io.ErrShortWrite},
	} {
		t.Run(tc.name, func(t *testing.T) {
			answer := strings.NewReader("y\n")
			ok, err := confirmStop(t.Context(), status, answer, partialPreviewWriter{t: t, err: tc.cause})
			if ok || !errors.Is(err, tc.want) || answer.Len() != 2 {
				t.Fatalf("incomplete preview consumed confirmation or allowed Stop: confirmed=%v, error=%v, unread=%d", ok, err, answer.Len())
			}
		})
	}
}

func TestRetiredLaunchersRejectBeforeProviderSetup(t *testing.T) {
	for _, tc := range []struct {
		args []string
		want string
	}{
		{[]string{"--provider", "openai"}, realtimeMigration},
		{[]string{"--provider", "grok"}, realtimeMigration},
		{[]string{"start", "--provider", "openai"}, realtimeMigration},
		{[]string{"_serve", "--provider", "openai"}, realtimeMigration},
		{[]string{"--connect-core"}, coreMigration},
		{[]string{"--provider", "grok", "--connect-core", "--integration-supervised-relay"}, coreMigration},
		{[]string{"--mode", "training"}, trainingMigration},
		{[]string{"memory", "status"}, "unexpected arguments"},
		{[]string{"flight-notes", "export"}, "flight notes moved to kiki-cli flight-notes"},
	} {
		err := runTest(t.Context(), tc.args, io.Discard, io.Discard, func(key string) string {
			t.Fatalf("retired launch consulted %s", key)
			return ""
		}, unreachableProvider, unreachableProvider)
		if err == nil || !strings.Contains(err.Error(), tc.want) {
			t.Errorf("%v returned %v, want %q", tc.args, err, tc.want)
		}
	}
}

func TestProtectedMemorySources(t *testing.T) {
	// Exercise registry admission without connecting a client or a model.
	// A stale preference path must not block current Memory sources.
	t.Setenv("KIKI_RIO_MEMORY_CONFIG", "unreadable-fixture")
	t.Setenv("KIKI_RIO_MEMORY_SOURCES", t.TempDir())
	for _, provider := range []string{"openai", "grok"} {
		ctx, cancel := context.WithTimeout(t.Context(), 3*time.Second)
		err := run(ctx, []string{"--provider", provider, "--pairing-profile", "fixture"}, strings.NewReader(""), io.Discard, io.Discard, os.Getenv, unreachableProvider, unreachableProvider,
			func(ctx context.Context, config lifecycle.Config, _ string, _ func(string)) error {
				ln, err := net.Listen("tcp", "127.0.0.1:0")
				if err != nil {
					return err
				}
				defer ln.Close()
				if config.Provider == "openai" {
					return rioapp.ServeManagedOpenAI(ctx, ln, "", voice.Lifecycle{})
				}
				return rioapp.ServeManagedGrok(ctx, ln, "", voice.Lifecycle{})
			})
		cancel()
		if err == nil || !strings.Contains(err.Error(), "invalid or unavailable Rio memory source") {
			t.Fatalf("%s did not validate registration: %v", provider, err)
		}
	}
}

func TestSourcesCommandBeforeStartup(t *testing.T) {
	name := filepath.Join(t.TempDir(), "sources.json")
	if err := os.WriteFile(name, []byte(`{"sources":[]}`), 0600); err != nil {
		t.Fatal(err)
	}
	var out strings.Builder
	lookup := func(key string) string {
		if key != "KIKI_RIO_MEMORY_SOURCES" {
			t.Fatalf("unexpected startup lookup %s", key)
		}
		return name
	}
	if err := run(t.Context(), []string{"sources", "list"}, nil, &out, io.Discard, lookup, nil, nil, nil); err != nil || !strings.Contains(out.String(), `"sources":[]`) {
		t.Fatalf("sources list: %v, %s", err, out.String())
	}
}
