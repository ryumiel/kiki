package voice

import (
	"context"
	"encoding/json"
	"errors"
	"strings"
	"sync/atomic"
	"time"
	"unicode/utf8"
)

var (
	errTextUnavailable = errors.New("text model unavailable")
	errTextInvalid     = errors.New("invalid text exchange")
	// A proven request size rejection, before any provider dispatch.
	errTextTooLarge = errors.New("text request too large")
	errTextRevoked  = errors.New("text authority expired")
)

// The caller supplies only eligible messages. Current must be safe on the
// worker and cover the original conversation, binding and any pending state.
type textTurn struct {
	Instructions, Input string
	Prior               []textMessage
	Tool                *textTool
	Current             func() bool
}
type textMessage struct{ Role, Text string }
type textTool struct {
	Name, Description string
	Parameters        object
	Validate          func(json.RawMessage) bool
}
type textCall struct {
	Name, ID  string
	Arguments json.RawMessage
}
type textReply struct {
	Text string
	Call *textCall
	// Continue accepts one authorized result. The continuation cannot call tools.
	Continue func(context.Context, string, string) (textReply, error)
}

type textRequest struct {
	instructions  string
	messages      []textMessage
	result, tools []object
	current       func() bool
}
type textModel func(context.Context, textRequest) (object, error)

func boundedText(s string) bool {
	return privateTaskText(s, activityTextArgumentLimit) && strings.TrimSpace(s) != ""
}

// runTextTurn has no dispatch or history side effects. A proposal is never
// permission. The caller must atomically recheck authority, confirmation,
// state and replay protection before committing any effect.
func (s *voiceService) runTextTurn(ctx context.Context, turn textTurn) (textReply, error) {
	model := s.config.textModel
	if model == nil {
		return textReply{}, errTextUnavailable
	}
	if turn.Current == nil || !boundedText(turn.Input) || !boundedText(turn.Instructions) {
		return textReply{}, errTextInvalid
	}
	if len(turn.Prior) > 16 {
		return textReply{}, errTextTooLarge
	}
	req := textRequest{instructions: turn.Instructions, current: func() bool { return ctx.Err() == nil && turn.Current() }, tools: []object{}}
	size := len(turn.Input)
	for _, m := range turn.Prior {
		size += len(m.Text)
		if size > 32768 {
			return textReply{}, errTextTooLarge
		}
		if !boundedText(m.Text) || (m.Role != "user" && m.Role != "assistant") {
			return textReply{}, errTextInvalid
		}
		req.messages = append(req.messages, m)
	}
	req.messages = append(req.messages, textMessage{"user", turn.Input})
	var tool textTool
	if turn.Tool != nil {
		tool = *turn.Tool
		if !capabilityID.MatchString(tool.Name) || !boundedText(tool.Description) || tool.Parameters["type"] != "object" || tool.Validate == nil {
			return textReply{}, errTextInvalid
		}
		req.tools = append(req.tools, object{"type": "function", "name": tool.Name, "description": tool.Description, "parameters": tool.Parameters})
	}
	return model.exchange(ctx, req, tool)
}

func (model textModel) exchange(ctx context.Context, req textRequest, tool textTool) (textReply, error) {
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	if err := ctx.Err(); err != nil {
		return textReply{}, err
	}
	if !req.current() {
		return textReply{}, errTextRevoked
	}
	response, err := model(ctx, req)
	if ctx.Err() != nil {
		return textReply{}, ctx.Err()
	}
	if err != nil {
		return textReply{}, err
	}
	reply, err := decodeTextReply(response, tool)
	if err != nil {
		return textReply{}, err
	}
	if !req.current() {
		return textReply{}, errTextRevoked
	}
	if err := ctx.Err(); err != nil {
		return textReply{}, err
	}
	if call := reply.Call; call != nil {
		name, id, args := call.Name, call.ID, string(call.Arguments)
		var used atomic.Bool
		reply.Continue = func(ctx context.Context, callID, result string) (textReply, error) {
			if id != callID || !boundedText(result) || !used.CompareAndSwap(false, true) {
				return textReply{}, errTextInvalid
			}
			req.result = []object{
				{"type": "function_call", "call_id": id, "name": name, "arguments": args},
				{"type": "function_call_output", "call_id": id, "output": result},
			}
			req.tools = []object{}
			return model.exchange(ctx, req, textTool{})
		}
	}
	return reply, nil
}

func textJSON(raw []byte) bool {
	return len(raw) <= maxLine && utf8.Valid(raw) && json.Valid(raw) && realtimeTranscript(raw).hasPairedSurrogates() && uniqueCapabilityFields(raw)
}

func textID(v any) bool {
	id, _ := v.(string)
	return validRealtimeID(id) && strings.TrimSpace(id) == id && !strings.ContainsAny(id, "\x00\r\n")
}

func decodeTextReply(response object, tool textTool) (textReply, error) {
	output, _ := response["output"].([]any)
	if response["status"] != "completed" || response["error"] != nil || !textID(response["id"]) {
		return textReply{}, errTextInvalid
	}
	var item object
	for _, v := range output {
		part, ok := v.(object)
		if !ok {
			return textReply{}, errTextInvalid
		}
		if status, ok := part["status"]; ok && status != "completed" {
			return textReply{}, errTextInvalid
		}
		if part["type"] == "reasoning" {
			continue
		}
		if item != nil {
			return textReply{}, errTextInvalid
		}
		item = part
	}
	switch item["type"] {
	case "message":
		parts, _ := item["content"].([]any)
		if item["role"] != "assistant" || len(parts) != 1 {
			break
		}
		part, _ := parts[0].(object)
		text, _ := part["text"].(string)
		if (part["type"] == "output_text" || part["type"] == "text") && boundedText(text) {
			return textReply{Text: text}, nil
		}
	case "function_call":
		id, _ := item["call_id"].(string)
		args, _ := item["arguments"].(string)
		raw := json.RawMessage(args)
		if tool.Validate == nil || item["name"] != tool.Name || !textID(id) {
			break
		}
		if boundedText(args) && strings.HasPrefix(strings.TrimSpace(args), "{") && textJSON(raw) && tool.Validate(raw) {
			return textReply{Call: &textCall{Name: tool.Name, ID: id, Arguments: raw}}, nil
		}
	}
	return textReply{}, errTextInvalid
}
