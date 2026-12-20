package voice

import (
	"context"
	"encoding/json"
	"errors"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/coder/websocket"
)

const activityTextArgumentLimit = 16000

var errPrivateTextTask = errors.New("private Realtime text task unavailable")

// privateTextTaskRequest creates an out-of-conversation, text-only exchange
// with one required function call.
func privateTextTaskRequest(request, tool, input string) ([]byte, error) {
	return json.Marshal(object{
		"type":     "response.create",
		"event_id": request,
		"response": object{
			"conversation":      "none",
			"metadata":          object{"request": request},
			"output_modalities": []string{"text"},
			"max_output_tokens": 1800,
			"tool_choice":       object{"type": "function", "name": tool},
			"input": []object{{
				"type": "message", "role": "user",
				"content": []object{{"type": "input_text", "text": input}},
			}},
		},
	})
}

// exchangePrivateTextTask reads an isolated Realtime response. Arguments become
// available only after the request, response and observed tool item agree.
func exchangePrivateTextTask(ctx context.Context, conn *websocket.Conn, raw []byte, request, tool string) (string, error) {
	return exchangeTextTask(ctx, conn, raw, request, tool, activityTextArgumentLimit, nil)
}

// When requested by a public task, publish bounded argument deltas from
// one tool item. A snapshot is provisional until the matching terminal arrives.
func exchangeTextTask(ctx context.Context, conn *websocket.Conn, raw []byte, request, tool string, argumentLimit int, preview func(string) bool) (string, error) {
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	if conn == nil || ctx.Err() != nil {
		return "", errPrivateTextTask
	}
	conn.SetReadLimit(maxLine)
	if !activitySourcesValid(ctx) || conn.Write(ctx, websocket.MessageText, raw) != nil {
		return "", errPrivateTextTask
	}
	response := ""
	var items isolatedItems
	var arguments strings.Builder
	for ctx.Err() == nil {
		kind, frame, e := conn.Read(ctx)
		if e != nil || kind != websocket.MessageText || !utf8.Valid(frame) {
			return "", errPrivateTextTask
		}
		var header struct {
			Item json.RawMessage `json:"item"`
			Part struct {
				Type string `json:"type"`
			} `json:"part"`
			Type       string             `json:"type"`
			ResponseID string             `json:"response_id"`
			ItemID     string             `json:"item_id"`
			Delta      realtimeTranscript `json:"delta"`
			Response   struct {
				ID       string            `json:"id"`
				Metadata map[string]string `json:"metadata"`
			} `json:"response"`
		}
		if json.Unmarshal(frame, &header) != nil {
			return "", errPrivateTextTask
		}
		if benignRealtimeEvent(header.Type, frame) {
			continue
		}
		switch header.Type {
		case "response.created":
			if response != "" || !validRealtimeID(header.Response.ID) || header.Response.Metadata["request"] != request {
				return "", errPrivateTextTask
			}
			response = header.Response.ID
		case "response.done":
			if response == "" {
				return "", errPrivateTextTask
			}
			result, err := items.terminal(frame, request, response, tool, argumentLimit)
			if err == nil && !strings.HasPrefix(result, arguments.String()) {
				return "", errPrivateTextTask
			}
			return result, err
		case "conversation.item.done", "response.output_item.added", "response.output_item.done":
			if response == "" || (header.Type != "conversation.item.done" || header.ResponseID != "") && header.ResponseID != response {
				return "", errPrivateTextTask
			}
			if !items.observe(header.Type, header.Item, tool, preview != nil) {
				return "", errPrivateTextTask
			}
		case "response.content_part.added", "response.content_part.done", "response.output_text.delta", "response.output_text.done":
			if response == "" || header.ResponseID != response || !items.messageAdded || items.messageClosed || header.ItemID != items.message {
				return "", errPrivateTextTask
			}
			if header.Type == "response.content_part.added" || header.Type == "response.content_part.done" {
				if header.Part.Type != "text" && header.Part.Type != "output_text" {
					return "", errPrivateTextTask
				}
			}
		case "response.function_call_arguments.delta", "response.function_call_arguments.done":
			if response == "" || header.ResponseID != response {
				return "", errPrivateTextTask
			}
			// With no preview the terminal owns the arguments. A sparse stream
			// need not include argument fragments or the item-added notification.
			if header.ItemID != "" && !items.bindFunction(header.ItemID) {
				return "", errPrivateTextTask
			}
			if preview == nil {
				continue
			}
			if header.Type == "response.function_call_arguments.delta" {
				if !items.functionAdded || header.ItemID == "" || items.functionClosed {
					return "", errPrivateTextTask
				}
				delta, valid := header.Delta.decodedText()
				if !valid || len(delta) > argumentLimit-arguments.Len() || len(delta) > maxActivityResultBytes-arguments.Len() {
					return "", errPrivateTextTask
				}
				arguments.WriteString(delta)
				if delta != "" && !preview(delta) {
					return "", errPrivateTextTask
				}
			}
		default:
			return "", errPrivateTextTask
		}
	}
	return "", errPrivateTextTask
}

