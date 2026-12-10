package main

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
	"github.com/ryumiel/kiki/kiki-rio/internal/lifecycle"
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
			return voice.ServeManaged(ctx, ln, voice.DeterministicReply, voice.Lifecycle{})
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
	err := runTest(context.Background(), []string{"-provider", "openai"}, output, io.Discard, func(key string) string {
		lookups++
		switch key {
		case "RIO_CODEX_AUTH_PATH":
			return fixturePath
		case memoryConfigSetting:
			return ""
		default:
			t.Fatalf("unexpected process setting lookup: %s", key)
			return ""
		}
	}, func(ctx context.Context, listener net.Listener, path string) error {
		assertGeneralLaunchPolicy(t, ctx)
		calls++
		if !listener.Addr().(*net.TCPAddr).IP.IsLoopback() || path != fixturePath {
			t.Error("explicit configuration did not reach the loopback serving boundary")
		}
		return nil
	}, nil)
	if err != nil || lookups != 2 || calls != 1 {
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
	err := runTest(context.Background(), []string{"-provider", "grok"}, output, io.Discard, func(key string) string {
		if key != "XAI_API_KEY" {
			t.Errorf("unexpected process setting lookup: %s", key)
		}
		return fixtureKey
	}, func(context.Context, net.Listener, string) error {
		t.Error("Grok selection activated OpenAI")
		return nil
	}, func(ctx context.Context, listener net.Listener, key string) error {
		assertGeneralLaunchPolicy(t, ctx)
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
		{"managed grok without pairing", []string{"start", "-provider", "grok"}, "", "managed Grok General requires a pairing profile"},
		{"protected DCS", []string{"-provider", "grok", "--connect-core", "-pairing-profile", "fixture"}, "", "managed Rio requires General mode without DCS"},
		{"protected Training", []string{"-provider", "openai", "-mode", "training", "-pairing-profile", "fixture"}, "openai", ""},
		{"detached Training", []string{"start", "-provider", "openai", "-mode", "training", "-pairing-profile", "fixture"}, "", "managed Rio requires General mode without DCS"},
		{"protected wildcard", []string{"-provider", "openai", "-listen", "0.0.0.0:0", "-pairing-profile", "fixture"}, "", "listen address must use a loopback IP"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			calls := 0
			err := run(context.Background(), tc.args, strings.NewReader(""), io.Discard, io.Discard, func(string) string {
				t.Fatal("protected CLI looked up a provider credential before managed dispatch")
				return ""
			}, unreachableProvider, unreachableProvider, func(ctx context.Context, config lifecycle.Config, _ string, _ func(string)) error {
				calls++
				if config.RequiredActivity == "" {
					assertGeneralLaunchPolicy(t, ctx)
				} else if interaction.PolicyFrom(ctx).Define != nil {
					t.Fatal("owner-required Training inherited the General persona")
				}
				if config.PairingProfile != "fixture" || config.Provider != tc.wantProvider || config.Listen != "127.0.0.1:0" ||
					(config.RequiredActivity == "flight_training") != (tc.name == "protected Training") {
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

func assertGeneralLaunchPolicy(t *testing.T, ctx context.Context) {
	t.Helper()
	policy := interaction.PolicyFrom(ctx)
	if policy.Define == nil || policy.Compatibility == nil || policy.Capture != nil {
		t.Fatalf("unexpected General policy at launch")
	}
	if got := policy.Define(interaction.Turn{UseGeneralInstructions: true}).Instructions; got != kikiapp.PersonalInstructions {
		t.Fatalf("General launch selected unexpected instructions: %q", got)
	}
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
func TestCommandDCSRejectsUnsupportedProviderBeforeLookup(t *testing.T) {
	if err := runTest(context.Background(), []string{"--connect-core"}, io.Discard, io.Discard, func(key string) string {
		t.Fatalf("unsupported DCS launch looked up %s", key)
		return ""
	}, nil, nil); err == nil || !strings.Contains(err.Error(), "-provider openai or -provider grok") {
		t.Fatalf("unsupported DCS launch returned %v", err)
	}
}

func TestDirectCoreFlagDoesNotSelectSupervisedTransport(t *testing.T) {
	for _, tc := range []struct {
		args []string
		want string
	}{
		{[]string{"-provider", "openai", "-dcs"}, "flag provided but not defined"},
		{[]string{"-provider", "openai", "--connect-core", "--integration-supervised-relay"}, "supervised Integration Rio requires"},
	} {
		err := runTest(context.Background(), tc.args, io.Discard, io.Discard, func(key string) string {
			t.Fatalf("unexpected credential lookup: %s", key)
			return ""
		}, func(context.Context, net.Listener, string) error {
			t.Fatal("invalid flag combination started the server")
			return nil
		}, nil)
		if err == nil || !strings.Contains(err.Error(), tc.want) {
			t.Fatalf("%v returned %v, want %q", tc.args, err, tc.want)
		}
	}
}

func TestCommandConfiguredDCSKeepsItsVoiceMode(t *testing.T) {
	for _, provider := range []string{"openai", "grok"} {
		t.Run(provider, func(t *testing.T) {
			testCommandConfiguredDCSMode(t, provider)
		})
	}
}

func TestCredentialDiagnosticsRequireMarkedForegroundDCS(t *testing.T) {
	root := t.TempDir()
	t.Setenv("KIKI_DATA_DIR", root)
	core := httptest.NewServer(http.NotFoundHandler())
	defer core.Close()
	type fixture struct {
		name, provider, marker, authPath, reason string
		dcs                                      bool
	}
	cases := []fixture{
		{"owned openai missing path", "openai", "1", "", "openai_auth_required", true},
		{"owned grok missing key", "grok", "1", "", "grok_key_required", true},
		{"external DCS", "openai", "", "", "provider_unavailable", true},
		{"noncanonical marker", "grok", "true", "", "provider_unavailable", true},
		{"marked General", "openai", "1", "", "provider_unavailable", false},
	}
	if runtime.GOOS == "windows" {
		cases = append(cases, fixture{"owned openai missing file", "openai", "1", filepath.Join(root, "absent.json"), "openai_auth_required", true})
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			args := []string{"-provider", tc.provider}
			if tc.dcs {
				args = append(args, "--connect-core")
			}
			ctx, cancel := context.WithTimeout(context.Background(), 6*time.Second)
			defer cancel()
			output := make(launchAnnouncement, 1)
			done := make(chan error, 1)
			go func() {
				done <- runTest(ctx, args, output, io.Discard, func(key string) string {
					if !tc.dcs && key == "KIKI_RIO_OWNED_DCS" {
						t.Error("General looked up owned DCS diagnostics")
					}
					return map[string]string{
						"KIKI_RIO_OWNED_DCS":  tc.marker,
						"RIO_CODEX_AUTH_PATH": tc.authPath,
						"CORE_WS_URL":         "ws" + strings.TrimPrefix(core.URL, "http"),
						"CORE_HTTP_URL":       core.URL,
						"KIKI_IPC_TOKEN":      "synthetic-core-token",
					}[key]
				}, voice.ServeOpenAI, voice.ServeGrok)
			}()
			conn, err := net.DialTimeout("tcp", launchAddress(t, ctx, output), time.Second)
			if err != nil {
				t.Fatal(err)
			}
			defer conn.Close()
			if deadline, ok := ctx.Deadline(); ok {
				conn.SetDeadline(deadline)
			}
			decoder := json.NewDecoder(conn)
			send := func(request string) {
				t.Helper()
				if _, err := fmt.Fprintln(conn, request); err != nil {
					t.Fatal(err)
				}
			}
			read := func(kind string, request float64) map[string]any {
				t.Helper()
				for {
					var message map[string]any
					if err := decoder.Decode(&message); err != nil {
						t.Fatal(err)
					}
					if message["type"] == kind && message["request_id"] == request {
						return message
					}
				}
			}
			send(`{"type":"hello","request_id":1,"version":3}`)
			if hello := read("hello_reply", 1); hello["result"] != "ok" {
				t.Fatalf("hello: %#v", hello)
			}
			send(`{"type":"media_ready","request_id":2,"ready":true}`)
			if media := read("reply", 2); media["result"] != "ok" {
				t.Fatalf("media: %#v", media)
			}
			send(`{"type":"start","request_id":3}`)
			reply := read("reply", 3)
			if reply["result"] != "not_ready" || reply["reason"] != tc.reason || reply["operation_id"] != nil {
				t.Fatalf("Start reply: %#v", reply)
			}
			cancel()
			select {
			case err := <-done:
				if err != nil {
					t.Fatal(err)
				}
			case <-time.After(time.Second):
				t.Fatal("synthetic DCS service did not retire")
			}
		})
	}
}

func TestManagedLaunchDoesNotReadOwnedDCSDiagnostics(t *testing.T) {
	if err := run(context.Background(), []string{"start", "-provider", "openai"}, nil, io.Discard, io.Discard,
		func(key string) string {
			if key == "KIKI_RIO_OWNED_DCS" {
				t.Error("managed launch read owned DCS diagnostics")
			}
			return "1"
		}, nil, nil, func(_ context.Context, config lifecycle.Config, command string, _ func(string)) error {
			if command != "start" || config.Provider != "openai" {
				t.Fatalf("managed launch: %v %s", config, command)
			}
			return nil
		}); err != nil {
		t.Fatal(err)
	}
}

func testCommandConfiguredDCSMode(t *testing.T, provider string) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	output := make(launchAnnouncement, 1)
	done := make(chan error, 1)
	go func() {
		done <- runTest(ctx, []string{"-provider", provider, "--connect-core"}, output, io.Discard, func(key string) string {
			return map[string]string{
				"RIO_CODEX_AUTH_PATH": "synthetic-auth-path",
				"CORE_WS_URL":         "ws://127.0.0.1:1",
				"CORE_HTTP_URL":       "http://127.0.0.1:2",
				"KIKI_IPC_TOKEN":      "synthetic-core-token",
			}[key]
		}, nil, nil)
	}()
	conn, err := net.DialTimeout("tcp", launchAddress(t, ctx, output), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if err := conn.SetDeadline(time.Now().Add(time.Second)); err != nil {
		t.Fatal(err)
	}
	if _, err := fmt.Fprintln(conn, `{"type":"hello","request_id":1,"version":3}`); err != nil {
		t.Fatal(err)
	}
	hello, err := bufio.NewReader(conn).ReadString('\n')
	if err != nil || !strings.Contains(hello, `"type":"hello_reply"`) || !strings.Contains(hello, `"mode":"dcs"`) {
		t.Fatalf("configured DCS hello: %q, %v", hello, err)
	}
	cancel()
	select {
	case err := <-done:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(time.Second):
		t.Fatal("configured DCS command did not retire")
	}
}

func TestManagedStartProviderSelection(t *testing.T) {
	lookup := func(string) string { t.Fatal("managed start looked up a credential"); return "" }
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
	if err := run(t.Context(), []string{"start", "-provider", "openai", "-listen", "127.0.0.1:0"}, strings.NewReader(""),
		io.Discard, io.Discard, lookup, nil, nil, launch); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		args []string
		want string
	}{
		{[]string{"start", "-provider", "grok"}, "managed Grok General requires a pairing profile"},
		{[]string{"start", "-provider", "openai", "-mode", "training"}, "managed Rio requires General mode without DCS"},
		{[]string{"_serve", "-provider", "openai", "--connect-core"}, "managed Rio requires General mode without DCS"},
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
	input, writer := io.Pipe()
	defer input.Close()
	defer writer.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Millisecond)
	defer cancel()
	if ok, err := readConfirmation(ctx, input); ok || !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("idle prompt result: %v, %v", ok, err)
	}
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

func TestCommandTrainingRequiresOpenAI(t *testing.T) {
	for _, args := range [][]string{{"-mode", "training"}, {"-mode", "unknown"}, {"-mode", "training", "-provider", "openai", "--connect-core"}} {
		if err := runTest(t.Context(), args, io.Discard, io.Discard, func(string) string { return "" }, nil, nil); err == nil {
			t.Fatalf("accepted %v", args)
		}
	}
}
