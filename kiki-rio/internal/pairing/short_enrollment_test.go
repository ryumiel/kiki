//go:build windows || (darwin && cgo)

package pairing

import (
	"bufio"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/tls"
	"encoding/hex"
	"encoding/json"
	"errors"
	"net"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/9Reg/spake2p/go"
)

func TestShortCodeManualEnrollmentAndReconnect(t *testing.T) {
	host, address := shortEnrollmentFixture(t)
	profile := newShortClient(t)
	ctx, cancel := context.WithTimeout(context.Background(), 3*handshakeTimeout)
	defer cancel()
	code, err := host.IssueCode()
	requireError(t, err, nil)
	if len(code) != 9 || code[4] != '-' {
		t.Fatal("expected an eight-character formatted invitation")
	}
	before := shortInstalledCount(t, host)
	requireError(t, profile.Enroll(ctx, address, strings.ToLower(code), "Fixture device", "Fixture client"), nil)
	if shortInstalledCount(t, host) != before+1 {
		t.Fatal("one new installation should be durable")
	}
	record, err := profile.loadClient()
	requireError(t, err, nil)
	if record.Pending || record.Address != address || record.Pin != host.pin {
		t.Fatal("client profile did not activate the authenticated identity")
	}
	conn, err := profile.Connect(ctx)
	requireError(t, err, nil)
	_ = conn.Close()
	host.mu.Lock()
	consumed := host.shortInvite == nil
	host.mu.Unlock()
	if !consumed {
		t.Fatal("successful installation failed to consume the invitation")
	}
	_, err = host.IssueCode()
	requireError(t, err, nil)
	pending, _, _ := shortCandidateConnection(t, ctx, address)
	conn, err = profile.Connect(ctx)
	requireError(t, err, nil)
	_ = conn.Close()
	_ = pending.Close()
}

func TestShortCodeRejectsBeforeCredentialActivation(t *testing.T) {
	for _, scenario := range []string{"wrong code", "different TLS connection", "confirmation interrupted"} {
		t.Run(scenario, func(t *testing.T) {
			host, address := shortEnrollmentFixture(t)
			ctx, cancel := context.WithTimeout(context.Background(), 3*handshakeTimeout)
			defer cancel()
			input, err := host.IssueCode()
			requireError(t, err, nil)
			code, err := normalizeShortCode(input)
			requireError(t, err, nil)
			defer clear(code)
			before := shortInstalledCount(t, host)
			switch scenario {
			case "wrong code":
				code[0] = shortAlphabet[(strings.IndexByte(shortAlphabet, code[0])+1)%len(shortAlphabet)]
				conn, _, err := proveShortHost(ctx, address, code)
				if conn != nil {
					_ = conn.Close()
				}
				requireError(t, err, ErrInvalidCode)
			case "different TLS connection":
				conn, reader, id := shortCandidateConnection(t, ctx, address)
				other, _, _ := shortCandidateConnection(t, ctx, address)
				requireError(t, completeShortProof(conn, reader, other.ConnectionState(), host.pin, id, code), ErrInvalidCode)
			case "confirmation interrupted":
				conn, reader, id := shortCandidateConnection(t, ctx, address)
				shortStopBeforeConfirmation(t, conn, reader, host.pin, id, code)
			}
			if shortInstalledCount(t, host) != before {
				t.Fatal("failed exchange activated a new server credential")
			}
		})
	}
}

func TestShortCodeInteropHost(t *testing.T) {
	if os.Getenv("KIKI_950_INTEROP_HOST") != "1" {
		t.Skip("started by the isolated Rust interoperability test")
	}
	host, address := shortEnrollmentFixture(t)
	for phase := 1; phase <= 2; phase++ {
		code, err := host.IssueCode()
		requireError(t, err, nil)
		requireError(t, json.NewEncoder(os.Stdout).Encode(map[string]string{
			"address": address, "code": code,
		}), nil)
		var finished [1]byte
		if _, err := os.Stdin.Read(finished[:]); err != nil || finished[0] != byte(phase) {
			t.Fatalf("Rust interoperability client did not finish phase %d", phase)
		}
	}
	if shortInstalledCount(t, host) != 3 {
		t.Fatal("Rust fixture must add exactly one new installation")
	}
}

