package pairing

import (
	"bufio"
	"errors"
	"io"
	"net"
	"testing"
	"time"
)

func managementFixture(t *testing.T) (*Host, request, request) {
	t.Helper()
	file := newFixtureDB(t)
	s := openFixtureStore(t, boltBackend{file.db}, time.Now)
	host := &Host{store: s, db: file.db, path: file.path}
	t.Cleanup(func() { _ = host.Close() })
	makeRequest := func(marker byte) request {
		t.Helper()
		var id [16]byte
		var credential [32]byte
		id[0], credential[0] = marker, marker
		code := fixtureVerifier("management code")
		sequence, err := s.issue(code)
		if err != nil {
			t.Fatal(err)
		}
		req := request{Type: "reconnect", ID: base64url.EncodeToString(id[:]), Credential: base64url.EncodeToString(credential[:])}
		device := [16]byte{marker}
		encoded := base64url.EncodeToString(device[:])
		req.DeviceID = &encoded
		record := installation{DeviceName: "Fixture device", AppName: "Fixture app", Verifier: proof("installation", credential[:]),
			RoutingDevice: routingDeviceID{Value: device, Present: true}}
		if err := s.redeem(sequence, code, req.ID, record); err != nil {
			t.Fatal(err)
		}
		return req
	}
	return host, makeRequest(1), makeRequest(2)
}

func managementPeer(t *testing.T, host *Host) (*installationConn, net.Conn) {
	t.Helper()
	transport, peer := net.Pipe()
	t.Cleanup(func() { _ = peer.Close() })
	conn := &installationConn{bufferedConn: bufferedConn{Conn: transport, reader: bufio.NewReader(transport), transport: transport}, host: host, deviceAware: true}
	t.Cleanup(func() { _ = conn.Close() })
	return conn, peer
}

type pausedRevokeCommit struct {
	snapshotBackend
	started chan struct{}
	resume  chan struct{}
}

func (b pausedRevokeCommit) commit(previous, next snapshot, check func() error) error {
	close(b.started)
	<-b.resume
	return b.snapshotBackend.commit(previous, next, check)
}

func TestRevokeFencesConcurrentAdmissionAndOnlyTargetConnections(t *testing.T) {
	host, target, other := managementFixture(t)
	active, activePeer := managementPeer(t, host)
	pending, pendingPeer := managementPeer(t, host)
	unaffected, unaffectedPeer := managementPeer(t, host)
	for _, trial := range []struct {
		req  request
		conn *installationConn
	}{{target, active}, {target, pending}, {other, unaffected}} {
		if host.admit(trial.req, trial.conn) != "ok" {
			t.Fatal("fixture reconnect was rejected")
		}
	}
	if !active.ClaimPairingAttachment() {
		t.Fatal("could not claim the active attachment")
	}
	racing, _ := managementPeer(t, host)
	commit := pausedRevokeCommit{host.store.backend, make(chan struct{}), make(chan struct{})}
	host.store.backend = commit
	type revocation struct {
		retirements []<-chan struct{}
		err         error
	}
	revoked := make(chan revocation, 1)
	handle := host.revocationHandle(target.ID, active.enrollment.generation)
	go func() {
		retirements, err := host.Revoke(handle)
		revoked <- revocation{retirements, err}
	}()
	<-commit.started
	admitted := make(chan string, 1)
	go func() { admitted <- host.admit(target, racing) }()
	close(commit.resume)
	result := <-revoked
	if result.err != nil || len(result.retirements) != 1 {
		t.Fatalf("expected one retirement acknowledgement for the active peer: %v", result.err)
	}
	if pending.ClaimPairingAttachment() {
		t.Fatal("revoked pending connection claimed a voice attachment")
	}
	select {
	case <-result.retirements[0]:
		t.Fatal("closing the transport signaled retirement before the voice owner retired it")
	default:
	}
	active.PairingAttachmentRetired()
	select {
	case <-result.retirements[0]:
	default:
		t.Fatal("retirement acknowledgement stayed open")
	}
	if status := <-admitted; status != "rejected" {
		t.Fatalf("target admitted across a completed revocation: %s", status)
	}
	for _, peer := range []net.Conn{activePeer, pendingPeer} {
		_ = peer.SetReadDeadline(time.Now().Add(time.Second))
		if _, err := peer.Read(make([]byte, 1)); !errors.Is(err, io.EOF) {
			t.Fatalf("revoked transport is still open: %v", err)
		}
	}
	if unaffected.PairingRevoked() || unaffectedPeer.SetDeadline(time.Now().Add(time.Second)) != nil {
		t.Fatal("revocation closed an unrelated installation")
	}
}

