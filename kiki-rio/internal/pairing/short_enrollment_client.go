package pairing

import (
	"bufio"
	"context"
	"crypto/rand"
	"crypto/tls"
	"net"
	"time"

	"github.com/9Reg/spake2p/go"
)

func (p Profile) enrollShort(ctx context.Context, address, input, device, app string) error {
	code, err := normalizeShortCode(input)
	if err != nil {
		return err
	}
	defer clear(code)
	if !validAddress(address) || len(device) == 0 || len(device) > 128 || len(app) == 0 || len(app) > 128 {
		return ErrInvalidProfile
	}
	lock, err := p.lockClient()
	if err != nil {
		return err
	}
	defer lock.Close()

	conn, pin, err := proveShortHost(ctx, address, code)
	if err != nil {
		return err
	}
	defer conn.Close()
	slot, err := p.prepareEnrollment(ctx, address, pin)
	if err != nil || slot == "" {
		return err
	}
	record := clientRecord{Pin: pin, Address: address, Pending: true}
	defer clear(record.Credential[:])
	if _, err := rand.Read(record.Installation[:]); err != nil {
		return ErrUnavailable
	}
	if _, err := rand.Read(record.Credential[:]); err != nil {
		return ErrUnavailable
	}
	deviceID, err := p.clientDeviceID()
	if err != nil {
		return err
	}
	req := record.request("enroll")
	req.Device, req.App, req.DeviceID = device, app, &deviceID
	if err := p.saveClient(slot, record, false); err != nil {
		return err
	}
	if _, err := exchange(ctx, conn, req, ErrInvalidCode); err != nil {
		if err == ErrInvalidCode && p.remove(slot) != nil {
			return ErrInvalidProfile
		}
		return err
	}
	return p.promoteClient(slot, record)
}

func proveShortHost(ctx context.Context, address string, code []byte) (*tls.Conn, [32]byte, error) {
	deadline := time.Now().Add(handshakeTimeout)
	if until, ok := ctx.Deadline(); ok && until.Before(deadline) {
		deadline = until
	}
	config := &tls.Config{
		// TLS proves possession of this provisional leaf. The PAKE authenticates its
		// pin before the caller may use it for credentials or profile persistence.
		InsecureSkipVerify: true,
		MinVersion:         tls.VersionTLS13, MaxVersion: tls.VersionTLS13,
		NextProtos: []string{shortEnrollmentProtocol}, SessionTicketsDisabled: true,
	}
	dialer := tls.Dialer{NetDialer: &net.Dialer{Deadline: deadline}, Config: config}
	raw, err := dialer.DialContext(ctx, "tcp", address)
	if err != nil {
		return nil, [32]byte{}, ErrUnavailable
	}
	conn := raw.(*tls.Conn)
	accepted := false
	defer func() {
		if !accepted {
			_ = conn.Close()
		}
	}()
	tlsState := conn.ConnectionState()
	if len(tlsState.PeerCertificates) == 0 || conn.SetDeadline(deadline) != nil {
		return nil, [32]byte{}, ErrUnavailable
	}
	pin := keyPin(tlsState.PeerCertificates[0])
	reader := bufio.NewReaderSize(conn, frameLimit)
	frame, ok := readShortMessage(reader, "invitation", 2)
	id, valid := decodeSized(frame.Invitation, 16)
	if !ok || !valid {
		return nil, [32]byte{}, ErrInvalidCode
	}
	if err := completeShortProof(conn, reader, tlsState, pin, [16]byte(id), code); err != nil {
		return nil, [32]byte{}, err
	}
	accepted = true
	return conn, pin, nil
}

func completeShortProof(conn net.Conn, reader *bufio.Reader, tlsState tls.ConnectionState, pin [32]byte, id [16]byte, code []byte) error {
	binding, err := shortContext(tlsState, pin, id)
	if err != nil {
		return err
	}
	defer clear(binding)
	w0, w1, err := shortScalars(code, id)
	if err != nil {
		return ErrInvalidCode
	}
	defer w0.Zero()
	defer w1.Zero()
	prover, share, err := spake2p.StartProver(binding, shortProver, shortVerifier, w0, w1)
	if err != nil {
		return ErrInvalidCode
	}
	defer prover.Close()
	if writePairFrame(conn, shortMessage{Type: "prove", Share: base64url.EncodeToString(share)}) != nil {
		return ErrUnavailable
	}
	challenge, ok := readShortMessage(reader, "verify", 3)
	point, validPoint := decodeSized(challenge.Share, spake2p.PointSize)
	tag, validTag := decodeSized(challenge.Confirmation, spake2p.ConfirmSize)
	if !ok || !validPoint || !validTag {
		return ErrInvalidCode
	}
	confirmation, sharedKey, err := prover.Finish(spake2p.ShareV(point), spake2p.ConfirmV(tag))
	clear(sharedKey)
	if err != nil {
		return ErrInvalidCode
	}
	if writePairFrame(conn, shortMessage{Type: "confirm", Confirmation: base64url.EncodeToString(confirmation)}) != nil {
		return ErrUnavailable
	}
	var ack result
	if fields, err := readPairFrame(reader, &ack); err != nil || fields != 2 || ack.Type != "confirm" || ack.Status != "ok" {
		return ErrInvalidCode
	}
	return nil
}
