package coremodule

import (
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"net/http"
	"strings"
	"time"

	"github.com/coder/websocket"

	"github.com/ryumiel/kiki/kiki-rio/internal/corewire"
)

const ManualAuthDomain = corewire.ManualAuthDomain

// Manual owns the configured loopback Core endpoints and the credential.
// It authenticates legacy voice peers and never hands the secret to them.
type Manual struct {
	control, state, token string
	client, stream        *http.Client
}

// NewManual selects the direct transport, independently of any supervisor.
func NewManual(control, state, token string, timeout time.Duration) (*Manual, error) {
	wsURL, wsErr := Endpoint(control, "ws", false)
	httpURL, httpErr := Endpoint(state, "http", false)
	if wsErr != nil || httpErr != nil || wsURL.Hostname() != httpURL.Hostname() || strings.TrimSpace(token) == "" {
		return nil, errors.New("DCS requires explicit loopback Core endpoints on one host and an IPC token")
	}
	client, stream := HTTPClients(timeout)
	return &Manual{control: wsURL.String(), state: strings.TrimSuffix(httpURL.String(), "/"), token: token, client: client, stream: stream}, nil
}

func (m *Manual) ReadJSON(ctx context.Context, path string, request map[string]any, limit int64, result any) error {
	return ReadJSON(ctx, m.client, m.state, m.token, path, request, limit, result)
}

func (m *Manual) OpenContextStream(ctx context.Context) (*http.Response, error) {
	return OpenContextStream(ctx, m.stream, m.state, m.token)
}

func (m *Manual) Connect(ctx context.Context, readLimit int64) (*websocket.Conn, error) {
	return RetryConnect(ctx, func(ctx context.Context) (*websocket.Conn, error) {
		return Connect(ctx, m.client, m.control, m.token, readLimit)
	})
}

func (m *Manual) VerifyProof(nonce []byte, proof string) bool {
	return ProofVerifier(m.token)(nonce, proof)
}

func ProofVerifier(token string) func([]byte, string) bool {
	return func(nonce []byte, proof string) bool {
		decoded, err := hex.DecodeString(proof)
		mac := hmac.New(sha256.New, []byte(token))
		_, _ = mac.Write([]byte(ManualAuthDomain))
		_, _ = mac.Write(nonce)
		return err == nil && hmac.Equal(decoded, mac.Sum(nil))
	}
}
