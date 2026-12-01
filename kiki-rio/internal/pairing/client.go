package pairing

import (
	"bufio"
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"net"
	"strconv"
	"time"
)

// A client's staged profile holds the pin and credential before redemption.
// Only a confirmed enrollment or authenticated reconnect promotes the address.
type clientRecord struct {
	Pin          [32]byte
	Installation [16]byte
	Credential   [32]byte
	Address      string
	Pending      bool
}

func (p Profile) loadClient() (clientRecord, error) {
	var record clientRecord
	raw, err := p.load("client")
	if err != nil {
		return record, err
	}
	defer clear(raw)
	if json.Unmarshal(raw, &record) != nil || record.Pin == ([32]byte{}) || record.Installation == ([16]byte{}) ||
		record.Credential == ([32]byte{}) || !validAddress(record.Address) {
		return clientRecord{}, ErrInvalidProfile
	}
	return record, nil
}

func (p Profile) saveClient(record clientRecord, replace bool) error {
	raw, err := json.Marshal(record)
	if err != nil {
		return ErrInvalidProfile
	}
	defer clear(raw)
	if err := p.save("client", raw, replace); err != nil {
		return ErrInvalidProfile
	}
	return nil
}

// Enroll performs the protected exchange. Reconnection with a staged
// credential can recover a committed enrollment whose reply was lost.
func (p Profile) Enroll(ctx context.Context, address, code, device, app string) error {
	invite, err := decodeCode(code)
	if err != nil {
		return err
	}
	if !validAddress(address) || len(device) == 0 || len(device) > 128 || len(app) == 0 || len(app) > 128 {
		return ErrInvalidProfile
	}
	lock, err := p.lockClient()
	if err != nil {
		return err
	}
	defer lock.Close()
	if _, err := p.loadClient(); !errors.Is(err, errSecretAbsent) {
		return ErrInvalidProfile
	}
	conn, err := dialPinned(ctx, address, invite.pin)
	if err != nil {
		return err
	}
	defer conn.Close()
	record := clientRecord{Pin: invite.pin, Address: address, Pending: true}
	if _, err := rand.Read(record.Installation[:]); err != nil {
		return ErrUnavailable
	}
	if _, err := rand.Read(record.Credential[:]); err != nil {
		return ErrUnavailable
	}
	if err := p.saveClient(record, false); err != nil {
		return err
	}
	req := record.request("enroll")
	req.Sequence, req.Secret, req.Device, req.App = strconv.FormatUint(invite.sequence, 10), base64url.EncodeToString(invite.secret[:]), device, app
	if _, err := exchange(ctx, conn, req, ErrInvalidCode); err != nil {
		if errors.Is(err, ErrInvalidCode) && p.remove("client") != nil {
			return errors.Join(err, ErrInvalidProfile)
		}
		return err
	}
	record.Pending = false
	return p.saveClient(record, true)
}

// Connect reuses the existing installation and enters the authenticated v3
// stream only when the saved Rio key has been verified.
func (p Profile) Connect(ctx context.Context) (net.Conn, error) {
	return p.connect(ctx)
}

// ConnectSharedConversation requires the shared ALPN while reusing the saved installation.
func (p Profile) ConnectSharedConversation(ctx context.Context) (net.Conn, error) {
	return p.connect(ctx, conversationProtocol)
}

func (p Profile) connect(ctx context.Context, protocols ...string) (net.Conn, error) {
	lock, err := p.lockClient()
	if err != nil {
		return nil, err
	}
	defer lock.Close()
	record, err := p.loadClient()
	if err != nil {
		return nil, ErrInvalidProfile
	}
	conn, err := dialPinned(ctx, record.Address, record.Pin, protocols...)
	if err != nil {
		return nil, err
	}
	reader, err := exchange(ctx, conn, record.request("reconnect"), ErrCredentialRejected)
	if err != nil {
		conn.Close()
		if record.Pending && errors.Is(err, ErrCredentialRejected) && p.remove("client") != nil {
			return nil, errors.Join(err, ErrInvalidProfile)
		}
		return nil, err
	}
	if record.Pending {
		record.Pending = false
		if err := p.saveClient(record, true); err != nil {
			conn.Close()
			return nil, err
		}
	}
	if err := conn.SetDeadline(time.Time{}); err != nil {
		conn.Close()
		return nil, ErrUnavailable
	}
	return bufferedConn{Conn: conn, reader: reader, transport: conn.NetConn()}, nil
}

func (record clientRecord) request(op string) request {
	return request{Type: op, ID: base64url.EncodeToString(record.Installation[:]), Credential: base64url.EncodeToString(record.Credential[:])}
}

func exchange(ctx context.Context, conn net.Conn, req request, rejected error) (*bufio.Reader, error) {
	deadline := time.Now().Add(handshakeTimeout)
	if until, ok := ctx.Deadline(); ok && until.Before(deadline) {
		deadline = until
	}
	if ctx.Err() != nil || conn.SetDeadline(deadline) != nil || writePairFrame(conn, req) != nil {
		return nil, ErrUnavailable
	}
	reader := bufio.NewReaderSize(conn, frameLimit)
	var response result
	if fields, err := readPairFrame(reader, &response); err != nil || fields != 2 || response.Type != req.Type {
		return nil, ErrUnavailable
	}
	switch response.Status {
	case "ok":
		return reader, nil
	case "rejected":
		return nil, rejected
	default:
		return nil, ErrUnavailable
	}
}

func validAddress(address string) bool {
	if len(address) == 0 || len(address) > 255 {
		return false
	}
	host, port, err := net.SplitHostPort(address)
	number, portErr := strconv.ParseUint(port, 10, 16)
	return err == nil && host != "" && portErr == nil && number != 0
}
