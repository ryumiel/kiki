// Package coremodule owns the direct Core state and control transport.
package coremodule

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"strings"
	"time"

	"github.com/coder/websocket"
)

const coreVersion = "0.1.0"

func HTTPClients(timeout time.Duration) (*http.Client, *http.Client) {
	client := &http.Client{
		Timeout: timeout,
		CheckRedirect: func(*http.Request, []*http.Request) error {
			return http.ErrUseLastResponse
		},
	}
	stream := *client
	stream.Timeout = 0
	transport := http.DefaultTransport.(*http.Transport).Clone()
	transport.ResponseHeaderTimeout = timeout
	stream.Transport = transport
	return client, &stream
}

func Endpoint(raw, scheme string, supervised bool) (*url.URL, error) {
	u, err := url.Parse(raw)
	if err != nil || u.Scheme != scheme || u.Port() == "" ||
		u.User != nil || u.RawQuery != "" || u.Fragment != "" || (u.Path != "" && u.Path != "/") {
		return nil, errors.New("invalid Core endpoint")
	}
	ip := net.ParseIP(u.Hostname())
	valid := ip.IsLoopback()
	if supervised {
		valid = !strings.Contains(u.Hostname(), ":") && ip.To4() != nil && (valid || ip.IsGlobalUnicast() || ip.IsLinkLocalUnicast())
	}
	if !valid {
		return nil, errors.New("invalid Core endpoint address")
	}
	return u, nil
}

func ReadJSON(ctx context.Context, client *http.Client, state, credential, path string, request map[string]any, limit int64, result any) error {
	method := http.MethodGet
	var body io.Reader
	if request != nil {
		raw, err := json.Marshal(request)
		if err != nil {
			return err
		}
		body = bytes.NewReader(raw)
		method = http.MethodPost
	}
	req, err := http.NewRequestWithContext(ctx, method, state+path, body)
	if err != nil {
		return err
	}
	req.Header.Set("Authorization", "Bearer "+credential)
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	response, err := client.Do(req)
	if err != nil {
		return err
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK {
		var envelope struct {
			Error struct {
				Code string `json:"code"`
			} `json:"error"`
		}
		_ = json.NewDecoder(io.LimitReader(response.Body, 8192)).Decode(&envelope)
		return HTTPError{Status: HTTPStatus(response.StatusCode), Code: envelope.Error.Code}
	}
	data, err := io.ReadAll(io.LimitReader(response.Body, limit+1))
	if err != nil || int64(len(data)) > limit || json.Unmarshal(data, result) != nil {
		return errors.New("invalid Core state")
	}
	return nil
}

type HTTPStatus int

func (s HTTPStatus) Error() string { return fmt.Sprintf("Core returned HTTP %d", int(s)) }

type HTTPError struct {
	Status HTTPStatus
	Code   string
}

func (e HTTPError) Error() string        { return e.Status.Error() }
func (e HTTPError) Is(target error) bool { return target == e.Status }

func Connect(ctx context.Context, client *http.Client, endpoint, token string, readLimit int64) (*websocket.Conn, error) {
	conn, _, err := websocket.Dial(ctx, endpoint, &websocket.DialOptions{HTTPClient: client})
	if err != nil {
		return nil, err
	}
	conn.SetReadLimit(readLimit)
	fail := func() (*websocket.Conn, error) {
		conn.CloseNow()
		return nil, errors.New("Core handshake unavailable")
	}
	if writeJSONMessage(ctx, conn, map[string]any{"type": "handshake", "version": coreVersion, "role": "rio", "auth_token": token}) != nil {
		return fail()
	}
	hello, err := coreRead(ctx, conn)
	if err != nil || hello["type"] != "handshake" || hello["role"] != "core" || hello["version"] != coreVersion {
		return fail()
	}
	probe := time.Now().UTC().Format(time.RFC3339Nano)
	if writeJSONMessage(ctx, conn, map[string]any{"type": "health", "timestamp": probe}) != nil {
		return fail()
	}
	for {
		ack, err := coreRead(ctx, conn)
		if err != nil || ack["type"] == "shutdown" {
			return fail()
		}
		if ack["type"] == "health_ack" && ack["timestamp"] == probe {
			return conn, nil
		}
	}
}

func writeJSONMessage(ctx context.Context, conn *websocket.Conn, message map[string]any) error {
	raw, err := json.Marshal(message)
	if err != nil {
		return err
	}
	return conn.Write(ctx, websocket.MessageText, raw)
}

func coreRead(ctx context.Context, conn *websocket.Conn) (map[string]any, error) {
	kind, raw, err := conn.Read(ctx)
	if err != nil {
		return nil, err
	}
	var message map[string]any
	if kind != websocket.MessageText || json.Unmarshal(raw, &message) != nil || message == nil {
		return nil, errors.New("invalid Core message")
	}
	return message, nil
}

func OpenContextStream(ctx context.Context, client *http.Client, state, credential string) (*http.Response, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, state+"/v1/stream?subscribe=context", nil)
	if err != nil {
		return nil, err
	}
	req.Header.Set("Authorization", "Bearer "+credential)
	req.Header.Set("Accept", "text/event-stream")
	return client.Do(req)
}

func RetryConnect(ctx context.Context, dial func(context.Context) (*websocket.Conn, error)) (*websocket.Conn, error) {
	// Core admits one control connection. Its old lease can still be retiring.
	for attempt := 0; ; attempt++ {
		conn, err := dial(ctx)
		if err == nil || attempt == 3 || ctx.Err() != nil {
			return conn, err
		}
		delay := time.NewTimer(time.Duration(attempt+1) * 20 * time.Millisecond)
		select {
		case <-ctx.Done():
			delay.Stop()
			return nil, ctx.Err()
		case <-delay.C:
		}
	}
}
