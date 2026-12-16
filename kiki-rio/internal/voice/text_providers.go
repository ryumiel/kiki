package voice

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"

	"github.com/coder/websocket"
)

const grokTextModel = "grok-4.7"

func (s grokSetup) grokText(ctx context.Context, turn textRequest) (object, error) {
	input := []object{{"role": "system", "content": turn.instructions}}
	for _, m := range turn.messages {
		input = append(input, object{"role": m.Role, "content": m.Text})
	}
	raw, err := json.Marshal(object{
		"model": grokTextModel, "store": false, "parallel_tool_calls": false,
		"max_output_tokens": 4096,
		"input":             append(input, turn.result...), "tools": turn.tools,
	})
	if err != nil {
		return nil, errTextInvalid
	}
	if len(raw) > maxLine {
		return nil, errTextTooLarge
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, "https://api.x.ai/v1/responses", bytes.NewReader(raw))
	if err != nil {
		return nil, errTextInvalid
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Authorization", "Bearer "+s.key)
	if !turn.current() {
		return nil, errTextRevoked
	}
	resp, err := s.client.Do(req)
	if err != nil {
		return nil, errTextUnavailable
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return nil, errTextUnavailable
	}
	data, err := io.ReadAll(io.LimitReader(resp.Body, maxLine+1))
	if err != nil {
		return nil, errTextUnavailable
	}
	var result object
	if !textJSON(data) || json.Unmarshal(data, &result) != nil {
		return nil, errTextInvalid
	}
	return result, nil
}

func (s personalSetup) openAIText(ctx context.Context, turn textRequest) (object, error) {
	var input []object
	for _, m := range turn.messages {
		kind := "input_text"
		if m.Role == "assistant" {
			kind = "text"
		}
		input = append(input, object{"type": "message", "role": m.Role, "content": []object{{"type": kind, "text": m.Text}}})
	}
	input = append(input, turn.result...)
	request := newConversationID()
	raw, err := json.Marshal(object{"type": "response.create", "event_id": request, "response": object{
		"conversation": "none", "metadata": object{"request": request}, "output_modalities": []string{"text"},
		"max_output_tokens": 1800, "input": input,
		"instructions": turn.instructions, "tools": turn.tools,
	}})
	// Minting and upgrading may outlive the binding. Keep setup neutral and
	// send all caller data together after the final authority check.
	session := personalTextSession("Reply in text.", []object{})
	config, configErr := json.Marshal(session)
	if err != nil || configErr != nil || len(config) > maxLine {
		return nil, errTextInvalid
	}
	if len(raw) > maxLine {
		return nil, errTextTooLarge
	}
	access, err := s.source.load(ctx, s.authPath)
	if err != nil {
		return nil, errTextUnavailable
	}
	if !turn.current() {
		return nil, errTextRevoked
	}
	conn, err := s.openActivityText(ctx, access, session)
	if err != nil {
		return nil, errTextUnavailable
	}
	defer conn.CloseNow()
	if !turn.current() {
		return nil, errTextRevoked
	}
	if conn.Write(ctx, websocket.MessageText, raw) != nil {
		return nil, errTextUnavailable
	}
	var responseID, itemID, callID string
	observeCall := func(fields object) bool {
		observed, ok := fields["call_id"]
		if !ok {
			return true
		}
		if !textID(observed) || (callID != "" && callID != observed) {
			return false
		}
		callID = observed.(string)
		return true
	}
	for {
		kind, data, err := conn.Read(ctx)
		if err != nil {
			return nil, errTextUnavailable
		}
		var event object
		if kind != websocket.MessageText || !textJSON(data) || json.Unmarshal(data, &event) != nil {
			return nil, errTextInvalid
		}
		typ, _ := event["type"].(string)
		if benignRealtimeEvent(typ, data) {
			continue
		}
		switch typ {
		case "response.created", "response.done":
			response, _ := event["response"].(object)
			meta, _ := response["metadata"].(object)
			id, _ := response["id"].(string)
			if !textID(id) || meta["request"] != request {
				return nil, errTextInvalid
			}
			if typ == "response.created" && responseID == "" {
				responseID = id
				continue
			}
			if typ != "response.done" || id != responseID {
				return nil, errTextInvalid
			}
			if itemID != "" {
				output, _ := response["output"].([]any)
				if len(output) != 1 {
					return nil, errTextInvalid
				}
				item, _ := output[0].(object)
				if item["id"] != itemID || (callID != "" && item["call_id"] != callID) {
					return nil, errTextInvalid
				}
			}
			return response, nil
		case "response.output_item.added", "response.output_item.done", "conversation.item.added", "conversation.item.done":
			if responseID == "" || ((typ == "response.output_item.added" || typ == "response.output_item.done") && event["response_id"] != responseID) {
				return nil, errTextInvalid
			}
			item, _ := event["item"].(object)
			if !textID(item["id"]) || (itemID != "" && item["id"] != itemID) {
				return nil, errTextInvalid
			}
			itemID = item["id"].(string)
			if !observeCall(item) {
				return nil, errTextInvalid
			}
		case "response.content_part.added", "response.content_part.done", "response.output_text.delta", "response.output_text.done", "response.function_call_arguments.delta", "response.function_call_arguments.done":
			if !observeCall(event) || responseID == "" || event["response_id"] != responseID || !textID(event["item_id"]) || (itemID != "" && event["item_id"] != itemID) {
				return nil, errTextInvalid
			}
			itemID = event["item_id"].(string)
		default:
			return nil, errTextInvalid
		}
	}
}
