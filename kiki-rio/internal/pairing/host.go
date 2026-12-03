package pairing

import (
	"bufio"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/subtle"
	"crypto/tls"
	"crypto/x509"
	"errors"
	"math/big"
	"net"
	"os"
	"path/filepath"
	"strconv"
	"sync"
	"time"

	bolt "go.etcd.io/bbolt"
)

const (
	hostInitializing byte = 1
	hostReady        byte = 2
)

// Host owns the pairing DB and identity for one managed Rio profile.
type Host struct {
	mu                sync.Mutex
	store             *store
	db                *bolt.DB
	path              string
	pin               [32]byte
	tls               *tls.Config
	connections       map[EnrollmentRef]map[*installationConn]struct{}
	revocations       map[EnrollmentRef]chan struct{}
	coreGrants        map[EnrollmentRef]*coreGrantLease
	pendingRevocation *EnrollmentRef
	lanWriteUnknown   bool

	confirmationWriteUnknown bool
	confirmationClaim        commandConfirmationClaim
}

func OpenHost(profile Profile) (*Host, error) {
	key, keyErr := profile.load("host")
	path := filepath.Join(profile.directory, "pairing.db")
	info, fileErr := os.Lstat(path)
	missing := errors.Is(fileErr, os.ErrNotExist)
	if errors.Is(keyErr, errSecretAbsent) && missing {
		key = make([]byte, 1+ed25519.SeedSize)
		key[0] = hostInitializing
		if _, err := rand.Read(key[1:]); err != nil {
			return nil, ErrUnavailable
		}
		if err := profile.save("host", key, false); err != nil {
			return nil, ErrInvalidProfile
		}
		keyErr = nil
	}
	defer clear(key)
	if keyErr != nil || len(key) != 1+ed25519.SeedSize || (key[0] != hostInitializing && key[0] != hostReady) {
		return nil, ErrInvalidProfile
	}
	if missing && key[0] == hostInitializing {
		if err := initializePairingDB(path); err != nil {
			return nil, ErrInvalidProfile
		}
	} else if fileErr != nil || !info.Mode().IsRegular() || info.Size() == 0 {
		return nil, ErrInvalidProfile
	}
	cert, pin, err := hostCertificate(key[1:])
	if err != nil {
		return nil, ErrInvalidProfile
	}
	db, err := openPairingDB(path)
	if err != nil {
		return nil, ErrInvalidProfile
	}
	s, err := openStore(boltBackend{db}, time.Now)
	if err == nil && key[0] == hostInitializing {
		if s.state.Sequence != 0 || len(s.state.Installations) != 0 {
			err = ErrInvalidProfile
		} else {
			// No code or installation can exist before readiness is durable.
			key[0] = hostReady
			err = profile.save("host", key, true)
		}
	}
	if err != nil {
		_ = db.Close()
		return nil, ErrInvalidProfile
	}
	return &Host{store: s, db: db, path: path, pin: pin, tls: hostTLSConfig(cert)}, nil
}

func hostTLSConfig(cert tls.Certificate) *tls.Config {
	return &tls.Config{
		Certificates: []tls.Certificate{cert}, MinVersion: tls.VersionTLS13, MaxVersion: tls.VersionTLS13,
		NextProtos: []string{deviceConversationProtocol, devicePairProtocol, conversationProtocol, pairProtocol}, SessionTicketsDisabled: true,
	}
}

func initializePairingDB(path string) error {
	file, err := os.CreateTemp(filepath.Dir(path), "initializing-*.db")
	if err != nil {
		return err
	}
	defer os.Remove(file.Name())
	if err := file.Close(); err != nil {
		return err
	}
	db, err := openPairingDB(file.Name())
	if err != nil {
		return err
	}
	err = db.Update(func(tx *bolt.Tx) error {
		bucket, err := tx.CreateBucket([]byte(snapshotBucket))
		if err != nil {
			return err
		}
		return putSnapshot(bucket, snapshot{Installations: make(map[string]installation)})
	})
	if err := errors.Join(err, db.Close()); err != nil {
		return err
	}
	return os.Rename(file.Name(), path)
}