func TestShortCodeStartupDiscardsLegacyInvitation(t *testing.T) {
	file := newFixtureDB(t)
	state := openFixtureStore(t, boltBackend{file.db}, time.Now)
	legacy, err := state.issue(fixtureVerifier("retired fixture invitation"))
	requireError(t, err, nil)
	requireError(t, state.discardLegacyInvitation(), nil)
	reopened := openFixtureStore(t, file.reopen(t), time.Now)
	if reopened.state.Active != nil || reopened.state.Sequence != legacy {
		t.Fatal("startup did not retire the old invitation while preserving its generation")
	}
}

func shortEnrollmentFixture(t *testing.T) (*Host, string) {
	t.Helper()
	host, _, _ := managementFixture(t)
	cert, pin, err := hostCertificate(make([]byte, ed25519.SeedSize))
	requireError(t, err, nil)
	host.tls, host.pin = hostTLSConfig(cert), pin
	return host, serveShortEnrollmentFixture(t, host)
}

func newShortClient(t *testing.T) Profile {
	t.Helper()
	var nonce [8]byte
	_, err := rand.Read(nonce[:])
	requireError(t, err, nil)
	p := Profile{directory: t.TempDir(), name: "short-code-" + hex.EncodeToString(nonce[:])}
	slots := []string{clientSlot, replacementSlot, deviceSlot}
	for _, key := range slots {
		if _, err := p.load(key); !errors.Is(err, errSecretAbsent) {
			t.Fatalf("test credential slot %s is not verifiably empty: %v", key, err)
		}
	}
	t.Logf("isolated Keychain/DPAPI fixture profile %s", p.name)
	t.Cleanup(func() {
		for _, key := range slots {
			if err := p.remove(key); err != nil && !errors.Is(err, errSecretAbsent) && !errors.Is(err, os.ErrNotExist) {
				t.Errorf("test credential cleanup pending for slot %s: %v", key, err)
			}
			if _, err := p.load(key); !errors.Is(err, errSecretAbsent) {
				t.Errorf("test credential absence not confirmed for slot %s: %v", key, err)
			}
		}
	})
	return p
}

func shortInstalledCount(t *testing.T, host *Host) int {
	t.Helper()
	records, err := host.Installations()
	requireError(t, err, nil)
	return len(records)
}

func shortCandidateConnection(t *testing.T, ctx context.Context, address string) (*tls.Conn, *bufio.Reader, [16]byte) {
	t.Helper()
	config := &tls.Config{InsecureSkipVerify: true, MinVersion: tls.VersionTLS13, MaxVersion: tls.VersionTLS13,
		NextProtos: []string{shortEnrollmentProtocol}}
	dialer := tls.Dialer{Config: config, NetDialer: &net.Dialer{Timeout: handshakeTimeout}}
	raw, err := dialer.DialContext(ctx, "tcp", address)
	requireError(t, err, nil)
	conn := raw.(*tls.Conn)
	t.Cleanup(func() { _ = conn.Close() })
	requireError(t, conn.SetDeadline(time.Now().Add(handshakeTimeout)), nil)
	reader := bufio.NewReaderSize(conn, frameLimit)
	invite, ok := readShortMessage(reader, "invitation", 2)
	id, valid := decodeSized(invite.Invitation, 16)
	if !ok || !valid {
		t.Fatal("host did not send its invitation")
	}
	return conn, reader, [16]byte(id)
}

func shortStopBeforeConfirmation(t *testing.T, conn *tls.Conn, reader *bufio.Reader, pin [32]byte, id [16]byte, code []byte) {
	t.Helper()
	binding, err := shortContext(conn.ConnectionState(), pin, id)
	requireError(t, err, nil)
	defer clear(binding)
	w0, w1, err := shortScalars(code, id)
	requireError(t, err, nil)
	defer w0.Zero()
	defer w1.Zero()
	prover, share, err := spake2p.StartProver(binding, shortProver, shortVerifier, w0, w1)
	requireError(t, err, nil)
	defer prover.Close()
	requireError(t, writePairFrame(conn, shortMessage{Type: "prove", Share: base64url.EncodeToString(share)}), nil)
	challenge, ok := readShortMessage(reader, "verify", 3)
	point, validPoint := decodeSized(challenge.Share, spake2p.PointSize)
	tag, validTag := decodeSized(challenge.Confirmation, spake2p.ConfirmSize)
	if !ok || !validPoint || !validTag {
		t.Fatal("host did not return a confirmation")
	}
	_, key, err := prover.Finish(spake2p.ShareV(point), spake2p.ConfirmV(tag))
	clear(key)
	requireError(t, err, nil)
	requireError(t, conn.Close(), nil)
}
