package pairing

import (
	"bufio"
	"crypto/ecdh"
	"crypto/pbkdf2"
	"crypto/rand"
	"crypto/sha256"
	"crypto/tls"
	"encoding/binary"
	"errors"
	"maps"
	"math"
	"net"
	"strings"
	"time"

	"github.com/9Reg/spake2p/go"
)

const (
	shortEnrollmentProtocol = "kiki-rio-enroll/1"
	shortAlphabet           = "23456789ABCDEFGHJKLMNPQRSTUVWXYZ"
	shortAttempts           = 5
	shortWorkers            = 5
	shortPBKDFIterations    = 100_000
)

var (
	shortProver   = []byte("enrolling-client")
	shortVerifier = []byte("rio-host")
)

type shortInvitation struct {
	id        [16]byte
	w0        *spake2p.W0
	record    *spake2p.L
	expires   time.Time
	remaining int
	timer     *time.Timer
}

type shortMessage struct {
	Type         string `json:"type"`
	Invitation   string `json:"invitation,omitempty"`
	Share        string `json:"share,omitempty"`
	Confirmation string `json:"confirmation,omitempty"`
}

func normalizeShortCode(code string) ([]byte, error) {
	if len(code) == 9 && code[4] == '-' {
		code = code[:4] + code[5:]
	}
	if len(code) != 8 {
		return nil, ErrInvalidCode
	}
	normalized := []byte(code)
	for i, symbol := range normalized {
		if symbol >= 'a' && symbol <= 'z' {
			symbol -= 'a' - 'A'
		}
		if !strings.ContainsRune(shortAlphabet, rune(symbol)) {
			clear(normalized)
			return nil, ErrInvalidCode
		}
		normalized[i] = symbol
	}
	return normalized, nil
}

func shortScalars(code []byte, id [16]byte) (*spake2p.W0, *spake2p.W1, error) {
	password := spake2p.PBKDFInput(code, shortProver, shortVerifier)
	defer clear(password)
	output, err := pbkdf2.Key(sha256.New, string(password), id[:], shortPBKDFIterations, spake2p.PBKDFOutputSize)
	if err != nil {
		return nil, nil, err
	}
	defer clear(output)
	return spake2p.W0W1FromPBKDFOutput(output)
}

func shortContext(tlsState tls.ConnectionState, pin [32]byte, id [16]byte) ([]byte, error) {
	if tlsState.Version != tls.VersionTLS13 || tlsState.DidResume || tlsState.NegotiatedProtocol != shortEnrollmentProtocol {
		return nil, ErrUnavailable
	}
	exporter, err := tlsState.ExportKeyingMaterial("EXPORTER-Channel-Binding", nil, 32)
	if err != nil {
		return nil, ErrUnavailable
	}
	defer clear(exporter)
	var context []byte
	for _, field := range [][]byte{
		[]byte("kiki-rio first enrollment v1"), []byte(shortEnrollmentProtocol),
		[]byte("SPAKE2+-P256-SHA256-HKDF-HMAC"), shortProver, shortVerifier, id[:], exporter, pin[:],
	} {
		context = binary.BigEndian.AppendUint16(context, uint16(len(field)))
		context = append(context, field...)
	}
	return context, nil
}

// The caller owns h.mu. The previous invitation remains usable until a new one is ready.
func (h *Host) issueShortCode() (string, error) {
	var code [8]byte
	defer clear(code[:])
	var id [16]byte
	if _, err := rand.Read(code[:]); err != nil {
		return "", ErrUnavailable
	}
	for i, value := range code {
		code[i] = shortAlphabet[value&31]
	}
	if _, err := rand.Read(id[:]); err != nil {
		return "", ErrUnavailable
	}
	w0, w1, err := shortScalars(code[:], id)
	if err != nil {
		return "", ErrUnavailable
	}
	defer w1.Zero()
	record, err := spake2p.Register(w1)
	if err != nil {
		w0.Zero()
		return "", ErrUnavailable
	}
	invite := &shortInvitation{id: id, w0: w0, record: record, expires: h.store.now().Add(codeLifetime), remaining: shortAttempts}
	invite.timer = time.AfterFunc(codeLifetime, func() { h.expireShortInvitation(invite) })
	h.setShortInvitation(invite)
	return string(code[:4]) + "-" + string(code[4:]), nil
}

func (h *Host) expireShortInvitation(invite *shortInvitation) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.shortInvite == invite {
		h.setShortInvitation(nil)
	}
}

func (h *Host) setShortInvitation(next *shortInvitation) {
	previous := h.shortInvite
	if previous == next {
		return
	}
	if previous != nil {
		previous.timer.Stop()
		previous.w0.Zero()
	}
	h.shortInvite = next
	h.invalidateEnrollmentWatch()
}

func (h *Host) shortEnrollmentOpen() bool {
	invite := h.shortInvite
	return invite != nil && invite.remaining > 0 && h.store.now().Before(invite.expires)
}

func (l *protectedListener) startShortEnrollment(raw net.Conn, conn *tls.Conn) bool {
	l.mu.Lock()
	defer l.mu.Unlock()
	if l.closed || len(l.enrolling) >= shortWorkers {
		return false
	}
	if l.enrolling == nil {
		l.enrolling = make(map[net.Conn]struct{})
	}
	l.enrolling[raw] = struct{}{}
	go func() {
		defer func() {
			_ = raw.Close()
			l.mu.Lock()
			delete(l.enrolling, raw)
			l.mu.Unlock()
		}()
		l.handleShortEnrollment(conn)
	}()
	return true
}

