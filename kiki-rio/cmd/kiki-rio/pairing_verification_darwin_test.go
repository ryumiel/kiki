//go:build cgo && rio_pairing_verification

package main

import (
	"bufio"
	"bytes"
	"context"
	"debug/buildinfo"
	"debug/macho"
	"encoding/json"
	"errors"
	"io"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/lifecycle"
	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
	"golang.org/x/sys/unix"
)

const (
	pairingRunRoot = "KIKI_RIO_VERIFY_PAIRING_DIR"
	controlRunRoot = "KIKI_RIO_VERIFY_CONTROL_DIR"
	goClientWorker = "KIKI_RIO_VERIFY_GO_CLIENT"
)

type pairingRequest struct {
	Role         string `json:"role"`
	Installation string `json:"installation"`
	Address      string `json:"address"`
	Action       string `json:"action"`
	Code         string `json:"code,omitempty"`
}

func TestMacOSPairingGoClientWorker(t *testing.T) {
	if os.Getenv(goClientWorker) != "1" {
		t.Skip("fixture subprocess only")
	}
	var request pairingRequest
	if err := json.NewDecoder(io.LimitReader(os.Stdin, 4096)).Decode(&request); err != nil {
		t.Fatal("invalid worker request")
	}
	address, err := net.ResolveTCPAddr("tcp4", request.Address)
	if err != nil || !address.IP.IsLoopback() || request.Installation != "client" {
		t.Fatal("the worker requires a loopback fixture")
	}
	profile, err := pairing.OpenProfile(request.Installation)
	if request.Action == "reject-store" {
		if !errors.Is(err, pairing.ErrInvalidProfile) {
			t.Fatal("expected private store rejection")
		}
		return
	}
	if err != nil {
		t.Fatal("open isolated Go client profile")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	if request.Action == "enroll" {
		if profile.Enroll(ctx, request.Address, request.Code, "Fixture Go client", "Go client") != nil {
			t.Fatal("enroll Go fixture")
		}
		return
	}
	if request.Action == "empty" {
		if _, err := profile.Connect(ctx); !errors.Is(err, pairing.ErrInvalidProfile) {
			t.Fatal("new run already has Go client credentials")
		}
		return
	}
	if request.Action != "reconnect" || request.Code != "" {
		t.Fatal("expected saved-credential reconnect")
	}
	conn, err := profile.Connect(ctx)
	if err != nil {
		t.Fatal("connect Go client using saved credential")
	}
	defer conn.Close()
	if conn.SetDeadline(time.Now().Add(5*time.Second)) != nil {
		t.Fatal("set Go client read deadline")
	}
	_, err = io.WriteString(conn, "{\"type\":\"hello\",\"request_id\":1,\"version\":3}\n")
	if err != nil {
		t.Fatal("send Go client hello")
	}
	line, err := bufio.NewReaderSize(conn, 4096).ReadSlice('\n')
	var reply struct{ Type string }
	if err != nil || json.Unmarshal(line, &reply) != nil || reply.Type != "hello_reply" {
		t.Fatal("receive Go client hello reply")
	}
}

type pairingFixture struct {
	address string
	issue   func() string
	list    func() []pairing.Installation
	revoke  func(string)
	stop    func()
}

func newPairingRun(t *testing.T) string {
	t.Helper()
	root, err := os.MkdirTemp("/private/tmp", "kiki-pair-")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if err := os.RemoveAll(root); err != nil {
			t.Error("remove private run directory:", err)
		}
	})
	for _, folder := range []string{"desktop-first", "desktop-second", "desktop-device-identity"} {
		if err := os.Mkdir(filepath.Join(root, folder), 0700); err != nil {
			t.Fatal(err)
		}
	}
	return root
}

func startLoopbackPairingFixture(t *testing.T, root, address string) pairingFixture {
	t.Helper()
	t.Setenv(pairingRunRoot, root)
	profile, err := pairing.OpenProfile("host")
	if err != nil {
		t.Fatal(err)
	}
	host, err := pairing.OpenHost(profile)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = host.Close() })
	raw, err := net.Listen("tcp4", address)
	if err != nil {
		t.Fatal(err)
	}
	listener := host.Protect(raw, func(admit func() string) string { return admit() })
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- voice.Serve(ctx, listener, voice.DeterministicReply) }()
	stopped := false
	stop := func() {
		if stopped {
			return
		}
		stopped = true
		cancel()
		_ = listener.Close()
		select {
		case err := <-done:
			if err != nil {
				t.Error("isolated Rio fixture exit:", err)
			}
		case <-time.After(5 * time.Second):
			t.Error("isolated Rio fixture did not stop")
		}
		if err := host.Close(); err != nil {
			t.Error("close isolated host profile:", err)
		}
	}
	t.Cleanup(stop)
	return pairingFixture{
		address: raw.Addr().String(),
		issue: func() string {
			code, err := host.IssueCode()
			if err != nil {
				t.Fatal("issue isolated invitation")
			}
			return code
		},
		list: func() []pairing.Installation {
			values, err := host.Installations()
			if err != nil {
				t.Fatal("read isolated registration list")
			}
			return values
		},
		revoke: func(id string) {
			if _, err := host.Revoke(id); err != nil {
				t.Fatal("revoke isolated registration")
			}
		},
		stop: stop,
	}
}

