package voice

import "encoding/json"

// Grok can place the response ID on the envelope or on the response object.
// Conflicting identities cannot be attributed to either turn.
func grokResponseID(h realtimeHeader) (string, error) {
	id := h.Response.ID
	if h.ResponseID != "" {
		if id != "" && h.ResponseID != id {
			return "", errRealtime
		}
		id = h.ResponseID
	}
	if !validRealtimeID(id) {
		return "", errRealtime
	}
	return id, nil
}

type grokResponse struct {
	item       string
	part       assistantPart
	transcript string
	audioDone  bool
	terminal   bool
	tools      grokToolEvents
}

func (g *grokResponse) canObserveItem(owners map[string]string, pilotItems map[string]struct{}, response, item string) bool {
	_, pilot := pilotItems[item]
	if pilot || (g.item != "" && g.item != item) || (g.part.item != "" && g.part.item != item) {
		return false
	}
	if owner, known := owners[item]; known {
		return owner == response
	}
	return len(owners) < maxRealtimeResponses
}

// Claim an item from response-scoped evidence only. A user item or an item
// previously bound to a different reply cannot become a correction target.
func (g *grokResponse) observeItem(owners map[string]string, pilotItems map[string]struct{}, response, item string) bool {
	if !g.canObserveItem(owners, pilotItems, response, item) {
		return false
	}
	if _, known := owners[item]; !known {
		owners[item] = response
		g.item = item
	}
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
		if decodeRealtimeMedia(raw, f) != nil {
			return errRealtime
		}
		if g.audioDone && g.part.item == "" {
			if !g.canObserveItem(owners, pilotItems, f.response, f.part.item) {
				return errRealtime
			}
			// Report just the ordering fault. This delta cannot establish
			// an assistant item or contribute PCM for either disposition.
			*f = providerFact{kind: factScopedMediaInvalid, token: f.token, response: f.response}
			return nil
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
	return g.finishMedia(event, owners, pilotItems, f)
}

func (g *grokResponse) finishMedia(event realtimeEnvelope, owners map[string]string, pilotItems map[string]struct{}, f *providerFact) error {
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
		if g.audioDone || (event.Response.Output == nil && f.tool == nil) || terminalPart.item != "" {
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
