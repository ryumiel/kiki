package voice

import (
	"context"
	"encoding/json"
	"errors"
	"time"
	"unicode/utf8"

	"github.com/coder/websocket"
)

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
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	if conn == nil || ctx.Err() != nil {
		return "", errPrivateTextTask
	}
	conn.SetReadLimit(maxLine)
	if conn.Write(ctx, websocket.MessageText, raw) != nil {
		return "", errPrivateTextTask
	}
	response, completedItem := "", ""
	for ctx.Err() == nil {
		kind, frame, e := conn.Read(ctx)
		if e != nil || kind != websocket.MessageText || !utf8.Valid(frame) {
			return "", errPrivateTextTask
		}
		var header struct {
			Type       string `json:"type"`
			ResponseID string `json:"response_id"`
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
			return privateTextTaskTerminal(frame, request, response, completedItem, tool)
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
		default:
			return "", errPrivateTextTask
		}
	}
	return "", errPrivateTextTask
}

func privateTextTaskTerminal(raw []byte, request, response, completedItem, tool string) (string, error) {
	if len(raw) > maxLine || !utf8.Valid(raw) || !validRealtimeID(request) || !validRealtimeID(response) {
		return "", errPrivateTextTask
	}
	var event struct {
		Type     string `json:"type"`
		Response struct {
			ID       string            `json:"id"`
			Status   string            `json:"status"`
			Metadata map[string]string `json:"metadata"`
			Output   []struct {
				Type      string `json:"type"`
				ID        string `json:"id"`
				Name      string `json:"name"`
				Arguments string `json:"arguments"`
			} `json:"output"`
		} `json:"response"`
	}
	if json.Unmarshal(raw, &event) != nil || event.Type != "response.done" || event.Response.ID != response || event.Response.Status != "completed" || event.Response.Metadata["request"] != request || len(event.Response.Output) != 1 {
		return "", errPrivateTextTask
	}
	call := event.Response.Output[0]
	if call.Type != "function_call" || !validRealtimeID(call.ID) || call.Name != tool || (completedItem != "" && call.ID != completedItem) || len(call.Arguments) > 16000 || !utf8.ValidString(call.Arguments) {
		return "", errPrivateTextTask
	}
	return call.Arguments, nil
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
