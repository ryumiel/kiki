package pairing

import (
	"bufio"
	"context"
	"crypto/rand"
	"crypto/tls"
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

const (
	clientSlot      = "client"
	replacementSlot = "client-replacement"
	deviceSlot      = "client-routing-device"
)

func (p Profile) loadClient() (clientRecord, error) {
	return p.loadClientSlot(clientSlot)
}

func (p Profile) loadClientSlot(slot string) (clientRecord, error) {
	var record clientRecord
	raw, err := p.load(slot)
	if err != nil {
		return record, err
	}
	defer clear(raw)
	if json.Unmarshal(raw, &record) != nil || record.Pin == ([32]byte{}) || record.Installation == ([16]byte{}) ||
		record.Credential == ([32]byte{}) || !validAddress(record.Address) ||
		(slot == replacementSlot && !record.Pending) {
		return clientRecord{}, ErrInvalidProfile
	}
	return record, nil
}

func (p Profile) saveClient(slot string, record clientRecord, replace bool) error {
	raw, err := json.Marshal(record)
	if err != nil {
		return ErrInvalidProfile
	}
	defer clear(raw)
	if err := p.save(slot, raw, replace); err != nil {
		return ErrInvalidProfile
	}
	return nil
}

// Called under the client profile lock. The routing ID outlives credentials
// and remains independent of the selected Rio and of display names.
func (p Profile) clientDeviceID() (string, error) {
	bytes, err := p.load(deviceSlot)
	if err == nil {
		if len(bytes) != 16 {
			return "", ErrInvalidProfile
		}
		return base64url.EncodeToString(bytes), nil
	}
	if !errors.Is(err, errSecretAbsent) {
		return "", ErrInvalidProfile
	}
	var id [16]byte
	if _, err := rand.Read(id[:]); err != nil {
		return "", ErrUnavailable
	}
	if err := p.save(deviceSlot, id[:], false); err != nil {
		return "", ErrInvalidProfile
	}
	return base64url.EncodeToString(id[:]), nil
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
	slot, err := p.prepareEnrollment(ctx, address, invite.pin)
	if err != nil || slot == "" {
		return err
	}
	conn, err := dialPinned(ctx, address, invite.pin, devicePairProtocol, pairProtocol)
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
	req := record.request("enroll")
	req.Sequence, req.Secret, req.Device, req.App = strconv.FormatUint(invite.sequence, 10), base64url.EncodeToString(invite.secret[:]), device, app
	if err := p.addDeviceID(conn, &req); err != nil {
		return err
	}
	if err := p.saveClient(slot, record, false); err != nil {
		return err
	}
	if _, err := exchange(ctx, conn, req, ErrInvalidCode); err != nil {
		if errors.Is(err, ErrInvalidCode) && p.remove(slot) != nil {
			return errors.Join(err, ErrInvalidProfile)
		}
		return err
	}
	return p.promoteClient(slot, record)
}

func (p Profile) prepareEnrollment(ctx context.Context, address string, pin [32]byte) (string, error) {
	active, err := p.loadClient()
	if errors.Is(err, errSecretAbsent) {
		return clientSlot, nil
	}
	if err != nil || pin != active.Pin {
		return "", ErrInvalidProfile
	}
	slot, record := clientSlot, active
	if !active.Pending {
		staged, err := p.loadClientSlot(replacementSlot)
		if err == nil {
			if staged.Pin != pin {
				return "", ErrInvalidProfile
			}
			slot, record = replacementSlot, staged
		} else if !errors.Is(err, errSecretAbsent) {
			return "", ErrInvalidProfile
		}
	}
	record.Address = address
	conn, _, err := p.connectRecord(ctx, record, devicePairProtocol, pairProtocol)
	if err == nil {
		_ = conn.Close()
		if slot == clientSlot && !record.Pending && active.Address == address {
			return "", nil
		}
		return "", p.promoteClient(slot, record)
	}
	if !errors.Is(err, ErrCredentialRejected) && !errors.Is(err, ErrReenrollmentRequired) {
		return "", err
	}
	if record.Pending {
		if err := p.remove(slot); err != nil {
			return "", ErrInvalidProfile
		}
		return slot, nil
	}
	return replacementSlot, nil
}

func (p Profile) promoteClient(slot string, record clientRecord) error {
	record.Pending = false
	if err := p.saveClient(clientSlot, record, true); err != nil {
		return err
	}
	if slot == replacementSlot && p.remove(slot) != nil {
		return ErrInvalidProfile
	}
	return nil
}

// Connect reuses the existing installation and enters the authenticated v3
// stream only when the saved Rio key has been verified.
func (p Profile) Connect(ctx context.Context) (net.Conn, error) {
	return p.connect(ctx, devicePairProtocol, pairProtocol)
}

// ConnectSharedConversation requires the shared ALPN while reusing the saved installation.
func (p Profile) ConnectSharedConversation(ctx context.Context) (net.Conn, error) {
	return p.connect(ctx, deviceConversationProtocol, conversationProtocol)
}

func (p Profile) connect(ctx context.Context, protocols ...string) (net.Conn, error) {
	lock, err := p.lockClient()
	if err != nil {
		return nil, err
	}
	defer lock.Close()
	slot := replacementSlot
	record, err := p.loadClientSlot(slot)
	if errors.Is(err, errSecretAbsent) {
		slot = clientSlot
		record, err = p.loadClient()
	}
	if err != nil {
		return nil, ErrInvalidProfile
	}
	conn, reader, err := p.connectRecord(ctx, record, protocols...)
	if err != nil {
		if record.Pending && errors.Is(err, ErrCredentialRejected) && p.remove(slot) != nil {
			return nil, errors.Join(err, ErrInvalidProfile)
		}
		return nil, err
	}
	if record.Pending {
		if err := p.promoteClient(slot, record); err != nil {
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

func (p Profile) connectRecord(ctx context.Context, record clientRecord, protocols ...string) (*tls.Conn, *bufio.Reader, error) {
	conn, err := dialPinned(ctx, record.Address, record.Pin, protocols...)
	if err != nil {
		return nil, nil, err
	}
	req := record.request("reconnect")
	if err := p.addDeviceID(conn, &req); err != nil {
		conn.Close()
		return nil, nil, err
	}
	reader, err := exchange(ctx, conn, req, ErrCredentialRejected)
	if err != nil {
		conn.Close()
		return nil, nil, err
	}
	return conn, reader, nil
}

func (p Profile) addDeviceID(conn *tls.Conn, req *request) error {
	if !deviceAware(conn.ConnectionState().NegotiatedProtocol) {
		return nil
	}
	id, err := p.clientDeviceID()
	if err == nil {
		req.DeviceID = &id
	}
	return err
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
	case "reenrollment_required":
		if req.Type == "reconnect" && req.DeviceID != nil {
			return nil, ErrReenrollmentRequired
		}
		return nil, ErrUnavailable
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