// Observe the private socket's peer identity without sending a control request.
func socketBelongsToProcess(socket string, pid int) bool {
	info, err := os.Lstat(socket)
	if err != nil || info.Mode()&os.ModeSocket == 0 {
		return false
	}
	conn, err := net.DialTimeout("unix", socket, 200*time.Millisecond)
	if err != nil {
		return false
	}
	defer conn.Close()
	raw, err := conn.(*net.UnixConn).SyscallConn()
	if err != nil {
		return false
	}
	var peer int
	var peerErr error
	err = raw.Control(func(fd uintptr) {
		peer, peerErr = unix.GetsockoptInt(int(fd), unix.SOL_LOCAL, unix.LOCAL_PEERPID)
	})
	return err == nil && peerErr == nil && peer == pid
}

func startManagedPairingFixture(t *testing.T, executable, root, address string) pairingFixture {
	t.Helper()
	env := append(os.Environ(), pairingRunRoot+"="+root, controlRunRoot+"="+root)
	ctx, cancel := context.WithTimeout(context.Background(), 70*time.Second)
	t.Cleanup(cancel)
	command := func(args ...string) *exec.Cmd {
		cmd := exec.CommandContext(ctx, executable, args...)
		cmd.Env = env
		return cmd
	}
	process := command("-pairing-profile", "host", "-provider", "deterministic", "-listen", address)
	if err := process.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if process.ProcessState == nil {
			_ = process.Process.Kill()
			_ = process.Wait()
		}
	})
	socket := filepath.Join(root, "control.sock")
	ownedSocket := func() bool { return socketBelongsToProcess(socket, process.Process.Pid) }
	var ready lifecycle.Status
	deadline := time.Now().Add(8 * time.Second)
	for time.Now().Before(deadline) {
		if !ownedSocket() {
			time.Sleep(25 * time.Millisecond)
			continue
		}
		body, err := command("status").Output()
		if err == nil && json.Unmarshal(body, &ready) == nil && ready.State == "ready" {
			break
		}
		time.Sleep(25 * time.Millisecond)
	}
	if ready.State != "ready" || ready.PairingProfile != "host" || ready.Address == "" {
		t.Fatal("private management endpoint never reported the fixture ready")
	}
	control := func(action string, reply any, args ...string) {
		t.Helper()
		if !ownedSocket() {
			t.Fatal("private management socket lost its fixture owner")
		}
		data, err := command(append([]string{action}, args...)...).Output()
		defer clear(data)
		if err != nil || json.Unmarshal(data, reply) != nil {
			t.Fatalf("fixture management command %s failed", action)
		}
	}
	return pairingFixture{
		address: ready.Address,
		issue: func() string {
			var invitation lifecycle.Invitation
			control("pair-code", &invitation)
			if invitation.Address != ready.Address || invitation.Code == "" {
				t.Fatal("unexpected managed invitation")
			}
			return invitation.Code
		},
		list: func() []pairing.Installation {
			var reply lifecycle.PairingList
			control("pair-list", &reply)
			if reply.Result != "listed" || reply.Installations == nil {
				t.Fatal("unexpected managed list")
			}
			return *reply.Installations
		},
		revoke: func(id string) {
			var reply lifecycle.PairingRevocation
			control("pair-revoke", &reply, id)
			if reply.Result != "revoked" || reply.ID != id {
				t.Fatal("unexpected managed revocation")
			}
		},
		stop: func() {
			if !ownedSocket() {
				t.Fatal("refuse to stop an unverified fixture socket")
			}
			stop := command("stop")
			stop.Stdin = strings.NewReader("y\n")
			if err := stop.Run(); err != nil {
				t.Fatal("stop fixture over private management endpoint:", err)
			}
			if err := process.Wait(); err != nil {
				t.Fatal("managed fixture exit:", err)
			}
		},
	}
}

