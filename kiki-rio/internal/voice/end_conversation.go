package voice

import "encoding/json"

const endConversationToolName = "end_conversation"

var endConversationTool = object{
	"type":        "function",
	"name":        endConversationToolName,
	"description": "End the current Rio conversation when the speaker explicitly asks to end it, such as saying 'end conversation'. Use this tool as the only output for that turn. Do not call for quoted, hypothetical, or ambiguous speech.",
	"parameters": object{
		"type":                 "object",
		"properties":           object{},
		"required":             []string{},
		"additionalProperties": false,
	},
}

func decodeEndConversationTerminal(raw []byte, f *providerFact) bool {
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
	if json.Unmarshal(raw, &event) != nil || len(event.Response.Output) != 1 {
		return false
	}
	call := event.Response.Output[0]
	if call.Type != "function_call" || call.Name != endConversationToolName {
		return false
	}
	if event.Response.Status == "cancelled" {
		f.kind, f.cancelled = factTerminal, true
		return true
	}
	if event.Response.Status != "completed" || call.Status != "completed" ||
		!validRealtimeID(call.ID) || !validRealtimeID(call.CallID) {
		return false
	}
	var args object
	if json.Unmarshal([]byte(call.Arguments), &args) != nil || args == nil || len(args) != 0 {
		return false
	}
	f.kind = factEndConversation
	return true
}
