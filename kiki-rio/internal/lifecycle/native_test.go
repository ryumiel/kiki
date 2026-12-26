//go:build windows || (darwin && cgo)

package lifecycle

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"github.com/ryumiel/kiki/kiki-rio/internal/voicetest"
	"io"
	"net"
	"net/netip"
	"os"
	"os/exec"
	"runtime"
	"strings"
	"sync"
	"testing"
	"time"
)

const childNamespace = "KIKI_RIO_TEST_CHILD_NAMESPACE"
const childListen = "KIKI_RIO_TEST_CHILD_LISTEN"
const childPairingProfile = "KIKI_RIO_TEST_CHILD_PAIRING_PROFILE"

func TestNativeServiceChild(t *testing.T) {
	runServiceFixture(t, false)
}

func runServiceFixture(t *testing.T, contained bool) {
	name := os.Getenv(childNamespace)
	if name == "" {
		return
	}
	n, err := newNative()
	if err != nil {
		t.Fatal(err)
	}
	n.name = name
	// The restarted fixture has LAN disabled and must never publish via the OS.
	n.setLANDiscovery = func(address netip.AddrPort) {
		if address.IsValid() {
			t.Errorf("unexpected child LAN advertisement: %v", address)
		}
	}
	ctx, cancel := context.WithTimeout(context.Background(), 25*time.Second)
	defer cancel()
	listen := os.Getenv(childListen)
	if listen == "" {
		listen = "127.0.0.1:0"
	}
	config := Config{Listen: listen, Provider: "deterministic", PairingProfile: os.Getenv(childPairingProfile)}
	if contained {
		if err := config.normalizeListen(); err != nil {
			t.Fatal(err)
		}
		err = serve(ctx, n, config, func(string) {})
	} else {
		err = run(ctx, n, config, false, true, nil, func(string) {})
	}
	if err != nil {
		t.Fatal(err)
	}
	if os.Getenv("KIKI_RIO_TEST_ABNORMAL_EXIT") == "1" {
		os.Exit(9)
	}
}

func isolatedNative(t *testing.T) native {
	t.Helper()
	n, err := newNative()
	if err != nil {
		t.Fatal(err)
	}
	if runtime.GOOS == "windows" {
		n.name += fmt.Sprintf("-test-%d-%d", os.Getpid(), time.Now().UnixNano())
	} else {
		dir, err := os.MkdirTemp(n.name, "test-")
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { os.RemoveAll(dir) })
		n.name = dir
	}
	return n
}

func assertStops(t *testing.T, ctx context.Context, n native, id string) {
	t.Helper()
	if err := stop(ctx, n, func(_ context.Context, s Status) (bool, error) {
		if s.Instance != id {
			return false, errors.New("refusing to stop an unexpected instance")
		}
		return true, nil
	}); err != nil {
		t.Fatal(err)
	}
}

func spawnNativeTestChild(n native, executable string) func(Config) (<-chan error, error) {
	return func(Config) (<-chan error, error) {
		return launchServiceFixture(n, executable)
	}
}

