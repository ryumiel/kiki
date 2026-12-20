package voice

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
)

func TestIsolatedTextAssistantAndFunction(t *testing.T) {
	const args = `{"line":"authorized"}`
	for _, tool := range []string{"activity_result", "private_task_result"} {
		for _, mode := range []string{"alone", "sparse", "pair", "preview", "empty", "empty-preview", "no-content", "null-content", "wrong-key", "empty-incomplete", "empty-no-call", "delayed", "two-calls", "two-messages", "foreign", "wrong-response", "foreign-delta", "late-message", "wrong-item", "same-id", "missing", "incomplete", "wrong-role", "audio", "over-limit", "wrong-function", "stale-message", "bad-prefix", "duplicate", "cancelled"} {
			t.Run(tool+"/"+mode, func(t *testing.T) {
				ctx, cancel := context.WithTimeout(t.Context(), 3*time.Second)
				defer cancel()
				server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
					c, err := websocket.Accept(w, req, nil)
					if err != nil {
						return
					}
					defer c.CloseNow()
					if _, _, err = c.Read(ctx); err != nil {
						return
					}
					send := func(e object) { raw, _ := json.Marshal(e); _ = c.Write(ctx, websocket.MessageText, raw) }
					send(object{"type": "response.created", "response": object{"id": "r", "metadata": object{"request": "q"}}})
					msg := object{"type": "message", "role": "assistant", "id": "m", "status": "completed", "content": []object{{"type": "output_text", "text": "untrusted aside"}}}
					empty := mode == "empty" || mode == "empty-preview" || mode == "empty-incomplete" || mode == "empty-no-call"
					if empty {
						msg["content"] = []object{}
					}
					call := object{"type": "function_call", "name": tool, "id": "f", "arguments": args, "status": "completed"}
					item := func(typ string, x object) { send(object{"type": typ, "response_id": "r", "item": x}) }
					if mode != "alone" && mode != "sparse" {
						item("response.output_item.added", object{"id": "m", "type": "message", "role": "assistant", "status": "in_progress"})
						if !empty {
							send(object{"type": "response.content_part.added", "response_id": "r", "item_id": "m", "part": object{"type": "output_text", "text": ""}})
							deltaID := "r"
							if mode == "foreign-delta" {
								deltaID = "stale"
							}
							send(object{"type": "response.output_text.delta", "response_id": deltaID, "item_id": "m", "delta": "untrusted aside"})
						}
					}
					if mode != "sparse" {
						item("response.output_item.added", object{"id": "f", "type": "function_call", "name": tool})
					}
					send(object{"type": "response.function_call_arguments.delta", "response_id": "r", "item_id": "f", "delta": args})
					if mode != "alone" && mode != "sparse" {
						if !empty {
							send(object{"type": "response.output_text.done", "response_id": "r", "item_id": "m", "text": "untrusted aside"})
							send(object{"type": "response.content_part.done", "response_id": "r", "item_id": "m", "part": object{"type": "output_text", "text": "untrusted aside"}})
						}
						if mode == "late-message" {
							item("conversation.item.done", object{"type": "message", "role": "assistant", "id": "other"})
						}
						item("conversation.item.done", msg)
						item("response.output_item.done", msg)
					}
					send(object{"type": "response.function_call_arguments.done", "response_id": "r", "item_id": "f", "arguments": args})
					item("conversation.item.done", call)
					item("response.output_item.done", call)
					output := []object{msg, call}
					terminal := object{"id": "r", "status": "completed", "metadata": object{"request": "q"}}
					switch mode {
					case "wrong-key":
						delete(msg, "content")
						msg["Content"] = []object{}
					case "no-content":
						delete(msg, "content")
					case "null-content":
						msg["content"] = nil
					case "empty-incomplete":
						msg["status"] = "incomplete"
					case "empty-no-call":
						output = output[:1]
					case "sparse":
						call["status"] = ""
						output = output[1:]
					case "alone":
						output = output[1:]
					case "delayed":
						time.Sleep(10 * time.Millisecond)
					case "cancelled":
						cancel()
						return
					case "two-calls":
						output = []object{call, call}
					case "two-messages":
						output = []object{msg, msg, call}
					case "foreign":
						terminal["metadata"] = object{"request": "other"}
					case "wrong-response":
						terminal["id"] = "other"
					case "wrong-item":
						call["id"] = "other"
					case "same-id":
						msg["id"] = "f"
					case "missing":
						output = output[:1]
					case "incomplete":
						call["status"] = "incomplete"
					case "wrong-role":
						msg["role"] = "user"
					case "audio":
						msg["content"] = []object{{"type": "audio"}}
					case "wrong-function":
						call["name"] = "other"
					case "stale-message":
						msg["id"] = "old"
					case "bad-prefix":
						call["arguments"] = "{}"
					case "duplicate":
						output = append(output, call)
					}
					terminal["output"] = output
					send(object{"type": "response.done", "response": terminal})
				}))
				defer server.Close()
				conn, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http"), nil)
				if err != nil {
					t.Fatal(err)
				}
				defer conn.CloseNow()
				limit := len(args)
				if mode == "over-limit" {
					limit--
				}
				var preview func(string) bool
				var prefix string
				if mode == "preview" || mode == "empty-preview" || mode == "bad-prefix" {
					preview = func(delta string) bool { prefix += delta; return true }
				}
				got, err := exchangeTextTask(ctx, conn, []byte("{}"), "q", tool, limit, preview)
				valid := mode == "empty" || mode == "empty-preview" || mode == "sparse" || mode == "alone" || mode == "pair" || mode == "preview" || mode == "delayed"
				if valid && (err != nil || got != args || preview != nil && prefix != args) {
					t.Fatal("missing unique function result")
				}
				if !valid && (err == nil || got != "") {
					t.Fatal("accepted invalid response")
				}
				if strings.Contains(prefix, "aside") {
					t.Fatal("message reached preview")
				}
			})
		}
	}
}