var errVerificationControlBackend = errors.New("managed fixture lacks the compiled #960 control backend")

// Requested tags can appear in build metadata even when the source has no
// implementation for them. Verify the linked backend before any launch.
func checkVerificationRio(path string) error {
	if !filepath.IsAbs(path) {
		return errors.New("expected an absolute path to a verification Rio executable")
	}
	info, err := buildinfo.ReadFile(path)
	if err != nil || info.Path != "github.com/ryumiel/kiki/kiki-rio/cmd/kiki-rio" {
		return errors.New("expected a verification Rio executable")
	}
	for _, setting := range info.Settings {
		if setting.Key != "-tags" {
			continue
		}
		tags := strings.FieldsFunc(setting.Value, func(r rune) bool { return r == ',' || r == ' ' })
		if slices.Contains(tags, "rio_pairing_verification") && slices.Contains(tags, "rio_control_verification") {
			return checkVerificationControlBackend(path)
		}
	}
	return errors.New("managed fixture requires both Rio verification build tags")
}

func checkVerificationControlBackend(path string) error {
	image, err := macho.Open(path)
	if err != nil {
		return err
	}
	defer image.Close()
	const symbol = "github.com/ryumiel/kiki/kiki-rio/internal/lifecycle.verificationNative"
	if image.Symtab != nil && slices.ContainsFunc(image.Symtab.Syms, func(entry macho.Symbol) bool {
		return entry.Name == symbol && entry.Sect != 0
	}) {
		return nil
	}
	return errVerificationControlBackend
}

