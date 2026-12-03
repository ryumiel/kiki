package pairing

import (
	"bufio"
	"bytes"
	"context"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"encoding/base64"
	"encoding/json"
	"errors"
	"io"
	"net"
	"slices"
	"strings"
	"time"
	"unicode/utf8"
)

const (
	pairProtocol               = "kiki-rio-pair/1"
	conversationProtocol       = "kiki-rio-pair/1+conversation/1"
	devicePairProtocol         = "kiki-rio-pair/2"
	deviceConversationProtocol = "kiki-rio-pair/2+conversation/1"
	frameLimit                 = 4096
	handshakeTimeout           = 5 * time.Second
)

var (
	ErrIdentityChanged      = errors.New("Rio identity changed; pair again")
	ErrInvalidCode          = errors.New("invalid or expired Rio pairing code")
	ErrCredentialRejected   = errors.New("Rio pairing credential rejected; pair again")
	ErrReenrollmentRequired = errors.New("Rio requires a fresh pairing code for this installation")
	ErrUnavailable          = errors.New("Rio pairing is unavailable")
	ErrInvalidProfile       = errors.New("invalid or unavailable Rio pairing profile")
)

var base64url = base64.RawURLEncoding.Strict()

func proof(label string, secret []byte) verifier {
	hash := sha256.New()
	hash.Write([]byte(label))
	hash.Write([]byte{0})
	hash.Write(secret)
	return verifier(hash.Sum(nil))
}

type request struct {
	Type       string  `json:"type"`
	ID         string  `json:"installation"`
	Credential string  `json:"credential"`
	Sequence   string  `json:"sequence,omitempty"`
	Secret     string  `json:"secret,omitempty"`
	Device     string  `json:"device,omitempty"`
	App        string  `json:"app,omitempty"`
	DeviceID   *string `json:"deviceid,omitempty"`
}

func deviceAware(protocol string) bool {
	return protocol == devicePairProtocol || protocol == deviceConversationProtocol
}

type result struct {
	Type   string `json:"type"`
	Status string `json:"status"`
}

func readPairFrame(r *bufio.Reader, dst any) (int, error) {
	line, err := r.ReadSlice('\n')
	if err != nil || len(line) > frameLimit || !utf8.Valid(line) {
		return 0, ErrUnavailable
	}
	// Reject ambiguous duplicate keys and non-object payloads before decoding.
	check := json.NewDecoder(bytes.NewReader(line))
	if start, err := check.Token(); err != nil || start != json.Delim('{') {
		return 0, ErrUnavailable
	}
	keys := map[string]bool{}
	for check.More() {
		token, err := check.Token()
		key, ok := token.(string)
		// encoding/json also folds non-ASCII names to ASCII struct tags.
		// The wire schema declares only lowercase ASCII field names.
		if err != nil || !ok || strings.ContainsFunc(key, func(r rune) bool { return r < 'a' || r > 'z' }) || keys[key] {
			return 0, ErrUnavailable
		}
		var raw json.RawMessage
		if check.Decode(&raw) != nil || bytes.Equal(raw, []byte("null")) {
			return 0, ErrUnavailable
		}
		keys[key] = true
	}
	decoder := json.NewDecoder(bytes.NewReader(line))
	decoder.DisallowUnknownFields()
	if decoder.Decode(dst) != nil || !errors.Is(decoder.Decode(new(any)), io.EOF) {
		return 0, ErrUnavailable
	}
	return len(keys), nil
}

func writePairFrame(w io.Writer, value any) error {
	line, err := json.Marshal(value)
	if err != nil || len(line) >= frameLimit {
		return ErrUnavailable
	}
	data := append(line, '\n')
	if n, err := w.Write(data); err != nil || n != len(data) {
		return ErrUnavailable
	}
	return nil
}

func decodeSized(s string, length int) ([]byte, bool) {
	if len(s) != base64url.EncodedLen(length) {
		return nil, false
	}
	data, err := base64url.DecodeString(s)
	return data, err == nil && len(data) == length && base64url.EncodeToString(data) == s
}

func keyPin(cert *x509.Certificate) [32]byte {
	return sha256.Sum256(cert.RawSubjectPublicKeyInfo)
}

func dialPinned(ctx context.Context, address string, pin [32]byte, protocols ...string) (*tls.Conn, error) {
	if len(protocols) == 0 {
		protocols = []string{pairProtocol}
	}
	ctx, cancel := context.WithTimeout(ctx, handshakeTimeout)
	defer cancel()
	dialer := tls.Dialer{Config: &tls.Config{
		MinVersion: tls.VersionTLS13,
		MaxVersion: tls.VersionTLS13,
		NextProtos: protocols,
		// The out-of-band pin replaces platform CA and address verification.
		// TLS still verifies CertificateVerify before DialContext can succeed.
		InsecureSkipVerify: true,
		VerifyConnection: func(state tls.ConnectionState) error {
			if len(state.PeerCertificates) != 1 || keyPin(state.PeerCertificates[0]) != pin {
				return ErrIdentityChanged
			}
			if !slices.Contains(protocols, state.NegotiatedProtocol) || state.DidResume {
				return ErrUnavailable
			}
			return nil
		},
	}}
	conn, err := dialer.DialContext(ctx, "tcp", address)
	if errors.Is(err, ErrIdentityChanged) {
		return nil, ErrIdentityChanged
	}
	if err != nil {
		return nil, ErrUnavailable
	}
	return conn.(*tls.Conn), nil
}

type bufferedConn struct {
	net.Conn
	reader    *bufio.Reader
	transport net.Conn
}

func (c bufferedConn) Read(p []byte) (int, error) {
	return c.reader.Read(p)
}

func (c bufferedConn) Close() error {
	// The voice stream terminates on complete LF-delimited frames. Close the
	// transport even if the peer has already gone away and cannot read an alert.
	return c.transport.Close()
}
