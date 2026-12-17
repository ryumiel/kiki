package voice

import (
	"bytes"
	"context"
	"encoding/json"
	"strings"
	"unicode/utf8"

	"github.com/coder/websocket"
)

type openAIActivityAudio struct {
	conn        *websocket.Conn
	events      chan []byte
	cancel      context.CancelFunc
	cancelEvent string
}

func (s personalSetup) openActivityAudio(ctx context.Context) (activityAudioSession, error) {
	access, err := s.source.load(ctx, s.authPath)
	if err != nil {
		return nil, errPersonalSetup
	}
	format := object{"type": "audio/pcm", "rate": personalRate}
	conn, err := s.openActivityText(ctx, access, object{
		"type": "realtime", "model": personalModel, "tools": []object{},
		"output_modalities": []string{"audio"},
		"reasoning":         object{"effort": "minimal"},
		"audio": object{
			"input":  object{"format": format, "transcription": nil, "turn_detection": nil},
			"output": object{"format": format, "voice": personalVoice},
		},
	})
	if err != nil {
		return nil, errPersonalSetup
	}
	readCtx, cancel := context.WithCancel(ctx)
	a := &openAIActivityAudio{conn: conn, events: make(chan []byte, 8), cancel: cancel}
	go a.read(readCtx)
	return a, nil
}

func (a *openAIActivityAudio) read(ctx context.Context) {
	defer close(a.events)
	for ctx.Err() == nil {
		typ, raw, err := a.conn.Read(ctx)
		if err != nil || typ != websocket.MessageText || !utf8.Valid(raw) {
			return
		}
		select {
		case a.events <- raw:
		case <-ctx.Done():
			return
		}
	}
}

func (a *openAIActivityAudio) close() {
	a.cancel()
	a.conn.CloseNow()
}

func (a *openAIActivityAudio) send(ctx context.Context, claim func() bool, message object) error {
	ctx, cancel := context.WithTimeout(ctx, providerIOTimeout)
	defer cancel()
	raw, err := json.Marshal(message)
	if err != nil {
		return errRealtime
	}
	if claim != nil && !claim() {
		return errActivityAudioRetired
	}
	if a.conn.Write(ctx, websocket.MessageText, raw) != nil {
		return errRealtime
	}
	return nil
}

