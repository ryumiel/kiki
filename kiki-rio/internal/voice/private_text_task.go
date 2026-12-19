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
	response, completedItem, previewItem := "", "", ""
	var arguments strings.Builder
	for ctx.Err() == nil {
		kind, frame, e := conn.Read(ctx)
		if e != nil || kind != websocket.MessageText || !utf8.Valid(frame) {
			return "", errPrivateTextTask
		}
		var header struct {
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
			if previewItem != "" {
				if completedItem != "" && completedItem != previewItem {
					return "", errPrivateTextTask
				}
				completedItem = previewItem
			}
			result, err := privateTextTaskTerminal(frame, request, response, completedItem, tool, argumentLimit)
			if err == nil && !strings.HasPrefix(result, arguments.String()) {
				return "", errPrivateTextTask
			}
			return result, err
		case "conversation.item.done":
			id := realtimeToolItemID(frame, tool)
			if response == "" || id == "" || (completedItem != "" && completedItem != id) {
				return "", errPrivateTextTask
			}
			completedItem = id
		case "response.output_item.added", "response.output_item.done", "response.function_call_arguments.delta", "response.function_call_arguments.done":
			if response == "" || header.ResponseID != response {
				return "", errPrivateTextTask
			}
			if preview == nil {
				continue
			}
			switch header.Type {
			case "response.output_item.added":
				id := realtimeToolItemID(frame, tool)
				if id == "" || previewItem != "" {
					return "", errPrivateTextTask
				}
				previewItem = id
			case "response.output_item.done":
				if id := realtimeToolItemID(frame, tool); id == "" || (previewItem != "" && id != previewItem) {
					return "", errPrivateTextTask
				}
			case "response.function_call_arguments.delta":
				delta, valid := header.Delta.decodedText()
				if !valid || previewItem == "" || previewItem != header.ItemID ||
					(completedItem != "" && completedItem != header.ItemID) || len(delta) > maxActivityResultBytes-arguments.Len() {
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
	if json.Unmarshal(response["output"], &output) != nil || len(output) != 1 {
		return false
	}
	if _, ok := uniqueEndFields(output[0], "type", "id", "name", "arguments"); !ok {
		return false
	}
	var item map[string]json.RawMessage
	return json.Unmarshal(output[0], &item) == nil && validScalarJSONString(item["arguments"])
}

func privateTextTaskTerminal(raw []byte, request, response, completedItem, tool string, argumentLimit int) (string, error) {
	if len(raw) > maxLine || !utf8.Valid(raw) || !validRealtimeID(request) || !validRealtimeID(response) ||
		!uniquePrivateTextTerminalFields(raw) {
		return "", errPrivateTextTask
	}
	var event struct {
		Type     string `json:"type"`
		Response struct {
			ID       string            `json:"id"`
			Status   string            `json:"status"`
			Metadata map[string]string `json:"metadata"`
			Output   []struct {
				Type      string          `json:"type"`
				ID        string          `json:"id"`
				Name      string          `json:"name"`
				Arguments json.RawMessage `json:"arguments"`
			} `json:"output"`
		} `json:"response"`
	}
	if json.Unmarshal(raw, &event) != nil || event.Type != "response.done" || event.Response.ID != response || event.Response.Status != "completed" || event.Response.Metadata["request"] != request || len(event.Response.Output) != 1 {
		return "", errPrivateTextTask
	}
	call := event.Response.Output[0]
	if call.Type != "function_call" || !validRealtimeID(call.ID) || call.Name != tool || (completedItem != "" && call.ID != completedItem) {
		return "", errPrivateTextTask
	}
	var arguments string
	if json.Unmarshal(call.Arguments, &arguments) != nil || len(arguments) > argumentLimit {
		return "", errPrivateTextTask
	}
	return arguments, nil
}

// Item notifications bind identity only. The response terminal owns the result.
func realtimeToolItemID(raw []byte, name string) string {
	var event struct {
		Item struct {
			ID   string `json:"id"`
			Type string `json:"type"`
			Name string `json:"name"`
		} `json:"item"`
	}
	if json.Unmarshal(raw, &event) != nil || event.Item.Type != "function_call" || event.Item.Name != name || !validRealtimeID(event.Item.ID) {
		return ""
	}
	return event.Item.ID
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
