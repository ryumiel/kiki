package voice

import (
	"bytes"
	"encoding/json"
	"slices"
	"strings"
)

const endConversationToolName = "end_conversation"

var endConversationTool = object{
	"type":        "function",
	"name":        endConversationToolName,
	"description": "End the current Rio conversation when the speaker explicitly asks to end it, such as saying 'end conversation'. Do not call for quoted, hypothetical, or ambiguous speech.",
	"parameters": object{
		"type":                 "object",
		"properties":           object{},
		"required":             []string{},
		"additionalProperties": false,
	},
}

func decodeEndConversationTerminal(raw []byte, f *providerFact) bool {
	// Check General terminals before classification. A duplicate field
	// could hide the End call and route ambiguous evidence to media handling.
	if !endConversationIdentityIsUnambiguous(raw, f.response) {
		return true
	}
	var event struct {
		Response struct {
			Status string `json:"status"`
			Output []struct {
				Type      string `json:"type"`
				Status    string `json:"status"`
				ID        string `json:"id"`
				CallID    string `json:"call_id"`
				Name      string `json:"name"`
				Arguments string `json:"arguments"`
			} `json:"output"`
		} `json:"response"`
	}
	if json.Unmarshal(raw, &event) != nil {
		return false
	}
	callIndex := -1
	for i, output := range event.Response.Output {
		if output.Type != "function_call" {
			continue
		}
		if callIndex >= 0 || output.Name != endConversationToolName {
			return false
		}
		callIndex = i
	}
	if callIndex < 0 {
		return false
	}
	seenIDs := make(map[string]struct{}, len(event.Response.Output))
	for _, item := range event.Response.Output {
		if item.ID == "" {
			continue
		}
		if _, seen := seenIDs[item.ID]; seen {
			return true
		}
		seenIDs[item.ID] = struct{}{}
	}
	cancelled := event.Response.Status == "cancelled"
	if !cancelled {
		call := event.Response.Output[callIndex]
		var args object
		if event.Response.Status != "completed" || call.Status != "completed" ||
			!validRealtimeID(call.ID) || !validRealtimeID(call.CallID) ||
			json.Unmarshal([]byte(call.Arguments), &args) != nil || args == nil || len(args) != 0 {
			return false
		}
	}
	var media realtimeEnvelope
	if json.Unmarshal(raw, &media) != nil {
		return false
	}
	media.Response.Output = slices.Delete(media.Response.Output, callIndex, callIndex+1)
	part, _, err := media.terminalAudio()
	if err != nil {
		return false
	}
	f.kind = factEndConversation
	f.item = event.Response.Output[callIndex].ID
	if !cancelled {
		f.endCall = event.Response.Output[callIndex].CallID
	}
	f.part = part
	if cancelled {
		f.kind, f.cancelled = factTerminal, true
	}
	return true
}

func endConversationIdentityIsUnambiguous(raw []byte, expected string) bool {
	event, ok := uniqueEndFields(raw, "type", "response", "response_id")
	if !ok {
		return false
	}
	response, ok := uniqueEndFields(event["response"], "id", "status", "output")
	var id string
	if !ok || json.Unmarshal(response["id"], &id) != nil || !validRealtimeID(id) || id != expected {
		return false
	}
	if topID, present := event["response_id"]; present {
		var address *string
		if json.Unmarshal(topID, &address) != nil || (address != nil && *address != id) {
			return false
		}
	}
	var items []json.RawMessage
	if json.Unmarshal(response["output"], &items) != nil {
		return true // The ordinary media decoder handles malformed output.
	}
	for _, item := range items {
		fields, ok := uniqueEndFields(item, "id", "type", "status", "name", "call_id", "arguments", "role", "content")
		if !ok {
			return false
		}
		if content, present := fields["content"]; present {
			var parts []json.RawMessage
			if json.Unmarshal(content, &parts) != nil {
				continue
			}
			for _, part := range parts {
				if _, ok := uniqueEndFields(part, "type"); !ok {
					return false
				}
			}
		}
	}
	return true
}

// encoding/json folds member names when decoding structs and may merge
// duplicate values. Check the fields this path interprets before trusting
// the decoded response and item identities.
func uniqueEndFields(raw []byte, names ...string) (map[string]json.RawMessage, bool) {
	decoder := json.NewDecoder(bytes.NewReader(raw))
	start, err := decoder.Token()
	if err != nil {
		return nil, false
	}
	if start != json.Delim('{') {
		return nil, true // A non-object has no duplicate fields.
	}
	fields := make(map[string]json.RawMessage, len(names))
	for decoder.More() {
		token, err := decoder.Token()
		key, ok := token.(string)
		if err != nil || !ok {
			return nil, false
		}
		var value json.RawMessage
		if decoder.Decode(&value) != nil {
			return nil, false
		}
		for _, name := range names {
			if strings.EqualFold(key, name) {
				if _, duplicate := fields[name]; duplicate {
					return nil, false
				}
				fields[name] = value
				break
			}
		}
	}
	end, err := decoder.Token()
	return fields, err == nil && end == json.Delim('}')
}

func (p *voiceAttachment) rememberEndedPlayback() {
	if d := p.delivery; d != nil && p.output != 0 {
		// The epoch has been revoked. Only a frame already written
		// or in flight could still produce a playback report.
		d.frames.Lock()
		samples := max(d.sent, d.inFlightEnd)
		d.frames.Unlock()
		if samples > 0 {
			p.endedPlayback = &playbackReceipt{operation: p.session.id, output: p.output, samples: samples}
		}
	}
}

func (p *voiceAttachment) matchesEndedPlayback(c command) bool {
	r := p.endedPlayback
	state := c.data["state"]
	return r != nil && c.kind == "playback" && c.data["operation_id"] == r.operation &&
		(state == "playing" || state == "complete") &&
		c.num("output_id") == r.output && c.num("played_samples") <= r.samples
}