func (a *openAIActivityAudio) generate(ctx context.Context, stop <-chan struct{}, claim func() bool, instructions, input string, emit func(providerFact) bool) (providerFact, error) {
	request := newConversationID()
	if err := a.send(ctx, claim, object{"type": "response.create", "event_id": request, "response": object{
		"metadata":     object{"activity_request": request},
		"instructions": instructions + "\nCurrent request data (JSON): " + input,
		"tool_choice":  "none",
	}}); err != nil {
		return providerFact{}, err
	}
	var response string
	var part assistantPart
	var done, stopped, cancelSent, audiblePCM bool
	var pcmBytes int
	for {
		if stopped && !cancelSent && response != "" {
			cancelEvent := request + "-cancel"
			if err := a.send(ctx, nil, object{"type": "response.cancel", "event_id": cancelEvent, "response_id": response}); err != nil {
				return providerFact{}, err
			}
			a.cancelEvent = cancelEvent
			cancelSent = true
		}
		select {
		case <-ctx.Done():
			return providerFact{}, ctx.Err()
		case <-stop:
			stop, stopped = nil, true
		case raw, open := <-a.events:
			var event realtimeEnvelope
			if !open || json.Unmarshal(raw, &event) != nil {
				return providerFact{}, errRealtime
			}
			switch event.Type {
			case "error":
				if !a.consumeSettledCancel(raw) {
					return providerFact{}, errRealtime
				}
			case "response.created":
				if response != "" || !validRealtimeID(event.Response.ID) || event.Response.Metadata["activity_request"] != request {
					return providerFact{}, errRealtime
				}
				response = event.Response.ID
				if !stopped {
					emit(providerFact{kind: factCreated, response: response})
				}
			case "response.output_audio.delta", "response.output_audio.done":
				fact := providerFact{response: response}
				if response == "" || response != event.ResponseID || done ||
					decodeRealtimeMedia(raw, &fact) != nil || (part.item != "" && fact.part != part) {
					return providerFact{}, errRealtime
				}
				part, done = fact.part, fact.kind == factPartDone
				pcmBytes += len(fact.pcm)
				audiblePCM = audiblePCM || len(bytes.Trim(fact.pcm, "\x00")) != 0
				if pcmBytes > maxRolePCM {
					return providerFact{}, errRealtime
				}
				if !stopped {
					emit(fact)
				}
			case "response.done":
				if response == "" || event.Response.ID != response || event.Response.Metadata["activity_request"] != request {
					return providerFact{}, errRealtime
				}
				fact := providerFact{response: response}
				if event.Response.Status == "cancelled" && stopped {
					if len(event.Response.Output) > 1 {
						return providerFact{}, errRealtime
					}
					if len(event.Response.Output) == 1 {
						item := event.Response.Output[0]
						if item.Type != "message" || item.Role != "assistant" || !validRealtimeID(item.ID) ||
							(part.item != "" && part.item != item.ID) {
							return providerFact{}, errRealtime
						}
						fact.part = assistantPart{item: item.ID, index: part.index}
					} else if part.item != "" {
						return providerFact{}, errRealtime
					}
					fact.cancelled = true
					return fact, nil
				}
				if len(event.Response.Output) != 1 || decodeRealtimeMedia(raw, &fact) != nil ||
					fact.cancelled || !done || part != fact.part || !audiblePCM ||
					strings.TrimSpace(fact.text) == "" || len(fact.text) > 6400 {
					return providerFact{}, errRealtime
				}
				return fact, nil
			}
		}
	}
}

// Only the session that created the item can consume its correction receipt.
// A negative position means the output was fully played and retained.
func (a *openAIActivityAudio) settle(ctx context.Context, fact providerFact, samples int) error {
	if samples < 0 || fact.part.item == "" {
		return nil
	}
	ctx, cancel := context.WithTimeout(ctx, providerIOTimeout)
	defer cancel()
	eventID := newConversationID()
	message := object{"type": "conversation.item.delete", "event_id": eventID, "item_id": fact.part.item}
	ack := "conversation.item.deleted"
	endMS := samples / (personalRate / 1000)
	if endMS > 0 {
		message["type"] = "conversation.item.truncate"
		message["content_index"] = fact.part.index
		message["audio_end_ms"] = endMS
		ack = "conversation.item.truncated"
	}
	if err := a.send(ctx, nil, message); err != nil {
		return err
	}
	for {
		select {
		case <-ctx.Done():
			return ctx.Err()
		case raw, open := <-a.events:
			var event struct {
				Type  string `json:"type"`
				Item  string `json:"item_id"`
				Index *int   `json:"content_index"`
				End   *int   `json:"audio_end_ms"`
			}
			if !open || json.Unmarshal(raw, &event) != nil {
				return errRealtime
			}
			if event.Type == "error" && !a.consumeSettledCancel(raw) {
				return errRealtime
			}
			if event.Type == ack && event.Item == fact.part.item {
				if endMS == 0 || event.Index != nil && *event.Index == fact.part.index && event.End != nil && *event.End == endMS {
					return nil
				}
				return errRealtime
			}
		}
	}
}

func (a *openAIActivityAudio) consumeSettledCancel(raw []byte) bool {
	var failure struct {
		Error struct {
			EventID string `json:"event_id"`
			Code    string `json:"code"`
		} `json:"error"`
	}
	if a.cancelEvent == "" || json.Unmarshal(raw, &failure) != nil ||
		failure.Error.EventID != a.cancelEvent || failure.Error.Code != "response_cancel_not_active" {
		return false
	}
	a.cancelEvent = ""
	return true
}
