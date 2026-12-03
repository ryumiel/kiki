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
		if err := profile.remove("client"); err != nil && !errors.Is(err, errSecretAbsent) && !errors.Is(err, os.ErrNotExist) {
			t.Error("fixture credential cleanup failed")
		}
	})

	cert, pin, err := hostCertificate(make([]byte, ed25519.SeedSize))
	if err != nil {
		t.Fatal("fixture identity could not be created")
	}
	listener, err := tls.Listen("tcp", "127.0.0.1:0", &tls.Config{
		Certificates: []tls.Certificate{cert},
		MinVersion:   tls.VersionTLS13, MaxVersion: tls.VersionTLS13,
		NextProtos: []string{pairProtocol}, SessionTicketsDisabled: true,
	})
	if err != nil {
		t.Fatal("fixture peer could not listen")
	}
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
				var req request
				if _, err := readPairFrame(bufio.NewReaderSize(conn, frameLimit), &req); err != nil || req.Type != step.Type || req.DeviceID != nil {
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
	first := invitation{pin: pin, sequence: 1, secret: [16]byte{1}}.encode()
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
	fresh := invitation{pin: pin, sequence: 2, secret: [16]byte{2}}.encode()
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
	ln, err := tls.Listen("tcp", "127.0.0.1:0", hostTLSConfig(cert))
	requireError(t, err, nil)
	defer ln.Close()
	address := ln.Addr().String()
	active := clientRecord{Pin: pin, Installation: [16]byte{1}, Credential: [32]byte{2}, Address: address}
	requireError(t, profile.saveClient(clientSlot, active, false), nil)

	peer := make(chan error, 1)
	go func() {
		var device, replacementID, replacementCredential string
		for attempt, step := range []result{
			{Type: "reconnect", Status: "reenrollment_required"},
			{Type: "enroll"}, // Commit is assumed but its reply is lost.
			{Type: "reconnect", Status: "ok"},
		} {
			err := func() error {
				conn, err := ln.Accept()
				if err != nil {
					return err
				}
				defer conn.Close()
				if err := conn.SetDeadline(time.Now().Add(handshakeTimeout)); err != nil {
					return err
				}
				var req request
				if _, err := readPairFrame(bufio.NewReaderSize(conn, frameLimit), &req); err != nil ||
					req.Type != step.Type || req.DeviceID == nil {
					return errors.New("unexpected device-aware exchange")
				}
				switch attempt {
				case 0:
					device = *req.DeviceID
					if req.ID != active.request("reconnect").ID {
						return errors.New("did not check the legacy enrollment")
					}
				case 1:
					replacementID, replacementCredential = req.ID, req.Credential
					if req.ID == active.request("reconnect").ID || *req.DeviceID != device {
						return errors.New("replacement used the wrong credential or device")
					}
				case 2:
					if req.ID != replacementID || req.Credential != replacementCredential || *req.DeviceID != device {
						return errors.New("lost acknowledgement did not recover the staged enrollment")
					}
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
	code := invitation{pin: pin, sequence: 1, secret: [16]byte{3}}.encode()
	requireError(t, profile.Enroll(ctx, address, code, "Fixture device", "Fixture client"), ErrUnavailable)
	saved, err := profile.loadClient()
	requireError(t, err, nil)
	if saved != active {
		t.Fatal("the old profile was changed before the new enrollment was confirmed")
	}
	replacement, err := profile.loadClientSlot(replacementSlot)
	requireError(t, err, nil)
	code = invitation{pin: pin, sequence: 2, secret: [16]byte{4}}.encode()
	requireError(t, profile.Enroll(ctx, address, code, "Fixture device", "Fixture client"), nil)
	requireError(t, <-peer, nil)
	saved, err = profile.loadClient()
	requireError(t, err, nil)
	replacement.Pending = false
	if saved != replacement {
		t.Fatal("the recovered credentials were not promoted")
	}
	_, err = profile.loadClientSlot(replacementSlot)
	requireError(t, err, errSecretAbsent)
}