func (l *protectedListener) withShortHost(run func(*Host) string) string {
	return l.ready(func() string {
		l.mu.Lock()
		closed := l.closed
		l.mu.Unlock()
		if closed {
			return "unavailable"
		}
		l.host.mu.Lock()
		defer l.host.mu.Unlock()
		if !l.host.available() {
			return "unavailable"
		}
		return run(l.host)
	})
}

func readShortMessage(reader *bufio.Reader, frameType string, count int) (shortMessage, bool) {
	var frame shortMessage
	fields, err := readPairFrame(reader, &frame)
	return frame, err == nil && fields == count && frame.Type == frameType
}

func (l *protectedListener) acceptShortProof(conn *tls.Conn) (*shortInvitation, *bufio.Reader) {
	var invite *shortInvitation
	status := l.withShortHost(func(h *Host) string {
		invite = h.shortInvite
		if !h.shortEnrollmentOpen() {
			return "rejected"
		}
		return "ok"
	})
	if status != "ok" || writePairFrame(conn, shortMessage{Type: "invitation", Invitation: base64url.EncodeToString(invite.id[:])}) != nil {
		return nil, nil
	}
	reader := bufio.NewReaderSize(conn, frameLimit)
	prover, ok := readShortMessage(reader, "prove", 2)
	point, valid := decodeSized(prover.Share, spake2p.PointSize)
	if !ok || !valid {
		return nil, nil
	}
	// Reject malformed points before reserving a proof attempt.
	if _, err := ecdh.P256().NewPublicKey(point); err != nil {
		return nil, nil
	}
	binding, err := shortContext(conn.ConnectionState(), l.host.pin, invite.id)
	if err != nil {
		return nil, nil
	}
	defer clear(binding)

	var state *spake2p.Verifier
	var shareV spake2p.ShareV
	var confirmV spake2p.ConfirmV
	status = l.withShortHost(func(h *Host) string {
		if h.shortInvite != invite || !h.shortEnrollmentOpen() {
			return "rejected"
		}
		invite.remaining--
		if invite.remaining == 0 {
			h.invalidateEnrollmentWatch()
		}
		state, shareV, confirmV, err = spake2p.RespondVerifier(binding, shortProver, shortVerifier, invite.w0, invite.record, spake2p.ShareP(point))
		if err != nil {
			return "rejected"
		}
		return "ok"
	})
	if status != "ok" {
		return nil, nil
	}
	defer state.Close()
	if writePairFrame(conn, shortMessage{
		Type: "verify", Share: base64url.EncodeToString(shareV), Confirmation: base64url.EncodeToString(confirmV),
	}) != nil {
		return nil, nil
	}

	confirmation, ok := readShortMessage(reader, "confirm", 2)
	tag, valid := decodeSized(confirmation.Confirmation, spake2p.ConfirmSize)
	if !ok || !valid {
		return nil, nil
	}
	sharedKey, err := state.Finish(spake2p.ConfirmP(tag))
	clear(sharedKey)
	if err != nil {
		return nil, nil
	}
	status = l.withShortHost(func(h *Host) string {
		if h.shortInvite != invite || !h.store.now().Before(invite.expires) {
			return "rejected"
		}
		return "ok"
	})
	if writePairFrame(conn, result{Type: "confirm", Status: status}) != nil || status != "ok" {
		return nil, nil
	}

	return invite, reader
}

func (l *protectedListener) handleShortEnrollment(conn *tls.Conn) {
	invite, reader := l.acceptShortProof(conn)
	if invite == nil {
		return
	}

	var req request
	fields, err := readPairFrame(reader, &req)
	if err != nil || fields != 6 || req.Type != "enroll" || req.Sequence != "" || req.Secret != "" || req.DeviceID == nil {
		return
	}
	status := l.withShortHost(func(h *Host) string {
		return h.commitShortEnrollment(invite, req)
	})
	_ = writePairFrame(conn, result{Type: "enroll", Status: status})
}

// The caller owns h.mu. The in-memory invitation is fenced until the durable
// write resolves, so two authenticated sessions cannot register the same grant.
func (h *Host) commitShortEnrollment(invite *shortInvitation, req request) string {
	if h.shortInvite != invite || !h.store.now().Before(invite.expires) ||
		!ValidInstallationID(req.ID) || len(req.Device) == 0 || len(req.Device) > 128 ||
		len(req.App) == 0 || len(req.App) > 128 {
		return "rejected"
	}
	credential, credentialOK := decodeSized(req.Credential, 32)
	defer clear(credential)
	device, deviceOK := decodeSized(*req.DeviceID, 16)
	if !credentialOK || !deviceOK {
		return "rejected"
	}
	record := installation{DeviceName: req.Device, AppName: req.App, Verifier: proof("installation", credential),
		RoutingDevice: routingDeviceID{Value: [16]byte(device), Present: true}}
	if !validInstallation(req.ID, record) {
		return "rejected"
	}

	s := h.store
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, exists := s.state.Installations[req.ID]; exists {
		return "rejected"
	}
	if s.pending != nil || s.state.Sequence == math.MaxUint64 {
		return "unavailable"
	}
	next := s.state
	next.Sequence++
	next.Active = nil
	next.Installations = maps.Clone(s.state.Installations)
	record.Generation = next.Sequence
	next.Installations[req.ID] = record
	err := s.commit(next, func() error {
		if !s.now().Before(invite.expires) {
			return errRejected
		}
		return nil
	})
	if err == nil || errors.Is(err, errCommitUnknown) {
		h.setShortInvitation(nil)
	}
	if errors.Is(err, errRejected) {
		return "rejected"
	}
	if err != nil {
		return "unavailable"
	}
	return "ok"
}
