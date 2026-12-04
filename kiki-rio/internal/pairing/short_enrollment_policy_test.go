//go:build windows || (darwin && cgo)

package pairing

import (
	"context"
	"errors"
	"io"
	"testing"
	"time"

	"github.com/9Reg/spake2p/go"
)

func TestShortCodePolicyBudgetAcrossListeners(t *testing.T) {
	host, first := shortEnrollmentFixture(t)
	other := serveShortEnrollmentFixture(t, host)
	ctx, cancel := context.WithTimeout(context.Background(), 4*handshakeTimeout)
	defer cancel()
	input, err := host.IssueCode()
	requireError(t, err, nil)
	code, err := normalizeShortCode(input)
	requireError(t, err, nil)
	defer clear(code)
	old := shortInstalledCount(t, host)
	open := expectEnrollmentAvailability(t, host, true)

	for _, address := range []string{first, other, first, other} {
		conn, reader, id := shortCandidateConnection(t, ctx, address)
		shortStopBeforeConfirmation(t, conn, reader, host.pin, id, code)
	}

	// With one reservation left, a malformed point keeps discovery open
	// and leaves that reservation available to the next valid proof.
	invalid, reader, _ := shortCandidateConnection(t, ctx, other)
	var share [spake2p.PointSize]byte
	share[0] = 4 // Uncompressed encoding of coordinates outside P-256.
	requireError(t, writePairFrame(invalid, shortMessage{Type: "prove", Share: base64url.EncodeToString(share[:])}), nil)
	_, err = reader.ReadByte()
	requireError(t, err, io.EOF)
	_ = invalid.Close()
	expectEnrollmentInvalidation(t, open, false)
	expectEnrollmentAvailability(t, host, true)

	last, _, err := proveShortHost(ctx, first, code)
	requireError(t, err, nil)
	defer last.Close()
	expectEnrollmentInvalidation(t, open, true)
	expectEnrollmentAvailability(t, host, false)
	excess, _, err := proveShortHost(ctx, other, code)
	if excess != nil {
		_ = excess.Close()
	}
	requireError(t, err, ErrInvalidCode)
	_, err = exchange(ctx, last, syntheticShortRegistration(97), ErrInvalidCode)
	requireError(t, err, nil)
	if shortInstalledCount(t, host) != old+1 {
		t.Fatal("the fifth reserved attempt did not consume the invitation")
	}
}

func TestShortCodePolicyConcurrentSingleConsumption(t *testing.T) {
	host, first := shortEnrollmentFixture(t)
	other := serveShortEnrollmentFixture(t, host)
	ctx, cancel := context.WithTimeout(context.Background(), 3*handshakeTimeout)
	defer cancel()
	input, err := host.IssueCode()
	requireError(t, err, nil)
	code, err := normalizeShortCode(input)
	requireError(t, err, nil)
	defer clear(code)
	old := shortInstalledCount(t, host)

	connFirst, _, err := proveShortHost(ctx, first, code)
	requireError(t, err, nil)
	defer connFirst.Close()
	connOther, _, err := proveShortHost(ctx, other, code)
	requireError(t, err, nil)
	defer connOther.Close()
	start := make(chan struct{})
	outcomes := make(chan error, 2)
	go func() {
		<-start
		_, err := exchange(ctx, connFirst, syntheticShortRegistration(97), ErrInvalidCode)
		outcomes <- err
	}()
	go func() {
		<-start
		_, err := exchange(ctx, connOther, syntheticShortRegistration(98), ErrInvalidCode)
		outcomes <- err
	}()
	close(start)
	accepted := 0
	for range 2 {
		switch err := <-outcomes; {
		case err == nil:
			accepted++
		case errors.Is(err, ErrInvalidCode):
		default:
			t.Fatalf("unexpected concurrent registration outcome: %v", err)
		}
	}
	if accepted != 1 || shortInstalledCount(t, host) != old+1 {
		t.Fatal("concurrent authenticated attempts did not yield exactly one installation")
	}
}

