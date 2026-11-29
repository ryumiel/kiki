//go:build windows || (darwin && cgo)

package main

import (
	"bufio"
	"bytes"
	"context"
	"crypto/rand"
	"crypto/tls"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/lifecycle"
	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
)

const testPairingRole = "KIKI_TEST_PAIRING_ROLE"

// The same test executable runs the actual CLI entry point and the normal
// protected client. Only the process selector and test profile names are argv.
func TestPairingSubprocess(t *testing.T) {
	mode := os.Getenv(testPairingRole)
	if mode == "" {
		return
	}
	args := os.Args[3:]
	if mode == "rio" {
		os.Args = append([]string{os.Args[0]}, args...)
		main()
		os.Exit(0)
	}
	if len(args) != 1 || !pairing.ValidProfile(args[0]) {
		os.Exit(20)
	}
	profile, err := pairing.OpenProfile(args[0])
	if err != nil {
		os.Exit(21)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	switch mode {
	case "enroll":
		var invitation lifecycle.Invitation
		err = json.NewDecoder(io.LimitReader(os.Stdin, 1024)).Decode(&invitation)
		if err == nil {
			err = profile.Enroll(ctx, invitation.Address, invitation.Code, "Fixture device", "Fixture client")
		}
		if errors.Is(err, pairing.ErrInvalidCode) {
			os.Exit(22)
		}
		if err != nil {
			os.Exit(23)
		}
	case "connect":
		conn, err := profile.Connect(ctx)
		if errors.Is(err, pairing.ErrIdentityChanged) {
			os.Exit(24)
		}
		if err != nil {
			os.Exit(25)
		}
		defer conn.Close()
		_ = conn.SetDeadline(time.Now().Add(5 * time.Second))
		_, err = io.WriteString(conn, "{\"type\":\"hello\",\"request_id\":1,\"version\":3}\n")
		if err != nil {
			os.Exit(26)
		}
		var message struct{ Type string }
		line, err := bufio.NewReaderSize(conn, 4096).ReadSlice('\n')
		if err != nil || json.Unmarshal(line, &message) != nil || message.Type != "hello_reply" {
			os.Exit(27)
		}
	default:
		os.Exit(28)
	}
	os.Exit(0)
}

func TestProtectedPairingThroughCLI(t *testing.T) {
	executable, err := os.Executable()
	if err != nil {
		t.Fatal("test executable unavailable")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Second)
	defer cancel()
	command := func(mode string, args ...string) *exec.Cmd {
		cmd := exec.CommandContext(ctx, executable, append([]string{"-test.run=^TestPairingSubprocess$", "--"}, args...)...)
		cmd.Env = append(os.Environ(), testPairingRole+"="+mode)
		cmd.Stderr = io.Discard
		return cmd
	}
	if _, err := command("rio", "status").Output(); err == nil {
		t.Skip("the current OS user already has a managed Rio instance")
	}
	var nonce [7]byte
	if _, err := rand.Read(nonce[:]); err != nil {
		t.Fatal("test profile entropy unavailable")
	}
	prefix := "fixture-" + hex.EncodeToString(nonce[:])
	hostA, hostB, clientA, clientB := prefix+"-a", prefix+"-b", prefix+"-c", prefix+"-d"
	t.Cleanup(func() { removeFixtureProfiles(t, []string{hostA, hostB, clientA, clientB}) })

	var process *exec.Cmd
	start := func(name, address string) lifecycle.Status {
		t.Helper()
		process = command("rio", "-pairing-profile", name, "-listen", address)
		process.Stdout = io.Discard
		if err := process.Start(); err != nil {
			t.Fatal("start test Rio failed")
		}
		child := process
		t.Cleanup(func() {
			if child.ProcessState == nil {
				_ = child.Process.Kill()
				_ = child.Wait()
			}
		})
		deadline := time.Now().Add(10 * time.Second)
		for time.Now().Before(deadline) {
			body, err := command("rio", "status").Output()
			var status lifecycle.Status
			if err == nil && json.Unmarshal(body, &status) == nil && status.State == "ready" {
				if status.PairingProfile != name {
					t.Fatal("unexpected Rio instance")
				}
				return status
			}
			time.Sleep(25 * time.Millisecond)
		}
		t.Fatal("protected Rio never published readiness")
		return lifecycle.Status{}
	}
	stop := func(expected lifecycle.Status) {
		t.Helper()
		deadline := time.Now().Add(3 * time.Second)
		for time.Now().Before(deadline) {
			raw, err := command("rio", "status").Output()
			var status lifecycle.Status
			if err == nil && json.Unmarshal(raw, &status) == nil && status.Clients != nil && len(*status.Clients) == 0 {
				break
			}
			time.Sleep(25 * time.Millisecond)
		}
		if err := lifecycle.Stop(ctx, func(_ context.Context, actual lifecycle.Status) (bool, error) {
			if actual.Instance != expected.Instance || actual.PairingProfile != expected.PairingProfile {
				return false, errors.New("refusing to stop an unexpected Rio")
			}
			return true, nil
		}); err != nil {
			t.Fatalf("test Rio Stop failed: %v", err)
		}
		if err := process.Wait(); err != nil {
			t.Fatalf("test Rio process did not retire cleanly: %v", err)
		}
	}
	checkClient := func(mode, name string, input []byte, want int) {
		t.Helper()
		cmd := command(mode, name)
		cmd.Stdin = bytes.NewReader(input)
		err := cmd.Run()
		code := 0
		if err != nil {
			var result *exec.ExitError
			if !errors.As(err, &result) {
				t.Fatal("test client subprocess did not run")
			}
			code = result.ExitCode()
		}
		if code != want {
			t.Fatalf("test client %s yielded status %d, want %d", mode, code, want)
		}
	}

	original := start(hostA, "127.0.0.1:0")
	invite, err := command("rio", "pair-code").Output()
	if err != nil {
		t.Fatal("same-user issue-code CLI failed")
	}
	defer clear(invite)
	checkClient("enroll", clientA, invite, 0)
	checkClient("enroll", clientB, invite, 22)
	checkClient("connect", clientA, nil, 0)
	stop(original)

	restarted := start(hostA, original.Address)
	if restarted.Instance == original.Instance || restarted.Address != original.Address {
		t.Fatal("expected a fresh Rio process at the saved address")
	}
	checkClient("connect", clientA, nil, 0)
	stop(restarted)

	replacement := start(hostB, original.Address)
	if replacement.Instance == restarted.Instance || replacement.Address != original.Address {
		t.Fatal("expected a replacement Rio at the saved address")
	}
	checkClient("connect", clientA, nil, 24)
	stop(replacement)

	assertNoPairingBytes(t, original.Address, func() { checkClient("connect", clientA, nil, 24) })
	restored := start(hostA, original.Address)
	checkClient("connect", clientA, nil, 0)
	stop(restored)
}

// Real Rio above covers a different persisted identity. This peer observes
// application reads directly, so the client's typed error cannot mask a send.
func assertNoPairingBytes(t *testing.T, address string, connect func()) {
	t.Helper()
	certificate := httptest.NewTLSServer(nil)
	serverTLS := &tls.Config{
		Certificates: certificate.TLS.Certificates,
		MinVersion:   tls.VersionTLS13, MaxVersion: tls.VersionTLS13,
		NextProtos: []string{"kiki-rio-pair/1"}, SessionTicketsDisabled: true,
	}
	certificate.Close()
	listener, err := net.Listen("tcp", address)
	if err != nil {
		t.Fatal("cannot bind pairing byte observer")
	}
	defer listener.Close()
	result := make(chan bool, 1)
	go func() {
		raw, err := listener.Accept()
		if err != nil {
			result <- false
			return
		}
		defer raw.Close()
		if raw.SetDeadline(time.Now().Add(6*time.Second)) != nil {
			result <- false
			return
		}
		server := tls.Server(raw, serverTLS)
		var sample [1]byte
		n, err := server.Read(sample[:])
		var timeout net.Error
		result <- n == 0 && err != nil && !(errors.As(err, &timeout) && timeout.Timeout())
	}()
	connect()
	select {
	case clean := <-result:
		if !clean {
			t.Fatal("substitute endpoint did not reject without application bytes")
		}
	case <-time.After(7 * time.Second):
		t.Fatal("substitute endpoint observed no connection")
	}
}

func removeFixtureProfiles(t *testing.T, names []string) {
	t.Helper()
	home, err := os.UserHomeDir()
	if err != nil {
		t.Error("cannot locate test profile cleanup root")
		return
	}
	root := filepath.Join(home, "Library", "KikiRioPairing")
	if runtime.GOOS == "windows" {
		root = filepath.Join(os.Getenv("LOCALAPPDATA"), "KikiRioPairing")
	}
	if !filepath.IsAbs(root) {
		t.Error("test cleanup root is unavailable")
		return
	}
	for _, name := range names {
		if !strings.HasPrefix(name, "fixture-") || !pairing.ValidProfile(name) {
			t.Error("invalid test cleanup selector")
			continue
		}
		for _, file := range []string{"pairing.db", "host.dpapi", "client.dpapi"} {
			if err := os.Remove(filepath.Join(root, name, file)); err != nil && !errors.Is(err, os.ErrNotExist) {
				t.Error("test profile file cleanup failed")
			}
		}
		if err := os.Remove(filepath.Join(root, name)); err != nil && !errors.Is(err, os.ErrNotExist) {
			t.Error("test profile directory cleanup failed")
		}
		if runtime.GOOS == "darwin" {
			keychain := filepath.Join(home, "Library", "Keychains", "login.keychain-db")
			for _, role := range []string{"host", "client"} {
				if !removeFixtureKeychainItem(keychain, role+"."+name) {
					t.Error("test Keychain item cleanup could not be verified")
				}
			}
		}
	}
}

func removeFixtureKeychainItem(keychain, account string) bool {
	ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
	defer cancel()
	security := func(action string) (bool, bool) {
		// Never request password data. Only profile-specific metadata is queried.
		cmd := exec.CommandContext(ctx, "/usr/bin/security", action+"-generic-password",
			"-s", "org.kiki.rio.pairing.v1", "-a", account, keychain)
		cmd.Env = append(os.Environ(), "LC_ALL=C")
		var stderr bytes.Buffer
		cmd.Stderr = &stderr
		err := cmd.Run()
		return err == nil, ctx.Err() == nil && strings.Contains(stderr.String(), "The specified item could not be found in the keychain")
	}
	found, absent := security("find")
	if !found {
		return absent
	}
	if deleted, _ := security("delete"); !deleted {
		return false
	}
	_, absent = security("find")
	return absent
}