func openPairingDB(path string) (*bolt.DB, error) {
	return bolt.Open(path, 0600, &bolt.Options{Timeout: time.Second})
}

func hostCertificate(seed []byte) (tls.Certificate, [32]byte, error) {
	key := ed25519.NewKeyFromSeed(seed)
	now := time.Now()
	template := &x509.Certificate{SerialNumber: big.NewInt(1), NotBefore: now.Add(-time.Hour), NotAfter: now.Add(24 * time.Hour),
		KeyUsage: x509.KeyUsageDigitalSignature, ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth}}
	der, err := x509.CreateCertificate(rand.Reader, template, template, key.Public(), key)
	if err != nil {
		return tls.Certificate{}, [32]byte{}, err
	}
	leaf, err := x509.ParseCertificate(der)
	if err != nil {
		return tls.Certificate{}, [32]byte{}, err
	}
	return tls.Certificate{Certificate: [][]byte{der}, PrivateKey: key, Leaf: leaf}, keyPin(leaf), nil
}

func (h *Host) IssueCode() (string, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if !h.available() {
		return "", ErrUnavailable
	}
	i := invitation{pin: h.pin}
	if _, err := rand.Read(i.secret[:]); err != nil {
		return "", ErrUnavailable
	}
	var err error
	i.sequence, err = h.store.issue(proof("code", i.secret[:]))
	if err != nil {
		return "", ErrUnavailable
	}
	return i.encode(), nil
}

// Resolve an uncertain write before accepting new work, never replaying it.
func (h *Host) available() bool {
	if h.db == nil {
		return false
	}
	if h.store.pending == nil && !h.lanWriteUnknown && !h.confirmationWriteUnknown {
		return true
	}
	if err := h.db.Close(); err != nil {
		h.db = nil
		return false
	}
	h.db = nil
	info, err := os.Lstat(h.path)
	if err != nil || !info.Mode().IsRegular() || info.Size() == 0 {
		return false
	}
	db, err := openPairingDB(h.path)
	if err != nil {
		return false
	}
	if err := h.store.reopen(boltBackend{db}); err != nil {
		_ = db.Close()
		return false
	}
	h.db = db
	if ref := h.pendingRevocation; ref != nil {
		record, exists := h.store.state.Installations[ref.installation]
		if !exists || record.Generation != ref.generation {
			h.confirmRevocation(*ref)
		}
		h.pendingRevocation = nil
	}
	h.lanWriteUnknown = false
	h.confirmationWriteUnknown = false
	return true
}

func (h *Host) Close() error {
	h.mu.Lock()
	defer h.mu.Unlock()
	for id := range h.connections {
		h.disconnect(id)
	}
	if h.db == nil {
		return nil
	}
	err := h.db.Close()
	h.db = nil
	return err
}

func (h *Host) admit(req request, conn *installationConn) string {
	if !conn.deviceAware || req.DeviceID == nil {
		return "rejected"
	}
	deviceBytes, validDevice := decodeSized(*req.DeviceID, 16)
	if !ValidInstallationID(req.ID) || !validDevice {
		return "rejected"
	}
	credential, validCredential := decodeSized(req.Credential, 32)
	if !validCredential {
		return "rejected"
	}
	device := routingDeviceID{Value: [16]byte(deviceBytes), Present: true}
	verifier := proof("installation", credential)
	clear(credential)
	h.mu.Lock()
	defer h.mu.Unlock()
	if !h.available() {
		return "unavailable"
	}
	switch req.Type {
	case "enroll":
		sequence, err := strconv.ParseUint(req.Sequence, 10, 64)
		secret, validSecret := decodeSized(req.Secret, 16)
		if err != nil || !validSecret || strconv.FormatUint(sequence, 10) != req.Sequence ||
			len(req.Device) == 0 || len(req.Device) > 128 || len(req.App) == 0 || len(req.App) > 128 {
			return "rejected"
		}
		codeProof := proof("code", secret)
		clear(secret)
		err = h.store.redeem(sequence, codeProof, req.ID, installation{
			DeviceName: req.Device, AppName: req.App, Verifier: verifier, RoutingDevice: device,
		})
		if errors.Is(err, errRejected) {
			return "rejected"
		}
		if err != nil {
			return "unavailable"
		}
	case "reconnect":
		record, ok := h.store.state.Installations[req.ID]
		if !ok || req.Sequence != "" || req.Secret != "" || req.Device != "" || req.App != "" ||
			subtle.ConstantTimeCompare(record.Verifier[:], verifier[:]) != 1 {
			return "rejected"
		}
		if !record.RoutingDevice.Present {
			return "reenrollment_required"
		}
		if record.RoutingDevice != device {
			return "rejected"
		}
		ref := EnrollmentRef{req.ID, record.Generation}
		conn.identity = h.enrollmentIdentity(ref, record.RoutingDevice)
		conn.appName, conn.deviceName = record.AppName, record.DeviceName
		if conn.shared && record.CoreRelay {
			conn.coreGrant = h.coreGrantForEnrollment(ref)
		}
	default:
		return "rejected"
	}
	h.track(EnrollmentRef{req.ID, h.store.state.Installations[req.ID].Generation}, conn)
	return "ok"
}

