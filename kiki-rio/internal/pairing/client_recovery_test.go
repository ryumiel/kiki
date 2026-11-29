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

func TestRejectedPendingReconnectReleasesProfile(t *testing.T) {
	var nonce [8]byte
	if _, err := rand.Read(nonce[:]); err != nil {
		t.Fatal("fixture profile entropy unavailable")
	}
	profile := Profile{directory: t.TempDir(), name: "fixture-recovery-" + hex.EncodeToString(nonce[:])}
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
				if _, err := readPairFrame(bufio.NewReaderSize(conn, frameLimit), &req); err != nil || req.Type != step.Type {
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