func TestShortCodePolicyExpiryAndReplacementFenceConfirmedSession(t *testing.T) {
	for _, scenario := range []string{"expires at five minutes", "replaced"} {
		t.Run(scenario, func(t *testing.T) {
			host, address := shortEnrollmentFixture(t)
			now := time.Now()
			host.mu.Lock()
			host.store.now = func() time.Time { return now }
			host.mu.Unlock()
			ctx, cancel := context.WithTimeout(context.Background(), 3*handshakeTimeout)
			defer cancel()
			input, err := host.IssueCode()
			requireError(t, err, nil)
			code, err := normalizeShortCode(input)
			requireError(t, err, nil)
			defer clear(code)
			old := shortInstalledCount(t, host)
			conn, _, err := proveShortHost(ctx, address, code)
			requireError(t, err, nil)
			defer conn.Close()

			if scenario == "replaced" {
				_, err := host.IssueCode()
				requireError(t, err, nil)
			} else {
				host.mu.Lock()
				now = now.Add(5 * time.Minute)
				host.mu.Unlock()
			}
			_, err = exchange(ctx, conn, syntheticShortRegistration(99), ErrInvalidCode)
			requireError(t, err, ErrInvalidCode)
			if shortInstalledCount(t, host) != old {
				t.Fatal("invalidated invitation activated a credential")
			}
		})
	}
}

func TestShortCodeUncertainWriteRetiresInvitation(t *testing.T) {
	for _, outcome := range []struct {
		name    string
		applied bool
	}{{"rolled back", false}, {"committed", true}} {
		t.Run(outcome.name, func(t *testing.T) {
			host, address := shortEnrollmentFixture(t)
			ctx, cancel := context.WithTimeout(context.Background(), 3*handshakeTimeout)
			defer cancel()
			input, err := host.IssueCode()
			requireError(t, err, nil)
			code, err := normalizeShortCode(input)
			requireError(t, err, nil)
			defer clear(code)
			conn, _, err := proveShortHost(ctx, address, code)
			requireError(t, err, nil)
			defer conn.Close()

			host.mu.Lock()
			host.store.mu.Lock()
			host.store.backend = ambiguousBackend{host.store.backend, outcome.applied}
			host.store.mu.Unlock()
			host.mu.Unlock()
			staged := syntheticShortRegistration(99)
			_, err = exchange(ctx, conn, staged, ErrInvalidCode)
			requireError(t, err, ErrUnavailable)

			old, _, err := proveShortHost(ctx, address, code)
			if old != nil {
				_ = old.Close()
			}
			requireError(t, err, ErrInvalidCode)
			reconnected, err := dialPinned(ctx, address, host.pin, devicePairProtocol)
			requireError(t, err, nil)
			defer reconnected.Close()
			resume := request{Type: "reconnect", ID: staged.ID, Credential: staged.Credential, DeviceID: staged.DeviceID}
			_, err = exchange(ctx, reconnected, resume, ErrCredentialRejected)
			want := ErrCredentialRejected
			if outcome.applied {
				want = nil
			}
			requireError(t, err, want)
		})
	}
}

func serveShortEnrollmentFixture(t *testing.T, host *Host) string {
	t.Helper()
	ingress := newConversationIngress(t, host)
	go func() {
		for {
			conn, err := ingress.Accept()
			if err != nil {
				return
			}
			_ = conn.Close()
		}
	}()
	return ingress.Addr().String()
}

func syntheticShortRegistration(marker byte) request {
	record := clientRecord{Installation: [16]byte{marker}, Credential: [32]byte{marker}}
	req := record.request("enroll")
	device := [16]byte{marker}
	deviceID := base64url.EncodeToString(device[:])
	req.Device, req.App, req.DeviceID = "Fixture device", "Fixture client", &deviceID
	return req
}