type protectedListener struct {
	net.Listener
	host    *Host
	ready   func(func() string) string
	mu      sync.Mutex
	pending net.Conn
	closed  bool
}

// Protect presents one versioned pairing stream before handing authenticated
// reconnects to the existing managed voice listener.
func (h *Host) Protect(listener net.Listener, ready func(func() string) string) *protectedListener {
	return &protectedListener{Listener: listener, host: h, ready: ready}
}

func (l *protectedListener) Accept() (net.Conn, error) {
	for {
		conn, err := l.Listener.Accept()
		if err != nil {
			return nil, err
		}
		l.mu.Lock()
		if l.closed {
			l.mu.Unlock()
			conn.Close()
			return nil, net.ErrClosed
		}
		l.pending = conn
		l.mu.Unlock()
		admitted := l.authenticate(conn)
		l.mu.Lock()
		l.pending = nil
		closed := l.closed
		l.mu.Unlock()
		if admitted != nil && !closed {
			return admitted, nil
		}
		if admitted != nil {
			_ = admitted.Close()
		} else {
			_ = conn.Close()
		}
	}
}

func (l *protectedListener) Close() error {
	l.mu.Lock()
	l.closed = true
	if l.pending != nil {
		_ = l.pending.Close()
	}
	l.mu.Unlock()
	return l.Listener.Close()
}

func (l *protectedListener) authenticate(conn net.Conn) net.Conn {
	if conn.SetDeadline(time.Now().Add(handshakeTimeout)) != nil {
		return nil
	}
	protected := tls.Server(conn, l.host.tls)
	if protected.Handshake() != nil {
		return nil
	}
	state := protected.ConnectionState()
	protocol := state.NegotiatedProtocol
	aware := deviceAware(protocol)
	shared := protocol == conversationProtocol || protocol == deviceConversationProtocol
	if (!aware && !shared && protocol != pairProtocol) || state.DidResume {
		return nil
	}
	reader := bufio.NewReaderSize(protected, frameLimit)
	var req request
	fields, err := readPairFrame(reader, &req)
	if err != nil || (req.DeviceID != nil) != aware {
		return nil
	}
	deviceFields := 0
	if aware {
		deviceFields = 1
	}
	switch req.Type {
	case "enroll":
		if fields != 7+deviceFields {
			return nil
		}
	case "reconnect":
		if fields != 3+deviceFields {
			return nil
		}
	default:
		return nil
	}
	client := &installationConn{
		bufferedConn: bufferedConn{Conn: protected, reader: reader, transport: conn},
		host:         l.host,
		listener:     l,
		shared:       shared,
		deviceAware:  aware,
	}
	status := l.ready(func() string { return l.host.admit(req, client) })
	if writePairFrame(client, result{Type: req.Type, Status: status}) != nil || status != "ok" || req.Type != "reconnect" {
		if status == "ok" {
			_ = client.Close()
		}
		return nil
	}
	if protected.SetDeadline(time.Time{}) != nil {
		_ = client.Close()
		return nil
	}
	return client
}