func TestOldAttachmentRetirementLeavesReplacementTracked(t *testing.T) {
	host, req, _ := managementFixture(t)
	old, _ := managementPeer(t, host)
	if host.admit(req, old) != "ok" || !old.ClaimPairingAttachment() {
		t.Fatal("could not attach the original enrollment")
	}
	record := host.store.state.Installations[req.ID]
	handle := host.revocationHandle(req.ID, record.Generation)
	retirements, err := host.Revoke(handle)
	requireError(t, err, nil)
	if len(retirements) != 1 {
		t.Fatal("the original attachment must still acknowledge retirement")
	}

	code := fixtureVerifier("replacement code")
	sequence, err := host.store.issue(code)
	requireError(t, err, nil)
	requireError(t, host.store.redeem(sequence, code, req.ID, record), nil)
	replacement, _ := managementPeer(t, host)
	if host.admit(req, replacement) != "ok" || !replacement.ClaimPairingAttachment() {
		t.Fatal("could not attach the replacement enrollment")
	}
	defer replacement.PairingAttachmentRetired()

	_, err = host.Revoke(handle)
	requireError(t, err, ErrInstallationNotFound)
	_, err = host.Revoke(req.ID)
	requireError(t, err, ErrInstallationNotFound)
	if replacement.PairingEnrollment().Ref == old.PairingEnrollment().Ref ||
		replacement.PairingEnrollment().DeviceID != old.PairingEnrollment().DeviceID {
		t.Fatal("same-device reenrollment did not retain the device under a new enrollment")
	}
	requireRevocationSignal(t, old.PairingEnrollment().Revoked, true)
	requireRevocationSignal(t, replacement.PairingEnrollment().Revoked, false)

	host.mu.Lock()
	host.disconnect(old.enrollment)
	host.mu.Unlock()
	old.PairingAttachmentRetired()
	select {
	case <-retirements[0]:
	default:
		t.Fatal("the original retirement acknowledgement stayed open")
	}
	if replacement.PairingRevoked() {
		t.Fatal("the original retirement fenced the replacement")
	}
	host.mu.Lock()
	_, tracked := host.connections[replacement.enrollment][replacement]
	host.mu.Unlock()
	if !tracked {
		t.Fatal("the original retirement untracked the replacement")
	}
}

func TestTransportCutoffLeavesEnrollmentUntilOfflineRevoke(t *testing.T) {
	host, req, _ := managementFixture(t)
	lan := newConversationIngress(t, host)
	first, _ := managementPeer(t, host)
	first.listener = lan
	if host.admit(req, first) != "ok" || !first.ClaimPairingAttachment() {
		t.Fatal("could not attach the LAN enrollment")
	}
	identity := first.PairingEnrollment()
	if retired := lan.Retire(); len(retired) != 1 {
		t.Fatal("LAN cutoff did not retire the transport")
	}
	first.PairingAttachmentRetired()
	requireRevocationSignal(t, identity.Revoked, false)

	reconnected, _ := managementPeer(t, host)
	if host.admit(req, reconnected) != "ok" || reconnected.PairingEnrollment() != identity {
		t.Fatal("reconnect did not recover the same enrollment")
	}
	requireError(t, reconnected.Close(), nil)
	requireRevocationSignal(t, identity.Revoked, false)
	retired, err := host.Revoke(host.revocationHandle(req.ID, identity.Ref.generation))
	requireError(t, err, nil)
	if len(retired) != 0 {
		t.Fatal("offline enrollment still had tracked transports")
	}
	requireRevocationSignal(t, identity.Revoked, true)
}

func TestLegacyEnrollmentNeedsFreshCodeAndCanonicalDeviceID(t *testing.T) {
	host, _, _ := managementFixture(t)
	legacy := clientRecord{Installation: [16]byte{7}, Credential: [32]byte{8}}
	old := legacy.request("reconnect")
	oldCode := fixtureVerifier("legacy invitation")
	sequence, err := host.store.issue(oldCode)
	requireError(t, err, nil)
	requireError(t, host.store.redeem(sequence, oldCode, old.ID, installation{
		DeviceName: "fixture", AppName: "legacy app", Verifier: proof("installation", legacy.Credential[:]),
	}), nil)
	conn, _ := managementPeer(t, host)
	device := base64url.EncodeToString(make([]byte, 16))
	old.DeviceID = &device
	if got := host.admit(old, conn); got != "reenrollment_required" {
		t.Fatalf("legacy credential got %s", got)
	}
	wrong := old
	wrong.Credential = base64url.EncodeToString(make([]byte, 32))
	if got := host.admit(wrong, conn); got != "rejected" {
		t.Fatalf("invalid credential got %s", got)
	}
	_, err = host.IssueCode()
	requireError(t, err, nil)
	replacement := clientRecord{Installation: [16]byte{9}, Credential: [32]byte{10}}
	enroll := replacement.request("enroll")
	enroll.Device, enroll.App = "fixture", "updated app"
	malformed := device + "="
	enroll.DeviceID = &malformed
	if got := host.commitShortEnrollment(host.shortInvite, enroll); got != "rejected" {
		t.Fatalf("malformed ID got %s", got)
	}
	enroll.DeviceID = &device
	if got := host.commitShortEnrollment(host.shortInvite, enroll); got != "ok" {
		t.Fatalf("valid enrollment after malformed request got %s", got)
	}
	requireError(t, conn.Close(), nil)
	again := replacement.request("reconnect")
	conflicting := [16]byte{1}
	wrongDevice := base64url.EncodeToString(conflicting[:])
	again.DeviceID = &wrongDevice
	connected, _ := managementPeer(t, host)
	if got := host.admit(again, connected); got != "rejected" {
		t.Fatalf("conflicting routing ID got %s", got)
	}
	again.DeviceID = &device
	if got := host.admit(again, connected); got != "ok" || !connected.PairingEnrollment().HasDeviceID {
		t.Fatalf("registered routing ID got %s", got)
	}
	if host.store.state.Installations[old.ID].RoutingDevice.Present {
		t.Fatal("the legacy record was modified by a reconnect")
	}
}