// An isolated response can interleave one assistant aside with the required
// function. Bind their identities separately. Only function arguments may
// reach the preview or the caller.
type isolatedItems struct {
	message, function             string
	functionAdded, functionClosed bool
	messageAdded, messageClosed   bool
}

type isolatedItem struct {
	Type      string          `json:"type"`
	ID        string          `json:"id"`
	Name      string          `json:"name"`
	Role      string          `json:"role"`
	Status    string          `json:"status"`
	Arguments json.RawMessage `json:"arguments"`
	Content   []struct {
		Type string          `json:"type"`
		Text json.RawMessage `json:"text"`
	} `json:"content"`
}

func (s *isolatedItems) bindFunction(id string) bool {
	if !validRealtimeID(id) || id == s.message || s.function != "" && s.function != id {
		return false
	}
	s.function = id
	return true
}

func (s *isolatedItems) observe(kind string, raw json.RawMessage, tool string, preview bool) bool {
	// A conversation notification must identify its item even without preview.
	sparse := !preview && kind != "conversation.item.done"
	if sparse && len(raw) == 0 {
		return true
	}
	var item isolatedItem
	if !uniqueIsolatedItem(raw) || json.Unmarshal(raw, &item) != nil {
		return false
	}
	added := kind == "response.output_item.added"
	if item.Status != "" && item.Status != "completed" && !(added && item.Status == "in_progress") {
		return false
	}
	if item.Type == "function_call" && sparse {
		if item.Name != "" && item.Name != tool {
			return false
		}
		if item.ID == "" {
			return true
		}
		item.Name = tool
	}
	if !s.bind(item, tool, false) {
		return false
	}
	seen, closed := &s.functionAdded, &s.functionClosed
	if item.Type == "message" {
		seen, closed = &s.messageAdded, &s.messageClosed
	}
	if added {
		if *seen || *closed {
			return false
		}
		*seen = true
	} else {
		*closed = true
	}
	return true
}

func (s *isolatedItems) bind(item isolatedItem, tool string, terminal bool) bool {
	switch item.Type {
	case "function_call":
		return item.Name == tool && s.bindFunction(item.ID)
	case "message":
		if !validRealtimeID(item.ID) || item.Role != "assistant" || item.ID == s.function || s.message != "" && s.message != item.ID {
			return false
		}
		// A completed aside may have no parts. JSON [] decodes to a
		// non-nil slice, unlike a missing field or null.
		if terminal && (item.Content == nil || item.Status != "completed") {
			return false
		}
		for _, p := range item.Content {
			if p.Type != "output_text" && p.Type != "text" || !validScalarJSONString(p.Text) {
				return false
			}
		}
		s.message = item.ID
	default:
		return false
	}
	return true
}

// Check escapes before encoding/json can replace malformed code units.
func validScalarJSONString(raw json.RawMessage) bool {
	return len(raw) >= 2 && raw[0] == '"' && utf8.Valid(raw) && realtimeTranscript(raw).hasPairedSurrogates()
}