func checkTagOnlyBuild(t *testing.T) {
	t.Helper()
	root := t.TempDir()
	source := filepath.Join(root, "cmd", "kiki-rio")
	if err := os.MkdirAll(source, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(root, "go.mod"), []byte("module github.com/ryumiel/kiki/kiki-rio\n"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(source, "main.go"), []byte("package main\nfunc main() { panic(\"fixture must not run\") }\n"), 0600); err != nil {
		t.Fatal(err)
	}
	fake := filepath.Join(root, "tag-only")
	ctx, cancel := context.WithTimeout(t.Context(), 20*time.Second)
	defer cancel()
	build := exec.CommandContext(ctx, "go", "build", "-tags=rio_control_verification,rio_pairing_verification", "-o", fake, "./cmd/kiki-rio")
	build.Dir = root
	build.Env = append(os.Environ(), "GOWORK=off")
	if out, err := build.CombinedOutput(); err != nil {
		t.Fatalf("build tag-only fixture: %v\n%s", err, out)
	}
	if err := checkVerificationRio(fake); !errors.Is(err, errVerificationControlBackend) {
		t.Fatalf("expected backend rejection for a matching package and tags, got %v", err)
	}
}

// A storage error alone could also come from a failed native fallback. Check
// the actual process images before running either client or the managed host.
func requireNoLoginKeychain(t *testing.T, executable string) {
	t.Helper()
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	symbols, err := exec.CommandContext(ctx, "/usr/bin/nm", "-u", executable).Output()
	if err != nil {
		t.Fatal("cannot inspect verification executable imports:", err)
	}
	if bytes.Contains(symbols, []byte("_SecKeychain")) {
		t.Fatal("verification executable links the login Keychain API")
	}
}

func TestMacOSPairingVerification(t *testing.T) {
	worker := os.Getenv("KIKI_RIO_VERIFY_DESKTOP_TEST")
	if !filepath.IsAbs(worker) {
		t.Fatal("set KIKI_RIO_VERIFY_DESKTOP_TEST to the absolute Desktop test executable")
	}
	goTest, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	requireNoLoginKeychain(t, goTest)
	requireNoLoginKeychain(t, worker)
	start := startLoopbackPairingFixture
	if rio := os.Getenv("KIKI_RIO_VERIFY_MANAGED_PRODUCT"); rio != "" {
		if err := checkVerificationRio(rio); err != nil {
			t.Fatal(err)
		}
		requireNoLoginKeychain(t, rio)
		start = func(t *testing.T, root, address string) pairingFixture {
			return startManagedPairingFixture(t, rio, root, address)
		}
	}

	if !t.Run("reject_tag_only_managed_binary", checkTagOnlyBuild) {
		return
	}
	rootA, rootB := newPairingRun(t), newPairingRun(t)
	rejectProbe := filepath.Join(rootB, "reject-probe")
	if err := os.Mkdir(rejectProbe, 0700); err != nil {
		t.Fatal(err)
	}

	run := func(root string, request pairingRequest) {
		t.Helper()
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		defer cancel()
		var cmd *exec.Cmd
		if request.Role == "go" {
			cmd = exec.CommandContext(ctx, goTest, "-test.run=^TestMacOSPairingGoClientWorker$")
		} else {
			cmd = exec.CommandContext(ctx, worker, "--exact", "desktop_rio_profile::macos_verification::pairing_worker", "--ignored")
			if request.Action == "reject-store" {
				cmd.Dir = rejectProbe
			}
		}
		cmd.Env = append(os.Environ(), pairingRunRoot+"="+root, goClientWorker+"=1")
		input, err := json.Marshal(request)
		if err != nil {
			t.Fatal("encode client fixture request")
		}
		defer clear(input)
		cmd.Stdin = io.MultiReader(bytes.NewReader(input), strings.NewReader("\n"))
		out, err := cmd.CombinedOutput()
		if err != nil || !bytes.Contains(out, []byte("1 passed")) && request.Role != "go" {
			t.Fatalf("%s %s worker failed: %v\n%s", request.Role, request.Action, err, out)
		}
	}

	clients := []pairingRequest{
		{Role: "go", Installation: "client"},
		{Role: "frontend", Installation: "desktop-first"},
		{Role: "integration", Installation: "desktop-first"},
		{Role: "frontend", Installation: "desktop-second"},
	}
	runClients := func(root string, fixture pairingFixture, action string) {
		t.Helper()
		for _, client := range clients {
			client.Action, client.Address = action, fixture.address
			if action == "enroll" {
				client.Code = fixture.issue()
			}
			run(root, client)
		}
	}

	a := start(t, rootA, "127.0.0.1:0")
	b := start(t, rootB, "127.0.0.1:0")
	runClients(rootA, a, "enroll")
	if len(b.list()) != 0 {
		t.Fatal("independent Rio unexpectedly has registrations")
	}
	for _, installation := range []string{"desktop-first", "desktop-second"} {
		// Reuse the account marker across runs so Desktop looks up an identical key.
		name := filepath.Join(installation, "rio-installation-id")
		marker, err := os.ReadFile(filepath.Join(rootA, name))
		if err != nil || os.WriteFile(filepath.Join(rootB, name), marker, 0600) != nil {
			t.Fatal("reuse synthetic Desktop installation marker")
		}
	}
	runClients(rootB, b, "empty")
	runClients(rootB, b, "enroll")
	if len(a.list()) != len(clients) || len(b.list()) != len(clients) {
		t.Fatal("roles and installations did not register independently")
	}
	runClients(rootA, a, "reconnect")
	runClients(rootB, b, "reconnect")

	// Restart the Rio fixture too and verify reload against the same pinned host.
	b.stop()
	b = start(t, rootB, b.address)
	runClients(rootB, b, "reconnect")

	for _, value := range a.list() {
		if value.App != "Kiki Frontend" || value.Device != "desktop-first" {
			continue
		}
		a.revoke(value.ID)
		run(rootA, pairingRequest{Role: "frontend", Installation: "desktop-first", Address: a.address, Action: "revoked"})
		run(rootA, pairingRequest{Role: "integration", Installation: "desktop-first", Address: a.address, Action: "reconnect"})
		run(rootA, pairingRequest{Role: "frontend", Installation: "desktop-second", Address: a.address, Action: "reconnect"})
		break
	}
	if len(a.list()) != len(clients)-1 {
		t.Fatal("selective revocation did not distinguish both roles and installations")
	}
	a.stop()
	if err := os.RemoveAll(rootA); err != nil {
		t.Fatal("clean up ended run:", err)
	}
	if _, err := os.Lstat(rootA); !errors.Is(err, os.ErrNotExist) {
		t.Fatal("ended run still exists")
	}
	runClients(rootB, b, "reconnect")
	b.stop()

	invalid, err := os.MkdirTemp("/private/tmp", "kiki-invalid-pair-")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if err := os.Remove(invalid); err != nil {
			t.Error("remove invalid store fixture:", err)
		}
	})
	if err := os.Chmod(invalid, 0755); err != nil {
		t.Fatal(err)
	}
	for _, badRoot := range []string{"", rootA, invalid} {
		for _, client := range clients {
			client.Action, client.Address = "reject-store", b.address
			run(badRoot, client)
		}
	}
	if contents, err := os.ReadDir(invalid); err != nil || len(contents) != 0 {
		t.Fatal("rejected store was modified")
	}
}
