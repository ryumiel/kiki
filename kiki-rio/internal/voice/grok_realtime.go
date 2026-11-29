package voice

import "encoding/json"

// Grok can place the response ID on the envelope or on the response object.
// Conflicting identities cannot be attributed to either turn.
func grokResponseID(h realtimeHeader) (string, error) {
	id := h.Response.ID.value
	if h.ResponseID.value != "" {
		if id != "" && h.ResponseID.value != id {
			return "", errRealtime
		}
		id = h.ResponseID.value
	}
	if !validRealtimeID(id) {
		return "", errRealtime
	}
	return id, nil
}

// A malformed ID in one placement must not hide the valid ID in the other.
// Recover only the addressing fields of a Grok media header, never its payload.
func malformedGrokMediaHeader(raw []byte) (realtimeHeader, bool) {
	var event struct {
		Type       string          `json:"type"`
		ResponseID json.RawMessage `json:"response_id"`
		Response   json.RawMessage `json:"response"`
	}
	if json.Unmarshal(raw, &event) != nil {
		return realtimeHeader{}, false
	}
	switch event.Type {
	case "response.output_audio.delta", "response.output_audio.done", "response.audio.delta", "response.audio.done",
		"response.output_audio_transcript.done", "response.audio_transcript.done", "response.done":
	default:
		return realtimeHeader{}, false
	}
	h := realtimeHeader{Type: event.Type}
	badTop := len(event.ResponseID) != 0 && json.Unmarshal(event.ResponseID, &h.ResponseID) != nil
	badNested := len(event.Response) != 0 && json.Unmarshal(event.Response, &h.Response) != nil
	return h, badTop || badNested
}

type grokResponse struct {
	item       string
	part       assistantPart
	transcript string
	audioDone  bool
	terminal   bool
}

// Claim an item from response-scoped evidence only. A user item or an item
// previously bound to a different reply cannot become a correction target.
func (g *grokResponse) observeItem(owners map[string]string, pilotItems map[string]struct{}, response, item string) bool {
	_, pilot := pilotItems[item]
	if pilot || (g.item != "" && g.item != item) || (g.part.item != "" && g.part.item != item) {
		return false
	}
	if owner, known := owners[item]; known {
		return owner == response
	}
	if len(owners) >= maxRealtimeResponses {
		return false
	}
	owners[item] = response
	g.item = item
	return true
}

func (g *grokResponse) decode(raw []byte, h realtimeHeader, owners map[string]string, pilotItems map[string]struct{}, f *providerFact) error {
	if g.terminal {
		return nil
	}
	switch h.Type {
	case "response.done":
		return g.finish(raw, owners, pilotItems, f)
	case "response.output_audio_transcript.done", "response.audio_transcript.done":
		var event struct {
			ItemID     string             `json:"item_id"`
			Index      *int               `json:"content_index"`
			Text       realtimeTranscript `json:"text"`
			Transcript realtimeTranscript `json:"transcript"`
		}
		if json.Unmarshal(raw, &event) == nil && g.part.item != "" &&
			(event.ItemID == "" || event.ItemID == g.part.item) && (event.Index == nil || *event.Index == g.part.index) {
			final := event.Transcript
			if final == nil {
				final = event.Text
			}
			if text, ok := final.decodedText(); ok {
				g.transcript = text
			}
		}
		return nil
	case "response.output_audio.done", "response.audio.done":
		var event realtimeEnvelope
		if json.Unmarshal(raw, &event) != nil {
			return errRealtime
		}
		if g.audioDone {
			return nil
		}
		if g.part.item == "" {
			// The provider declared audio, but no PCM reached this turn.
			g.audioDone = true
			return nil
		}
		if (event.ItemID != "" && event.ItemID != g.part.item) ||
			(event.ContentIndex != nil && *event.ContentIndex != g.part.index) {
			return errRealtime
		}
		g.audioDone = true
		f.kind, f.part = factPartDone, g.part
		return nil
	default:
		if (g.audioDone && g.part.item == "") || decodeRealtimeMedia(raw, f) != nil {
			return errRealtime
		}
		if !g.observeItem(owners, pilotItems, f.response, f.part.item) || (g.part.item != "" && g.part != f.part) {
			return errRealtime
		}
		g.part = f.part
		return nil
	}
}

func (g *grokResponse) finish(raw []byte, owners map[string]string, pilotItems map[string]struct{}, f *providerFact) error {
	var event realtimeEnvelope
	if json.Unmarshal(raw, &event) != nil {
		return errRealtime
	}
	switch event.Response.Status {
	case "completed":
	case "cancelled":
		f.cancelled = true
	default:
		return errRealtime
	}
	// Grok may omit output from response.done. If present it must agree
	// with the scoped item and audio events already received.
	var terminalPart assistantPart
	for _, item := range event.Response.Output {
		if item.Type != "message" || item.Role != "assistant" || !validRealtimeID(item.ID) ||
			(!f.cancelled && item.Content == nil) ||
			!g.observeItem(owners, pilotItems, f.response, item.ID) {
			return errRealtime
		}
		for index, content := range item.Content {
			switch content.Type {
			case "text", "output_text":
				if !f.cancelled && content.Text == nil {
					return errRealtime
				}
			case "audio", "output_audio":
				if terminalPart.item != "" {
					return errRealtime
				}
				terminalPart = assistantPart{item.ID, index}
				if text, valid := content.Transcript.decodedText(); valid {
					g.transcript = text
				}
			default:
				return errRealtime
			}
		}
	}
	if f.cancelled {
		// A cancelled response may describe an audio part before sending PCM.
		if g.part.item != "" && terminalPart.item != "" && g.part != terminalPart {
			return errRealtime
		}
	} else if g.part.item == "" {
		// Completed turns without PCM need explicit non-audio output.
		if g.audioDone || event.Response.Output == nil || terminalPart.item != "" {
			return errRealtime
		}
	} else if !g.audioDone || (event.Response.Output != nil && terminalPart != g.part) {
		return errRealtime
	}
	g.terminal = true
	f.kind, f.part = factTerminal, g.part
	if !f.cancelled {
		f.text = g.transcript
	}
	return nil
}
