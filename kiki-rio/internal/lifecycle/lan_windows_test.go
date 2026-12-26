//go:build windows

package lifecycle

import (
	"bufio"
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"github.com/ryumiel/kiki/kiki-rio/internal/voicetest"
	"io"
	"net"
	"net/netip"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
	"golang.org/x/sys/windows"
)

func TestProtectedLANSequentialVoice(t *testing.T) {
	n := isolatedNative(t)
	root, err := windows.KnownFolderPath(windows.FOLDERID_LocalAppData, 0)
	if err != nil {
		t.Fatal(err)
	}
	var nonce [8]byte
	if _, err := rand.Read(nonce[:]); err != nil {
		t.Fatal(err)
	}
	prefix := "fixture-lan-" + hex.EncodeToString(nonce[:])
	names := []string{prefix + "-host", prefix + "-local", prefix + "-lan", prefix + "-observer"}
	t.Cleanup(func() {
		for _, name := range names {
			if err := os.RemoveAll(filepath.Join(root, "KikiRioPairing", name)); err != nil {
				t.Error(err)
			}
		}
	})

	const bind = "192.168.77.2:17323"
	const loopback = "127.0.0.1:0"
	config := Config{Provider: "deterministic", Listen: loopback, PairingProfile: names[0]}
	var mappedAddress atomic.Value
	mappedAddress.Store("")
	addressOfLAN := func() string { return mappedAddress.Load().(string) }
	listen := func(network, address string) (net.Listener, error) {
		if address == loopback {
			return net.Listen(network, loopback)
		}
		if address != bind {
			return nil, errors.New("unexpected bind address")
		}
		target := addressOfLAN()
		if target == "" {
			target = loopback
		}
		listener, err := net.Listen(network, target)
		if err == nil {
			mappedAddress.Store(listener.Addr().String())
		}
		return listener, err
	}
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	// The watcher coalesces transitions. Observe its latest intent without
	// blocking the service lock or requiring a particular number of updates.
	var desired atomic.Value
	changed := make(chan struct{}, 1)
	n.setLANDiscovery = func(address netip.AddrPort) {
		desired.Store(address)
		select {
		case changed <- struct{}{}:
		default:
		}
	}
	awaitDiscovery := func(want netip.AddrPort) {
		t.Helper()
		timeout := time.NewTimer(3 * time.Second)
		defer timeout.Stop()
		for desired.Load() != want {
			select {
			case <-changed:
			case <-timeout.C:
				t.Fatalf("LAN discovery intent = %v, want %v", desired.Load(), want)
			}
		}
	}
	start := func() func() {
		serviceCtx, stop := context.WithCancel(ctx)
		ready := make(chan string, 1)
		done := make(chan error, 1)
		go func() {
			done <- serveWithVoiceListener(serviceCtx, n, config, func(address string) { ready <- address }, listen)
		}()
		stopped := false
		cleanup := func() {
			if stopped {
				return
			}
			stopped = true
			stop()
			select {
			case err := <-done:
				if err != nil {
					t.Error(err)
				}
			case <-time.After(3 * time.Second):
				t.Error("fixture service did not stop")
			}
		}
		t.Cleanup(cleanup)
		select {
		case <-ready:
		case err := <-done:
			stopped = true
			t.Fatalf("fixture service startup: %v", err)
		case <-ctx.Done():
			t.Fatal(ctx.Err())
		}
		return cleanup
	}
	control := func(req request, reply any) {
		t.Helper()
		conn, _, err := n.dial(ctx, false)
		if err != nil {
			t.Fatal(err)
		}
		defer conn.Close()
		if err := conn.SetDeadline(time.Now().Add(3 * time.Second)); err != nil {
			t.Fatal(err)
		}
		reader := bufio.NewReaderSize(conn, maxFrame)
		status, err := query(conn, reader)
		if err != nil || status.State != "ready" {
			t.Fatal("fixture management is not ready")
		}
		req.Version, req.Instance = wireVersion, status.Instance
		if err := writeFrame(conn, req); err != nil {
			t.Fatal(err)
		}
		if _, err := readFrame(reader, reply); err != nil {
			t.Fatal("missing fixture management response")
		}
	}
	checkLAN := func(command, address, want string) {
		t.Helper()
		var got LANStatus
		control(request{Type: command, Address: address}, &got)
		if got.Result != want || (want == "enabled" && got.Address != bind) {
			t.Fatalf("%s: got %s, want %s", command, got.Result, want)
		}
	}
	enroll := func(name string, lan bool) pairing.Profile {
		t.Helper()
		var invite Invitation
		control(request{Type: "paircode"}, &invite)
		address := invite.Address
		if lan {
			address = addressOfLAN()
		}
		profile, err := pairing.OpenProfile(name)
		if err != nil || profile.Enroll(ctx, address, invite.Code, "Fixture device", "Fixture client") != nil {
			t.Fatal("protected enrollment failed")
		}
		return profile
	}
	type object = map[string]any
	read := func(reader *voicetest.Peer, kind string) object {
		t.Helper()
		for {
			var frame object
			if err := reader.Decode(&frame); err != nil {
				t.Fatalf("read %s: %v", kind, err)
			}
			if frame["type"] == kind {
				return frame
			}
		}
	}
	connect := func(profile pairing.Profile) (net.Conn, *voicetest.Peer, *voicetest.Peer) {
		t.Helper()
		conn, err := profile.Connect(ctx)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = conn.Close() })
		if err := conn.SetDeadline(time.Now().Add(3 * time.Second)); err != nil {
			t.Fatal(err)
		}
		writer := voicetest.Upgrade(t, conn)
		reader := writer
		if err := writer.Encode(object{"type": "hello", "version": 4, "request_id": 1}); err != nil {
			t.Fatal(err)
		}
		if frame := read(reader, "hello_reply"); frame["result"] != "ok" {
			t.Fatal("v4 hello rejected")
		}
		return conn, writer, reader
	}

	stopLocal := start()
	checkLAN("lanstatus", "", "disabled")
	if addressOfLAN() != "" {
		t.Fatal("fresh profile opened a LAN listener")
	}
	checkLAN("lanenable", bind, "enabled")
	remote := enroll(names[2], true)
	stopLocal()

	stopLocal = start()
	defer stopLocal()
	initial, err := inspect(ctx, n)
	if err != nil || initial.PairingProfile != names[0] {
		t.Fatalf("protected service status = %#v, %v", initial, err)
	}
	checkLAN("lanstatus", "", "enabled")
	local := enroll(names[1], false)
	remoteConn, writer, reader := connect(remote)
	read(reader, "status")
	if err := writer.Encode(object{"type": "media_ready", "request_id": 2, "ready": true}); err != nil {
		t.Fatal(err)
	}
	read(reader, "reply")
	read(reader, "status")
	if err := writer.Encode(object{"type": "start", "request_id": 3}); err != nil {
		t.Fatal(err)
	}
	op := read(reader, "reply")["operation_id"]
	if op == nil || read(reader, "status")["operation_id"] != op {
		t.Fatal("fixture could not open the General conversation")
	}
	pending, err := (&net.Dialer{}).DialContext(ctx, "tcp", addressOfLAN())
	if err != nil {
		t.Fatal(err)
	}
	defer pending.Close()
	checkLAN("landisable", "", "disabled")
	_ = pending.SetReadDeadline(time.Now().Add(time.Second))
	if _, err := pending.Read(make([]byte, 1)); err == nil {
		t.Fatal("unauthenticated LAN transport survived cutoff")
	} else if timeout, ok := err.(net.Error); ok && timeout.Timeout() {
		t.Fatal("pending LAN transport was not closed")
	}
	if err := reader.Decode(new(object)); err == nil {
		t.Fatal("LAN transport stayed readable after cutoff")
	} else if timeout, ok := err.(net.Error); ok && timeout.Timeout() {
		t.Fatal("LAN transport was not closed")
	}
	_ = remoteConn.Close()
	localConn, localWriter, localReader := connect(local)
	if read(localReader, "status")["operation_id"] != op {
		t.Fatal("LAN cutoff lost the active conversation")
	}
	checkLAN("lanenable", bind, "enabled")
	// Leave the invitation unclaimed so disabling LAN causes the withdrawal.
	control(request{Type: "paircode"}, new(Invitation))
	awaitDiscovery(netip.MustParseAddrPort(bind))
	checkLAN("landisable", "", "disabled")
	awaitDiscovery(netip.AddrPort{})
	if err := localWriter.Encode(object{"type": "media_ready", "request_id": 2, "ready": true}); err != nil {
		t.Fatal(err)
	}
	if read(localReader, "reply")["result"] != "ok" {
		t.Fatal("local connection was affected by LAN cutoff")
	}
	if err := localConn.Close(); err != nil {
		t.Fatal(err)
	}
	detached, err := awaitRoster(ctx, n, initial.Instance, 0)
	if err != nil {
		t.Fatal(err)
	}
	noSpawn := func(Config) (<-chan error, error) {
		t.Error("Start tried to spawn over the existing protected Rio")
		return nil, errors.New("unexpected spawn")
	}
	var reused string
	if err := run(ctx, n, config, true, false, noSpawn, func(address string) { reused = address }); err != nil || reused != initial.Address {
		t.Fatalf("protected Start after last detach = %q, %v; want %q", reused, err, initial.Address)
	}
	for _, profile := range []string{"", names[1]} {
		conflicting := config
		conflicting.PairingProfile = profile
		if err := run(ctx, n, conflicting, true, false, noSpawn, func(string) {
			t.Error("Start reported a protected Rio ready for a different profile")
		}); err == nil {
			t.Fatalf("Start accepted incompatible profile %q", profile)
		}
	}
	if current, err := inspect(ctx, n); err != nil || current.Instance != initial.Instance ||
		current.PairingProfile != config.PairingProfile || current.Revision != detached.Revision {
		t.Fatalf("Start changed the protected instance or roster: %#v, %v", current, err)
	}
	checkLAN("lanenable", bind, "enabled")
	_, writer, reader = connect(remote)
	status := read(reader, "status")
	if status["operation_id"] != op {
		t.Fatal("saved LAN credential did not resume the same conversation")
	}
	send := func(frame object) {
		t.Helper()
		if err := writer.Encode(frame); err != nil {
			t.Fatal(err)
		}
	}
	send(object{"type": "media_ready", "request_id": 2, "ready": true})
	read(reader, "reply")
	status = read(reader, "status")
	id := status["next_utterance_id"]
	if id == nil {
		t.Fatal("reconnect did not provide the next utterance ID")
	}
	send(object{"type": "utterance_start", "request_id": 3, "operation_id": op, "utterance_id": id, "interruption": object{"kind": "none"}})
	if read(reader, "reply")["result"] != "ok" {
		t.Fatal("LAN utterance admission rejected")
	}
	if err := writer.Input(op.(string), int(id.(float64)), 0, []byte{1, 0, 2, 0}); err != nil {
		t.Fatal(err)
	}
	send(object{"type": "utterance_end", "request_id": 4, "operation_id": op, "utterance_id": id, "final_samples": 2})
	if read(reader, "reply")["result"] != "ok" {
		t.Fatal("LAN utterance did not finish")
	}
	if frame := read(reader, "output_audio"); frame["operation_id"] != op || frame["sample_count"].(float64) <= 0 {
		t.Fatal("protected LAN voice did not deliver PCM to the resumed operation")
	}
	checkLAN("landisable", "", "disabled")
	stopLocal()

	executable, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	// Keep the original endpoint so the saved installation can reconnect
	// after a process restart without updating its address.
	detachedConfig := config
	detachedConfig.Listen = initial.Address
	detachedConfig.ListenExplicit = true
	t.Setenv(childNamespace, n.name)
	t.Setenv(childListen, detachedConfig.Listen)
	t.Setenv(childPairingProfile, config.PairingProfile)
	// Keep custody of the spawned child even if readiness or Stop fails.
	var owned verificationLaunch
	childNative := n
	childNative.verificationLaunch = &owned
	spawn := spawnNativeTestChild(childNative, executable)
	t.Cleanup(func() {
		if err := owned.abort(); err != nil {
			t.Error(err)
		}
	})
	err = run(ctx, n, detachedConfig, true, false, func(launch Config) (<-chan error, error) {
		if launch.PairingProfile != config.PairingProfile {
			return nil, errors.New("detached Start lost its pairing profile")
		}
		return spawn(launch)
	}, func(string) {})
	if err != nil {
		t.Fatal(err)
	}
	started, err := inspect(ctx, n)
	if err != nil {
		t.Fatal(err)
	}
	if owned.process == nil || started.PairingProfile != config.PairingProfile || started.Instance == initial.Instance {
		t.Fatalf("detached Start did not create a new protected instance: %#v", started)
	}
	checkLAN("lanstatus", "", "disabled")
	detachedConn, _, _ := connect(local)
	if err := detachedConn.Close(); err != nil {
		t.Fatal(err)
	}
	if _, err := awaitRoster(ctx, n, started.Instance, 0); err != nil {
		t.Fatal(err)
	}
	reused = ""
	if err := run(ctx, n, detachedConfig, true, false, noSpawn, func(address string) { reused = address }); err != nil || reused != started.Address {
		t.Fatalf("reuse detached protected Rio = %q, %v; want %q", reused, err, started.Address)
	}

	attachShared := func(profile pairing.Profile) net.Conn {
		t.Helper()
		conn, err := profile.ConnectSharedConversation(ctx)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = conn.Close() })
		if err := conn.SetDeadline(time.Now().Add(3 * time.Second)); err != nil {
			t.Fatal(err)
		}
		reader := voicetest.Upgrade(t, conn)
		if err := reader.Encode(object{"type": "hello", "version": 4, "request_id": 1}); err != nil {
			t.Fatal(err)
		}

		if read(reader, "hello_reply")["result"] != "ok" {
			t.Fatal("shared hello rejected")
		}
		read(reader, "conversation_ready")
		return conn
	}
	observer := enroll(names[3], false)
	primaryConn := attachShared(local)
	observerConn := attachShared(observer)
	withBoth, err := inspect(ctx, n)
	if err != nil || withBoth.Instance != started.Instance || withBoth.Clients == nil || len(*withBoth.Clients) != 2 {
		t.Fatalf("protected roster did not include both connections: %#v, %v", withBoth, err)
	}
	primary, secondary := (*withBoth.Clients)[0], (*withBoth.Clients)[1]
	const expectedLabel = "Fixture client · Fixture device"
	if primary.ID == secondary.ID || primary.Label != expectedLabel || secondary.Label != expectedLabel {
		t.Fatalf("unexpected protected roster rows: %#v", *withBoth.Clients)
	}
	err = stopWithObserverDeparture(ctx, n, observerConn, withBoth, primary)
	if !errors.Is(err, io.EOF) || !strings.Contains(err.Error(), "unconfirmed") {
		t.Fatalf("expected unconfirmed Stop after observer departure, got %v", err)
	}
	// A rejected preview leaves the host alive and its database open.
	db := filepath.Join(root, "KikiRioPairing", names[0], "pairing.db")
	if err := os.Remove(db); !errors.Is(err, windows.ERROR_SHARING_VIOLATION) {
		t.Fatalf("expected a sharing violation while the host owns pairing.db, got %v", err)
	}

	// Keep the last connection open until Rio retires it. Closing it here
	// could change the roster between the final preview and Stop admission.
	cleanupCtx, cancelCleanup := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancelCleanup()
	err = stop(cleanupCtx, n, func(_ context.Context, preview Status) (bool, error) {
		if preview.Instance != started.Instance || preview.Revision == withBoth.Revision ||
			preview.Clients == nil || len(*preview.Clients) != 1 || (*preview.Clients)[0] != primary {
			return false, errors.New("expected the original Rio with only the primary attached")
		}
		return true, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	select {
	case <-owned.exited:
		owned = verificationLaunch{}
	case <-cleanupCtx.Done():
		t.Fatal("fixture child was not reaped after Stop")
	}
	if err := os.Remove(db); err != nil {
		t.Fatalf("pairing.db still held after confirmed Stop: %v", err)
	}
	if err := primaryConn.Close(); err != nil {
		t.Fatal(err)
	}
}

func stopWithObserverDeparture(ctx context.Context, n native, observer net.Conn, before Status, remaining Client) error {
	return stop(ctx, n, func(_ context.Context, preview Status) (bool, error) {
		if preview.Instance != before.Instance || preview.Revision != before.Revision {
			return false, errors.New("Stop preview did not describe both attached peers")
		}
		if err := observer.Close(); err != nil {
			return false, err
		}
		current, err := awaitRoster(ctx, n, preview.Instance, 1)
		if err != nil {
			return false, err
		}
		if (*current.Clients)[0] != remaining || current.Revision == preview.Revision {
			return false, errors.New("observer departure did not preserve the primary")
		}
		return true, nil
	})
}