func TestNativeStartReuseAndStop(t *testing.T) {
	n := isolatedNative(t)
	t.Setenv(childNamespace, n.name)
	executable, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 22*time.Second)
	defer cancel()
	listen := "127.0.0.1:" + strings.Repeat("0", 260)
	t.Setenv(childListen, "127.0.0.1:00")
	config := Config{Listen: listen, Provider: "deterministic", ListenExplicit: true}
	shortConfig := config
	shortConfig.Listen = "127.0.0.1:00"
	spawn := spawnNativeTestChild(n, executable)
	type result struct {
		address string
		err     error
	}
	gate := make(chan struct{})
	results := make(chan result, 2)
	for _, request := range []Config{config, shortConfig} {
		go func() {
			<-gate
			var got result
			got.err = run(ctx, n, request, true, false, spawn, func(address string) { got.address = address })
			results <- got
		}()
	}
	close(gate)
	a, b := <-results, <-results
	status, err := inspect(ctx, n)
	if err == nil && status.State == "ready" {
		defer func() {
			stop(ctx, n, func(_ context.Context, s Status) (bool, error) { return s.Instance == status.Instance, nil })
		}()
	}
	if a.err != nil || b.err != nil || a.address == "" || a.address != b.address || err != nil ||
		status.Address != a.address || status.Listen != "127.0.0.1:0" {
		t.Fatalf("concurrent launches returned %#v, %#v; status %#v, %v", a, b, status, err)
	}
	previewErr := errors.New("failed to present Stop preview")
	if err := stop(ctx, n, func(context.Context, Status) (bool, error) {
		return false, previewErr
	}); !errors.Is(err, previewErr) {
		t.Fatalf("Stop after failed preview returned %v", err)
	}
	if current, err := inspect(ctx, n); err != nil || current.Instance != status.Instance || current.State != "ready" {
		t.Fatalf("failed preview changed service: %#v, %v", current, err)
	}
	conflict := config
	conflict.Listen = "127.0.0.1:1"
	conflict.ListenExplicit = true
	if err := run(ctx, n, conflict, true, false, nil, func(string) {}); err == nil {
		t.Fatal("conflicting launch reused Rio")
	}

	var voice net.Conn
	err = stop(ctx, n, func(_ context.Context, s Status) (bool, error) {
		if s.Clients == nil || len(*s.Clients) != 0 {
			return false, errors.New("expected complete empty roster")
		}
		var err error
		voice, err = (&net.Dialer{}).DialContext(ctx, "tcp", s.Address)
		if err != nil {
			return false, err
		}
		voice.SetDeadline(controlDeadline(ctx, messageTimeout))
		peer := voicetest.Upgrade(t, voice)
		if err := peer.Encode(map[string]any{"type": "hello", "request_id": 1, "version": 4}); err != nil {
			return false, err
		}
		raw, err := peer.Message()
		reply := string(raw)
		if err != nil || !strings.Contains(reply, "hello_reply") {
			return false, fmt.Errorf("voice hello was not admitted: %q %v", reply, err)
		}
		return true, nil
	})
	if voice != nil {
		defer voice.Close()
	}
	if err == nil || !strings.Contains(err.Error(), "unconfirmed") {
		t.Fatalf("stale Stop must be unconfirmed, got %v", err)
	}
	current, err := inspect(ctx, n)
	if err != nil || current.Instance != status.Instance || current.Clients == nil ||
		len(*current.Clients) != 1 || current.Revision == status.Revision {
		t.Fatalf("stale Stop changed service or lost membership: %#v, %v", current, err)
	}
	voice.Close()
	current, err = awaitRoster(ctx, n, status.Instance, 0)
	if err != nil {
		t.Fatal(err)
	}

	// Replace the instance while the first connection is awaiting confirmation.
	err = stop(ctx, n, func(_ context.Context, s Status) (bool, error) {
		assertStops(t, ctx, n, s.Instance)
		if err := run(ctx, n, config, true, false, spawn, func(string) {}); err != nil {
			t.Fatal(err)
		}
		return true, nil
	})
	if err == nil || !strings.Contains(err.Error(), "unconfirmed") {
		t.Fatalf("replacement must invalidate Stop, got %v", err)
	}
	successor, err := inspect(ctx, n)
	if err != nil || successor.Instance == current.Instance || successor.State != "ready" {
		t.Fatalf("replacement did not remain ready: %#v, %v", successor, err)
	}
	assertStops(t, ctx, n, successor.Instance)
	if _, err := inspect(ctx, n); !errors.Is(err, errAbsent) {
		t.Fatalf("namespace did not retire: %v", err)
	}
}

