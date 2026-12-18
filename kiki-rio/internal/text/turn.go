// Package text runs bounded private exchanges for existing Rio callers.
package text

import (
	"context"
	"encoding/json"
	"errors"
	"regexp"
	"strings"
	"sync/atomic"
	"time"
	"unicode/utf8"
)

var (
	ErrUnavailable = errors.New("text model unavailable")
	ErrInvalid     = errors.New("invalid text exchange")
	// A proven request size rejection, before any provider dispatch.
	ErrTooLarge = errors.New("text request too large")
	ErrRevoked  = errors.New("text authority expired")
)

// The caller supplies only eligible messages. Current must be safe on the
// worker and cover the original conversation, binding and any pending state.
type Turn struct {
	Instructions, Input string
	Prior               []Message
	Tool                *Tool
	Current             func() bool
}
type Message struct{ Role, Text string }
type Tool struct {
	Name, Description string
	Parameters        map[string]any
	Validate          func(json.RawMessage) bool
}
type Call struct {
	Name, ID  string
	Arguments json.RawMessage
}
type Reply struct {
	Text string
	Call *Call
	// Continue accepts one authorized result. The continuation cannot call tools.
	Continue func(context.Context, string, string) (Reply, error)
}

type Result struct {
	Call   Call
	Output string
}

type Request struct {
	Instructions string
	Messages     []Message
	Tool         Tool
	Result       *Result
	Current      func() bool
}

// Model converts a request to the provider format and validates the response.
type Model func(context.Context, Request) (Reply, error)

var toolName = regexp.MustCompile(`^[A-Za-z0-9_-]{1,64}$`)

func Bounded(s string) bool {
	return len(s) <= 16000 && utf8.ValidString(s) && !strings.ContainsRune(s, 0) && strings.TrimSpace(s) != ""
}

// Run has no dispatch or history side effects. A proposal is never
// permission. The caller must atomically recheck authority, confirmation,
// state and replay protection before committing any effect.
func (model Model) Run(ctx context.Context, turn Turn) (Reply, error) {
	if model == nil {
		return Reply{}, ErrUnavailable
	}
	if turn.Current == nil || !Bounded(turn.Input) || !Bounded(turn.Instructions) {
		return Reply{}, ErrInvalid
	}
	if len(turn.Prior) > 16 {
		return Reply{}, ErrTooLarge
	}
	req := Request{Instructions: turn.Instructions, Current: func() bool { return ctx.Err() == nil && turn.Current() }}
	size := len(turn.Input)
	for _, m := range turn.Prior {
		size += len(m.Text)
		if size > 32768 {
			return Reply{}, ErrTooLarge
		}
		if !Bounded(m.Text) || (m.Role != "user" && m.Role != "assistant") {
			return Reply{}, ErrInvalid
		}
		req.Messages = append(req.Messages, m)
	}
	req.Messages = append(req.Messages, Message{Role: "user", Text: turn.Input})
	if turn.Tool != nil {
		tool := *turn.Tool
		if !toolName.MatchString(tool.Name) || !Bounded(tool.Description) || tool.Parameters["type"] != "object" || tool.Validate == nil {
			return Reply{}, ErrInvalid
		}
		req.Tool = tool
	}
	return model.exchange(ctx, req)
}

func (model Model) exchange(ctx context.Context, req Request) (Reply, error) {
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	if err := ctx.Err(); err != nil {
		return Reply{}, err
	}
	if !req.Current() {
		return Reply{}, ErrRevoked
	}
	reply, err := model(ctx, req)
	if ctx.Err() != nil {
		return Reply{}, ctx.Err()
	}
	if err != nil {
		return Reply{}, err
	}

	if !req.Current() {
		return Reply{}, ErrRevoked
	}
	if err := ctx.Err(); err != nil {
		return Reply{}, err
	}
	reply.Continue = nil
	if call := reply.Call; call != nil {
		if req.Tool.Validate == nil || call.Name != req.Tool.Name {
			return Reply{}, ErrInvalid
		}
		original := *call
		original.Arguments = append(json.RawMessage(nil), call.Arguments...)
		var used atomic.Bool
		reply.Continue = func(ctx context.Context, callID, result string) (Reply, error) {
			if original.ID != callID || !Bounded(result) || !used.CompareAndSwap(false, true) {
				return Reply{}, ErrInvalid
			}
			req.Result = &Result{Call: original, Output: result}
			req.Tool = Tool{}
			return model.exchange(ctx, req)
		}
	}
	return reply, nil
}