func TestRevokeStorageFailureFencesOnlyUncertainTarget(t *testing.T) {
	for _, trial := range []struct {
		name      string
		backend   func(snapshotBackend) snapshotBackend
		fenced    bool
		remaining int
		retry     bool
	}{
		{"rollback", func(b snapshotBackend) snapshotBackend { return rollbackBackend{b} }, false, 2, false},
		{"unknown-rollback", func(b snapshotBackend) snapshotBackend { return ambiguousBackend{b, false} }, true, 2, true},
		{"unknown-applied", func(b snapshotBackend) snapshotBackend { return ambiguousBackend{b, true} }, true, 1, false},
	} {
		t.Run(trial.name, func(t *testing.T) {
			host, target, other := managementFixture(t)
			selected, _ := managementPeer(t, host)
			unaffected, _ := managementPeer(t, host)
			if host.admit(target, selected) != "ok" || host.admit(other, unaffected) != "ok" {
				t.Fatal("fixture reconnect was rejected")
			}
			if trial.retry {
				if !selected.ClaimPairingAttachment() {
					t.Fatal("could not claim the active attachment")
				}
				defer selected.PairingAttachmentRetired()
			}
			host.store.backend = trial.backend(host.store.backend)
			handle := host.revocationHandle(target.ID, selected.enrollment.generation)
			retirements, err := host.Revoke(handle)
			requireError(t, err, ErrUnavailable)
			if len(retirements) != 0 {
				t.Fatal("failed revocation returned retirement acknowledgements")
			}
			if selected.PairingRevoked() != trial.fenced || unaffected.PairingRevoked() {
				t.Fatal("incorrect transport fence after storage failure")
			}
			requireRevocationSignal(t, selected.PairingEnrollment().Revoked, false)
			records, err := host.Installations()
			if err != nil || len(records) != trial.remaining {
				t.Fatalf("unexpected installation list after reconciliation: %d, %v", len(records), err)
			}
			foundOther := false
			for _, record := range records {
				foundOther = foundOther || record.ID == host.revocationHandle(other.ID, unaffected.enrollment.generation)
			}
			if !foundOther {
				t.Fatal("reconciliation removed an unrelated installation")
			}
			requireRevocationSignal(t, selected.PairingEnrollment().Revoked, trial.remaining == 1)
			requireRevocationSignal(t, unaffected.PairingEnrollment().Revoked, false)
			if trial.retry {
				retirements, err := host.Revoke(handle)
				if err != nil || len(retirements) != 1 || retirements[0] != selected.retired {
					t.Fatalf("retry lost the original retirement acknowledgement: %v", err)
				}
				select {
				case <-retirements[0]:
					t.Fatal("retry confirmed retirement before the voice owner retired the attachment")
				default:
				}
			}
		})
	}
}

func requireRevocationSignal(t *testing.T, signal <-chan struct{}, closed bool) {
	t.Helper()
	if signal == nil {
		t.Fatal("no enrollment revocation signal")
	}
	select {
	case <-signal:
		if !closed {
			t.Fatal("enrollment was retired before revocation was confirmed")
		}
	default:
		if closed {
			t.Fatal("confirmed revocation did not signal retirement")
		}
	}
}

func TestFeedbackEnrollmentFollowsHostAndInstallationRevocation(t *testing.T) {
	host, first, second := managementFixture(t)
	host.pin = [32]byte{42}
	a, _ := managementPeer(t, host)
	b, _ := managementPeer(t, host)
	if host.admit(first, a) != "ok" || host.admit(second, b) != "ok" {
		t.Fatal("paired admission failed")
	}
	pinA, revokedA := a.PairingFeedbackEnrollment()
	pinB, revokedB := b.PairingFeedbackEnrollment()
	if pinA != host.pin || pinB != pinA || revokedA == nil || revokedB == nil || revokedA == revokedB {
		t.Fatal("wrong host or enrollment scope")
	}
	if _, err := host.Revoke(host.revocationHandle(first.ID, a.enrollment.generation)); err != nil {
		t.Fatal(err)
	}
	select {
	case <-revokedA:
	default:
		t.Fatal("revoked installation retained report access")
	}
	select {
	case <-revokedB:
		t.Fatal("unrelated pairing lost access")
	default:
	}
}
