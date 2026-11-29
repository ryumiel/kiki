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
		record := installation{DeviceName: "Fixture device", AppName: "Fixture app", Verifier: proof("installation", credential[:])}
		if err := s.redeem(sequence, code, req.ID, record); err != nil {
			t.Fatal(err)
		}
		return req
	}
	return host, makeRequest(1), makeRequest(2)
}

func managementPeer(t *testing.T, host *Host, id string) (*installationConn, net.Conn) {
	t.Helper()
	transport, peer := net.Pipe()
	t.Cleanup(func() { _ = peer.Close() })
	conn := &installationConn{bufferedConn: bufferedConn{Conn: transport, reader: bufio.NewReader(transport), transport: transport}, host: host, id: id}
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
	active, activePeer := managementPeer(t, host, target.ID)
	pending, pendingPeer := managementPeer(t, host, target.ID)
	unaffected, unaffectedPeer := managementPeer(t, host, other.ID)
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
	racing, _ := managementPeer(t, host, target.ID)
	commit := pausedRevokeCommit{host.store.backend, make(chan struct{}), make(chan struct{})}
	host.store.backend = commit
	type revocation struct {
		retirements []<-chan struct{}
		err         error
	}
	revoked := make(chan revocation, 1)
	go func() {
		retirements, err := host.Revoke(target.ID)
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
			selected, _ := managementPeer(t, host, target.ID)
			unaffected, _ := managementPeer(t, host, other.ID)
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
			retirements, err := host.Revoke(target.ID)
			requireError(t, err, ErrUnavailable)
			if len(retirements) != 0 {
				t.Fatal("failed revocation returned retirement acknowledgements")
			}
			if selected.PairingRevoked() != trial.fenced || unaffected.PairingRevoked() {
				t.Fatal("incorrect transport fence after storage failure")
			}
			records, err := host.Installations()
			if err != nil || len(records) != trial.remaining {
				t.Fatalf("unexpected installation list after reconciliation: %d, %v", len(records), err)
			}
			foundOther := false
			for _, record := range records {
				foundOther = foundOther || record.ID == other.ID
			}
			if !foundOther {
				t.Fatal("reconciliation removed an unrelated installation")
			}
			if trial.retry {
				retirements, err := host.Revoke(target.ID)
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
