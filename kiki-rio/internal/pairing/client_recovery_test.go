//go:build windows || (darwin && cgo)

package pairing

import (
	"bufio"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/tls"
	"encoding/hex"
	"errors"
	"os"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

func recoveryProfile(t *testing.T, name string) Profile {
	t.Helper()
	// MkdirTemp creates an owner-only leaf for the macOS file backend.
	directory, err := os.MkdirTemp(t.TempDir(), "client-")
	if err != nil {
		t.Fatal(err)
	}
	return Profile{directory: directory, name: name}
}

func TestRejectedPendingReconnectReleasesProfile(t *testing.T) {
	var nonce [8]byte
	if _, err := rand.Read(nonce[:]); err != nil {
		t.Fatal("fixture profile entropy unavailable")
	}
	profile := recoveryProfile(t, "fixture-recovery-"+hex.EncodeToString(nonce[:]))
	t.Cleanup(func() {
		for _, slot := range []string{clientSlot, deviceSlot} {
			if err := profile.remove(slot); err != nil && !errors.Is(err, errSecretAbsent) && !errors.Is(err, os.ErrNotExist) {
				t.Error("fixture credential cleanup failed")
			}
		}
	})

	cert, pin, err := hostCertificate(make([]byte, ed25519.SeedSize))
	if err != nil {
		t.Fatal("fixture identity could not be created")
	}
	host, _, _ := managementFixture(t)
	host.pin = pin
	proofPeer := &protectedListener{host: host, ready: func(run func() string) string { return run() }}
	first, err := host.IssueCode()
	requireError(t, err, nil)
	listener, err := tls.Listen("tcp", "127.0.0.1:0", hostTLSConfig(cert))
	requireError(t, err, nil)
	defer listener.Close()

	peer := make(chan error, 1)
	go func() {
		for _, step := range []result{
			{Type: "enroll"}, // Lose the reply without registering the installation.
			{Type: "reconnect", Status: "rejected"},
			{Type: "enroll", Status: "ok"},
		} {
			err := func() error {
				conn, err := listener.Accept()
				if err != nil {
					return err
				}
				defer conn.Close()
				if err := conn.SetDeadline(time.Now().Add(handshakeTimeout)); err != nil {
					return err
				}
				reader := bufio.NewReaderSize(conn, frameLimit)
				if step.Type == "enroll" {
					protected := conn.(*tls.Conn)
					if protected.Handshake() != nil || protected.ConnectionState().NegotiatedProtocol != shortEnrollmentProtocol {
						return errors.New("expected the dedicated enrollment transport")
					}
					invite, proofReader := proofPeer.acceptShortProof(protected)
					if invite == nil {
						return errors.New("expected confirmed enrollment proof")
					}
					reader = proofReader
				}
				var req request
				if _, err := readPairFrame(reader, &req); err != nil || req.Type != step.Type || req.DeviceID == nil {
					return errors.New("unexpected fixture exchange")
				}
				if step.Status == "" {
					return nil
				}
				return writePairFrame(conn, step)
			}()
			if err != nil {
				peer <- err
				return
			}
		}
		peer <- nil
	}()

	ctx, cancel := context.WithTimeout(context.Background(), 3*handshakeTimeout)
	defer cancel()
	address := listener.Addr().String()
	if err := profile.Enroll(ctx, address, first, "Fixture device", "Fixture client"); !errors.Is(err, ErrUnavailable) {
		t.Fatal("missing reply did not return the expected status")
	}
	if saved, err := profile.loadClient(); err != nil || !saved.Pending {
		t.Fatal("uncertain enrollment did not retain its stage")
	}
	if conn, err := profile.Connect(ctx); !errors.Is(err, ErrCredentialRejected) {
		if conn != nil {
			_ = conn.Close()
		}
		t.Fatal("pinned peer rejection did not return the expected status")
	}
	if _, err := profile.loadClient(); !errors.Is(err, errSecretAbsent) {
		t.Fatal("definitively rejected staged credential still prevents a fresh enrollment")
	}
	fresh, err := host.IssueCode()
	requireError(t, err, nil)
	if err := profile.Enroll(ctx, address, fresh, "Fixture device", "Fixture client"); err != nil {
		t.Fatal("profile could not enroll again with a fresh code")
	}
	if err := <-peer; err != nil {
		t.Fatal("fixture peer exchange was incomplete")
	}
}

func TestDeviceAwareReplacementRecoversWithoutRedeemingAnotherCode(t *testing.T) {
	var nonce [8]byte
	if _, err := rand.Read(nonce[:]); err != nil {
		t.Fatal(err)
	}
	profile := recoveryProfile(t, "fixture-migration-"+hex.EncodeToString(nonce[:]))
	t.Cleanup(func() {
		for _, slot := range []string{clientSlot, replacementSlot, deviceSlot} {
			if err := profile.remove(slot); err != nil && !errors.Is(err, errSecretAbsent) && !errors.Is(err, os.ErrNotExist) {
				t.Errorf("%s cleanup failed", slot)
			}
		}
	})
	cert, pin, err := hostCertificate(make([]byte, ed25519.SeedSize))
	requireError(t, err, nil)
	host, _, _ := managementFixture(t)
	host.pin, host.tls = pin, hostTLSConfig(cert)
	ctx, cancel := context.WithTimeout(context.Background(), 3*handshakeTimeout)
	defer cancel()
	listeners, _ := serveConversationFixture(t, ctx, host, voice.Lifecycle{})
	address := listeners.local.Addr().String()
	active := clientRecord{Pin: pin, Installation: [16]byte{31}, Credential: [32]byte{32}, Address: address}
	replacement := clientRecord{Pin: pin, Installation: [16]byte{33}, Credential: [32]byte{34}, Address: address, Pending: true}
	requireError(t, profile.saveClient(clientSlot, active, false), nil)
	requireError(t, profile.saveClient(replacementSlot, replacement, false), nil)

	// The host committed a replacement whose acknowledgement the client missed.
	device, err := profile.clientDeviceID()
	requireError(t, err, nil)
	deviceBytes, ok := decodeSized(device, 16)
	if !ok {
		t.Fatal("invalid stored device ID")
	}
	enroll := replacement.request("enroll")
	enroll.Device, enroll.App, enroll.DeviceID = "Fixture device", "Fixture client", &device
	_, err = host.IssueCode()
	requireError(t, err, nil)
	host.mu.Lock()
	status := host.commitShortEnrollment(host.shortInvite, enroll)
	host.mu.Unlock()
	if status != "ok" {
		t.Fatal("fixture replacement was not committed")
	}
	code, err := host.IssueCode()
	requireError(t, err, nil)
	requireError(t, profile.Enroll(ctx, address, code, "Fixture device", "Fixture client"), nil)

	// Recovery did not consume this invitation or register another installation.
	host.mu.Lock()
	hasInvite := host.shortInvite != nil
	stored := host.store.state.Installations[enroll.ID]
	host.mu.Unlock()
	if !hasInvite || !stored.RoutingDevice.Present || stored.RoutingDevice.Value != [16]byte(deviceBytes) {
		t.Fatal("staged recovery did not preserve the new invitation and device registration")
	}
	saved, err := profile.loadClient()
	requireError(t, err, nil)
	replacement.Pending = false
	if saved != replacement {
		t.Fatal("the recovered credentials were not promoted")
	}
	_, err = profile.loadClientSlot(replacementSlot)
	requireError(t, err, errSecretAbsent)
}
