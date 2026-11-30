package voice

import (
	"encoding/json"
	"slices"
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
	f.part = part
	if cancelled {
		f.kind, f.cancelled = factTerminal, true
	}
	return true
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