// Check every interpreted layer before decoding into structs, where duplicate
// fields with equivalent names could overwrite an invalid provider value.
func uniquePrivateTextTerminalFields(raw []byte) bool {
	event, ok := uniqueEndFields(raw, "type", "response")
	if !ok {
		return false
	}
	response, ok := uniqueEndFields(event["response"], "id", "status", "metadata", "output")
	if !ok {
		return false
	}
	if _, ok := uniqueEndFields(response["metadata"], "request"); !ok {
		return false
	}
	var output []json.RawMessage
	if json.Unmarshal(response["output"], &output) != nil || len(output) < 1 || len(output) > 2 {
		return false
	}
	for _, raw := range output {
		if !uniqueIsolatedItem(raw) {
			return false
		}
		// Look up the exact wire spelling before decoding into a Go struct,
		// whose field matching also accepts case variants.
		var item map[string]json.RawMessage
		if json.Unmarshal(raw, &item) != nil {
			return false
		}
		for key := range item {
			if strings.EqualFold(key, "arguments") && key != "arguments" || strings.EqualFold(key, "content") && key != "content" {
				return false
			}
		}
	}
	return true
}

func uniqueIsolatedItem(raw []byte) bool {
	fields, ok := uniqueEndFields(raw, "type", "id", "status", "role", "name", "arguments", "content")
	if !ok {
		return false
	}
	if content, exists := fields["content"]; exists {
		var parts []json.RawMessage
		if json.Unmarshal(content, &parts) != nil {
			return false
		}
		for _, part := range parts {
			if _, ok := uniqueEndFields(part, "type", "text"); !ok {
				return false
			}
		}
	}
	return true
}

func (s isolatedItems) terminal(raw []byte, request, response, tool string, argumentLimit int) (string, error) {
	if len(raw) > maxLine || !utf8.Valid(raw) || !validRealtimeID(request) || !validRealtimeID(response) || !uniquePrivateTextTerminalFields(raw) {
		return "", errPrivateTextTask
	}
	var event struct {
		Type     string `json:"type"`
		Response struct {
			ID       string            `json:"id"`
			Status   string            `json:"status"`
			Metadata map[string]string `json:"metadata"`
			Output   []isolatedItem    `json:"output"`
		} `json:"response"`
	}
	if json.Unmarshal(raw, &event) != nil || event.Type != "response.done" || event.Response.ID != response || event.Response.Status != "completed" || event.Response.Metadata["request"] != request {
		return "", errPrivateTextTask
	}
	var call *isolatedItem
	for i := range event.Response.Output {
		item := &event.Response.Output[i]
		if !s.bind(*item, tool, true) {
			return "", errPrivateTextTask
		}
		if item.Type == "function_call" {
			if call != nil {
				return "", errPrivateTextTask
			}
			call = item
		}
	}
	if call == nil || !validScalarJSONString(call.Arguments) {
		return "", errPrivateTextTask
	}
	// Legacy function-only terminals may omit the item status.
	if s.message != "" && len(event.Response.Output) != 2 {
		return "", errPrivateTextTask
	}
	if call.Status != "completed" && (call.Status != "" || s.message != "") {
		return "", errPrivateTextTask
	}
	var arguments string
	if json.Unmarshal(call.Arguments, &arguments) != nil || len(arguments) > argumentLimit {
		return "", errPrivateTextTask
	}
	return arguments, nil
}

func benignRealtimeEvent(kind string, raw []byte) bool {
	if kind == "rate_limits.updated" {
		var event struct {
			RateLimits []json.RawMessage `json:"rate_limits"`
		}
		return json.Unmarshal(raw, &event) == nil && event.RateLimits != nil
	}
	if kind == "session.created" || kind == "session.updated" {
		var event struct {
			Session struct {
				ID string `json:"id"`
			} `json:"session"`
		}
		return json.Unmarshal(raw, &event) == nil && validRealtimeID(event.Session.ID)
	}
	return false
}
