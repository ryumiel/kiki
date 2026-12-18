package voice

import (
	"context"
	"encoding/json"
	"strings"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/text"
)

type textTurn = text.Turn
type textTool = text.Tool
type textCall = text.Call
type textReply = text.Reply
type textMessage = text.Message

var errTextInvalid = text.ErrInvalid
var errTextUnavailable = text.ErrUnavailable
var errTextTooLarge = text.ErrTooLarge
var errTextRevoked = text.ErrRevoked

type textRequest struct {
	instructions  string
	messages      []textMessage
	result, tools []object
	current       func() bool
}
type textModel func(context.Context, textRequest) (object, error)

func (model textModel) runTextTurn(ctx context.Context, turn textTurn) (textReply, error) {
	if model == nil {
		return textReply{}, errTextUnavailable
	}
	return text.Model(model.exchange).Run(ctx, turn)
}

func (model textModel) exchange(ctx context.Context, input text.Request) (textReply, error) {
	req := textRequest{instructions: input.Instructions, messages: input.Messages, current: input.Current, tools: []object{}}
	if tool := input.Tool; tool.Validate != nil {
		req.tools = append(req.tools, object{"type": "function", "name": tool.Name, "description": tool.Description, "parameters": tool.Parameters})
	}
	if result := input.Result; result != nil {
		call := result.Call
		req.result = []object{
			{"type": "function_call", "call_id": call.ID, "name": call.Name, "arguments": string(call.Arguments)},
			{"type": "function_call_output", "call_id": call.ID, "output": result.Output},
		}
	}
	response, err := model(ctx, req)
	if err != nil {
		return textReply{}, err
	}
	return decodeTextReply(response, input.Tool)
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
		content, _ := part["text"].(string)
		if (part["type"] == "output_text" || part["type"] == "text") && text.Bounded(content) {
			return textReply{Text: content}, nil
		}
	case "function_call":
		id, _ := item["call_id"].(string)
		args, _ := item["arguments"].(string)
		raw := json.RawMessage(args)
		if tool.Validate == nil || item["name"] != tool.Name || !textID(id) {
			break
		}
		if text.Bounded(args) && strings.HasPrefix(strings.TrimSpace(args), "{") && textJSON(raw) && tool.Validate(raw) {
			return textReply{Call: &textCall{Name: tool.Name, ID: id, Arguments: raw}}, nil
		}
	}
	return textReply{}, errTextInvalid
}
