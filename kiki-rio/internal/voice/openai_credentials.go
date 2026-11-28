package voice

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"time"
	"unicode/utf8"
)

const (
	maxPersonalSourceBytes = 64 * 1024
	maxPersonalTokenBytes  = 8192
)

var errPersonalSource = errors.New("openai personal source unavailable")

func validPersonalToken(token string) bool {
	if len(token) == 0 || len(token) > maxPersonalTokenBytes {
		return false
	}
	payload := false
	padding := false
	for _, ch := range token {
		if ch == '=' {
			padding = true
			continue
		}
		if padding || !(ch >= 'a' && ch <= 'z' || ch >= 'A' && ch <= 'Z' ||
			ch >= '0' && ch <= '9' || ch == '.' || ch == '_' || ch == '~' ||
			ch == '+' || ch == '/' || ch == '-') {
			return false
		}
		payload = true
	}
	return payload
}

func decodePersonalSource(raw []byte) (string, error) {
	var source, tokens map[string]json.RawMessage
	var token string
	if len(raw) > maxPersonalSourceBytes || !utf8.Valid(raw) ||
		json.Unmarshal(raw, &source) != nil || json.Unmarshal(source["tokens"], &tokens) != nil ||
		json.Unmarshal(tokens["access_token"], &token) != nil || !validPersonalToken(token) {
		return "", errPersonalSource
	}
	return token, nil
}

type sourceOutput struct {
	buf   bytes.Buffer
	limit int
}

func (o *sourceOutput) Write(p []byte) (int, error) {
	if len(p) > o.limit-o.buf.Len() {
		return 0, errPersonalSource
	}
	return o.buf.Write(p)
}

type sourceReader func(context.Context, string) (string, error)

type personalSource struct {
	read sourceReader
	slot chan struct{}
}

func (s personalSource) load(ctx context.Context, path string) (string, error) {
	if path == "" || setupExpiredAt(ctx, time.Now()) {
		return "", errPersonalSource
	}
	// Separate the one native read that may resist cancellation from the
	// tracked setup worker. A retired read can only return to its own bridge.
	select {
	case s.slot <- struct{}{}:
	default:
		return "", errPersonalSource
	}
	type result struct {
		token string
		err   error
	}
	resultReady := make(chan result, 1)
	go func() {
		if setupExpiredAt(ctx, time.Now()) {
			<-s.slot
			return
		}
		token, err := s.read(ctx, path)
		<-s.slot
		if !setupExpiredAt(ctx, time.Now()) {
			resultReady <- result{token, err}
		}
	}()
	select {
	case <-ctx.Done():
		return "", errPersonalSource
	case r := <-resultReady:
		if r.err != nil || setupExpiredAt(ctx, time.Now()) || !validPersonalToken(r.token) {
			return "", errPersonalSource
		}
		return r.token, nil
	}
}
