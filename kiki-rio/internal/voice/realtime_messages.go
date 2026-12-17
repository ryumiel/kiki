package voice

import (
	"encoding/base64"
	"encoding/json"
	"strconv"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

// Rio resolves the definition before encoding. Only the current offers and
// instructions go on the wire, never a route or a live operation.
type openAIRequest struct {
	eventID    string
	turn       uint64
	sequence   uint16
	definition interaction.Definition

	outside         bool
	registeredRoute bool
	disableTools    bool
	clockResult     bool
	rioResult       bool
	memoryFollowup  bool
	toolResult      bool
}

func (r openAIRequest) message() object {
	metadata := object{"turn": strconv.FormatUint(r.turn, 10)}
	response := object{"metadata": metadata}
	if r.outside {
		response["conversation"] = "none"
		response["input"] = []object{}
	}
	if r.clockResult {
		metadata["device_clock_result"] = "true"
	}
	if r.rioResult {
		metadata["rio_tool_result"] = "true"
		if r.memoryFollowup {
			metadata["memory_sequence"] = memorySequence(r.sequence)
		}
	}
	if r.toolResult {
		metadata["dcs_tool_result"] = "true"
		if r.sequence > 1 {
			metadata["dcs_read_sequence"] = strconv.Itoa(int(r.sequence))
		}
	}
	d := r.definition
	if d.Instructions != "" || r.registeredRoute || r.outside && r.disableTools {
		response["instructions"] = d.Instructions
	}
	if r.clockResult || r.rioResult || r.disableTools {
		response["tool_choice"] = "none"
	}
	if r.registeredRoute || len(d.Tools) > 0 || r.disableTools && !r.outside {
		response["tools"] = d.Tools
		response["tool_choice"] = "none"
		if len(d.Tools) > 0 && !r.disableTools {
			response["tool_choice"] = "auto"
		}
	}
	return object{"type": "response.create", "event_id": r.eventID, "response": response}
}

// Grok installs the definition before committing audio or sending a result.
func grokConfiguration(eventID string, d interaction.Definition) object {
	return object{"type": "session.update", "event_id": eventID, "session": object{"instructions": d.Instructions, "tools": d.Tools}}
}

func grokCreate(eventID string, announcement bool, instructions string) object {
	m := object{"type": "response.create", "event_id": eventID}
	if announcement {
		m["response"] = object{"instructions": instructions, "tools": []object{}, "tool_choice": "none"}
	}
	return m
}

func realtimeInput(eventID string, kind providerActionKind, pcm []byte) object {
	m := object{"event_id": eventID}
	switch kind {
	case providerAppend:
		m["type"] = "input_audio_buffer.append"
		m["audio"] = base64.StdEncoding.EncodeToString(pcm)
	case providerClear:
		m["type"] = "input_audio_buffer.clear"
	case providerCommit:
		m["type"] = "input_audio_buffer.commit"
	}
	return m
}

func realtimeToolOutput(id, callID, output string) object {
	item := object{"type": "function_call_output", "call_id": callID, "output": output}
	if id != "" {
		item["id"] = id
	}
	return object{"type": "conversation.item.create", "item": item}
}

func decodeRealtimeHeader(raw []byte, grok bool, response string) (realtimeHeader, grokMediaAddress, error) {
	var h realtimeHeader
	var media grokMediaAddress

	if grok {
		media, _ = readGrokMediaAddress(raw, response)
	}
	if media.ambiguous {
		if !json.Valid(raw) {
			return h, media, errRealtime
		}
		h.Type = media.kind
	} else if json.Unmarshal(raw, &h) != nil {
		return h, media, errRealtime
	}
	return h, media, nil
}

type realtimeCallEvent struct {
	Response struct {
		Status string `json:"status"`
		Output []struct {
			Type   string `json:"type"`
			Status string `json:"status"`
			calls.Call
		} `json:"output"`
	} `json:"response"`
}

// A completed tool can stand alone or accompany one assistant audio item.
func decodeRealtimeCall(raw []byte, fact *providerFact) (*calls.Call, error) {
	var event realtimeCallEvent
	if json.Unmarshal(raw, &event) != nil {
		return nil, errRealtime
	}
	for index, item := range event.Response.Output {
		if item.Type != "function_call" {
			continue
		}
		if event.Response.Status != "completed" || item.Status != "completed" ||
			!validRealtimeID(item.ItemID) || !validRealtimeID(item.CallID) || !validRealtimeID(item.Name) || len(item.Arguments) > 2048 {
			return nil, errRealtime
		}
		switch len(event.Response.Output) {
		case 1:
			return &item.Call, nil
		case 2:
			var media realtimeEnvelope
			if json.Unmarshal(raw, &media) != nil {
				return nil, errRealtime
			}
			other := 1 - index
			media.Response.Output = media.Response.Output[other : other+1]
			part, text, err := media.terminalAudio()
			if err != nil || part.item == "" {
				return nil, errRealtime
			}
			fact.part, fact.text = part, text
			return &item.Call, nil
		default:
			return nil, errRealtime
		}
	}
	return nil, nil
}

func decodeRealtimeMedia(raw []byte, f *providerFact) error {
	var m realtimeEnvelope
	if err := json.Unmarshal(raw, &m); err != nil {
		return err
	}
	if m.Type == "response.done" {
		f.kind = factTerminal
		f.cancelled = m.Response.Status == "cancelled"
		part, text, err := m.terminalAudio()
		f.part, f.text = part, text
		return err
	}
	if !validRealtimeID(m.ItemID) || m.ContentIndex == nil || *m.ContentIndex < 0 {
		return errRealtime
	}
	f.part = assistantPart{m.ItemID, *m.ContentIndex}
	f.kind = factPartDone
	if m.Type == "response.output_audio.delta" || m.Type == "response.audio.delta" {
		f.kind = factPCM
		pcm, err := base64.StdEncoding.Strict().DecodeString(m.Delta)
		if err != nil || len(pcm) == 0 || len(pcm)%2 != 0 {
			return errRealtime
		}
		f.pcm = pcm
	}
	return nil
}