func TestNativeCanceledStartDoesNotSpawn(t *testing.T) {
	n := isolatedNative(t)
	ctx, cancel := context.WithCancel(t.Context())
	cancel()
	config := Config{Listen: "127.0.0.1:0", Provider: "deterministic"}
	err := run(ctx, n, config, true, false, func(Config) (<-chan error, error) {
		t.Fatal("canceled Start attempted to spawn Rio")
		return nil, nil
	}, func(string) { t.Fatal("canceled Start reported readiness") })
	if !errors.Is(err, context.Canceled) {
		t.Fatalf("canceled Start returned %v", err)
	}
	if _, err := inspect(t.Context(), n); !errors.Is(err, errAbsent) {
		t.Fatalf("canceled Start left a management endpoint: %v", err)
	}
}

func TestNativeHostCommandChild(t *testing.T) {
	action := os.Getenv("KIKI_RIO_TEST_HOST_ACTION")
	if action == "" {
		return
	}
	n, err := newNative()
	if err != nil {
		t.Fatal(err)
	}
	n.name = os.Getenv(childNamespace)
	if n.name == "" {
		t.Fatal("missing isolated service namespace")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	if action == "start" {
		executable, err := os.Executable()
		if err != nil {
			t.Fatal(err)
		}
		config := Config{Listen: "127.0.0.1:0", Provider: "deterministic"}
		if err := run(ctx, n, config, true, false, spawnNativeTestChild(n, executable), func(string) {}); err != nil {
			t.Fatal(err)
		}
		return
	}
	err = stop(ctx, n, func(context.Context, Status) (bool, error) { return true, nil })
	switch action {
	case "stop":
		if err != nil {
			t.Fatal(err)
		}
	case "stop-abnormal":
		if err == nil || !strings.Contains(err.Error(), "original process exited unsuccessfully") {
			t.Fatalf("receipt followed by an abnormal exit was not distinguished: %v", err)
		}
	default:
		t.Fatalf("unexpected host fixture action %q", action)
	}
}

func TestNativeStopFromSeparateProcess(t *testing.T) {
	executable, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	for _, action := range []string{"stop", "stop-abnormal"} {
		t.Run(action, func(t *testing.T) {
			n := isolatedNative(t)
			t.Setenv(childNamespace, n.name)
			exitMode := "0"
			if action == "stop-abnormal" {
				exitMode = "1"
			}
			t.Setenv("KIKI_RIO_TEST_ABNORMAL_EXIT", exitMode)
			ctx, cancel := context.WithTimeout(context.Background(), 22*time.Second)
			defer cancel()
			invoke := func(command string) {
				t.Helper()
				cmd := exec.CommandContext(ctx, executable, "-test.run=^TestNativeHostCommandChild$")
				cmd.Env = append(os.Environ(), "KIKI_RIO_TEST_HOST_ACTION="+command)
				if output, err := cmd.CombinedOutput(); err != nil {
					t.Fatalf("%s invocation: %v\n%s", command, err, output)
				}
			}
			invoke("start")
			if _, err := inspect(ctx, n); err != nil {
				t.Fatalf("service did not survive its launcher: %v", err)
			}
			invoke(action)
			if _, err := inspect(ctx, n); !errors.Is(err, errAbsent) {
				t.Fatalf("original process did not retire: %v", err)
			}
		})
	}
}

type observedReceiptListener struct {
	localListener
	retired <-chan struct{}
}

func (l observedReceiptListener) Accept() (stream, error) {
	c, err := l.localListener.Accept()
	if err != nil {
		return nil, err
	}
	return &observedReceiptStream{stream: c, retired: l.retired}, nil
}

type observedReceiptStream struct {
	stream
	retired <-chan struct{}
}

func (c *observedReceiptStream) Write(frame []byte) (int, error) {
	if strings.Contains(string(frame), `"type":"retired"`) {
		select {
		case <-c.retired:
		default:
			return 0, errors.New("Stop receipt preceded voice transport retirement")
		}
	}
	return c.stream.Write(frame)
}

type heldVoiceCloseListener struct {
	net.Listener
	retired chan<- struct{}
	closing chan<- struct{}
	release <-chan struct{}
}

func (l heldVoiceCloseListener) Accept() (net.Conn, error) {
	conn, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	return &heldVoiceCloseConn{Conn: conn, retired: l.retired, closing: l.closing, release: l.release}, nil
}

type heldVoiceCloseConn struct {
	net.Conn
	retired chan<- struct{}
	closing chan<- struct{}
	release <-chan struct{}
	once    sync.Once
	err     error
}

func (c *heldVoiceCloseConn) Close() error {
	c.once.Do(func() {
		close(c.closing)
		<-c.release
		c.err = c.Conn.Close()
		close(c.retired)
	})
	return c.err
}

func TestNativeStopReceiptWaitsForActiveVoiceRetirement(t *testing.T) {
	n := isolatedNative(t)
	ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
	release := make(chan struct{})
	var released sync.Once
	releaseClose := func() { released.Do(func() { close(release) }) }
	retiredVoice := make(chan struct{})
	closing := make(chan struct{})
	ready := make(chan string, 1)
	done := make(chan error, 1)
	go func() {
		done <- serveWithListeners(ctx, n, Config{Listen: "127.0.0.1:0", Provider: "deterministic"},
			func(address string) { ready <- address },
			func(network, address string) (net.Listener, error) {
				listener, err := net.Listen(network, address)
				if err != nil {
					return nil, err
				}
				return heldVoiceCloseListener{Listener: listener, retired: retiredVoice, closing: closing, release: release}, nil
			}, func() (localListener, error) {
				l, err := n.listen()
				return observedReceiptListener{l, retiredVoice}, err
			})
	}()
	defer func() {
		releaseClose()
		cancel()
		select {
		case err := <-done:
			if err != nil {
				t.Errorf("service teardown failed: %v", err)
			}
		case <-time.After(messageTimeout):
			t.Error("service did not retire")
		}
	}()
	var address string
	select {
	case address = <-ready:
	case <-ctx.Done():
		t.Fatal("service did not publish readiness")
	}
	voice, err := (&net.Dialer{}).DialContext(ctx, "tcp", address)
	if err != nil {
		t.Fatal(err)
	}
	defer voice.Close()
	if err := voice.SetDeadline(controlDeadline(ctx, messageTimeout)); err != nil {
		t.Fatal(err)
	}
	peer := voicetest.Upgrade(t, voice)
	if err := peer.Encode(map[string]any{"type": "hello", "request_id": 1, "version": 4}); err != nil {
		t.Fatal(err)
	}
	reply, err := peer.Message()
	if err != nil || !strings.Contains(string(reply), "hello_reply") {
		t.Fatalf("voice was not admitted: %q, %v", reply, err)
	}
	control, _, err := n.dial(ctx, false)
	if err != nil {
		t.Fatal(err)
	}
	defer control.Close()
	if err := control.SetDeadline(controlDeadline(ctx, messageTimeout)); err != nil {
		t.Fatal(err)
	}
	reader := bufio.NewReaderSize(control, maxFrame)
	preview, err := query(control, reader)
	if err != nil || preview.State != "ready" || preview.Clients == nil || len(*preview.Clients) != 1 {
		t.Fatalf("Stop preview did not show the active voice client: %#v, %v", preview, err)
	}
	if err := writeFrame(control, request{Type: "stop", Version: wireVersion, Instance: preview.Instance, Revision: preview.Revision}); err != nil {
		t.Fatal(err)
	}
	select {
	case <-closing:
	case <-ctx.Done():
		t.Fatal("Stop did not initiate active voice retirement")
	}
	// The control stream checks the actual receipt write against the
	// completion of the held transport Close, including a late write.
	releaseClose()
	if err := control.SetDeadline(controlDeadline(ctx, messageTimeout)); err != nil {
		t.Fatal(err)
	}
	var retired receipt
	if _, err := readFrame(reader, &retired); err != nil || retired != (receipt{Type: "retired", Version: wireVersion, Instance: preview.Instance}) {
		t.Fatalf("unexpected retirement receipt: %#v, %v", retired, err)
	}
	if _, err := io.Copy(io.Discard, voice); err != nil {
		t.Fatalf("voice stream did not retire cleanly: %v", err)
	}
}
