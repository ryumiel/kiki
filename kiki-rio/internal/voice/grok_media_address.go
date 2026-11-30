package voice

import (
	"bytes"
	"encoding/json"
	"io"
	"strings"
)

type grokMediaAddress struct {
	kind         string
	id           string
	ambiguous    bool
	namesCurrent bool
}

// Inspect only the addressing members of an already read-limited frame. The
// regular JSON decoder folds member names and merges duplicate members, which
// can erase the evidence that an ambiguous frame addressed the active reply.
func readGrokMediaAddress(raw []byte, current string) (grokMediaAddress, bool) {
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.UseNumber()
	if first, err := decoder.Token(); err != nil || first != json.Delim('{') {
		return grokMediaAddress{}, false
	}
	var address grokMediaAddress
	var top, wrappers, nested int
	var invalidType bool
	observeID := func(value json.Token, count *int) {
		*count += 1
		id, ok := value.(string)
		if !ok || !validRealtimeID(id) {
			address.ambiguous = true
			return
		}
		address.namesCurrent = address.namesCurrent || id == current
		address.ambiguous = address.ambiguous || (address.id != "" && address.id != id)
		address.id = id
	}
	for decoder.More() {
		key, value, err := grokAddressMember(decoder)
		if err != nil {
			return grokMediaAddress{}, false
		}
		switch {
		case strings.EqualFold(key, "type"):
			if kind, ok := value.(string); ok {
				address.kind = kind
			} else if value != nil {
				invalidType = true
			}
		case strings.EqualFold(key, "response_id"):
			observeID(value, &top)
		case strings.EqualFold(key, "response"):
			wrappers++
			if value == json.Delim('{') {
				for decoder.More() {
					key, value, err := grokAddressMember(decoder)
					if err != nil {
						return grokMediaAddress{}, false
					}
					if strings.EqualFold(key, "id") {
						observeID(value, &nested)
					}
					if !skipGrokAddressValue(decoder, value) {
						return grokMediaAddress{}, false
					}
				}
				if end, err := decoder.Token(); err != nil || end != json.Delim('}') {
					return grokMediaAddress{}, false
				}
				continue
			}
			address.ambiguous = address.ambiguous || value != nil
		}
		if !skipGrokAddressValue(decoder, value) {
			return grokMediaAddress{}, false
		}
	}
	if end, err := decoder.Token(); err != nil || end != json.Delim('}') {
		return grokMediaAddress{}, false
	}
	if _, err := decoder.Token(); err != io.EOF || invalidType {
		return grokMediaAddress{}, false
	}
	switch address.kind {
	case "response.output_audio.delta", "response.output_audio.done", "response.audio.delta", "response.audio.done",
		"response.output_audio_transcript.done", "response.audio_transcript.done", "response.done", "response.function_call_arguments.done":
		address.ambiguous = address.ambiguous || top > 1 || wrappers > 1 || nested > 1
		return address, true
	default:
		return grokMediaAddress{}, false
	}
}

func grokAddressMember(decoder *json.Decoder) (string, json.Token, error) {
	key, err := decoder.Token()
	if err != nil {
		return "", nil, err
	}
	value, err := decoder.Token()
	return key.(string), value, err
}

func skipGrokAddressValue(decoder *json.Decoder, value json.Token) bool {
	if value != json.Delim('{') && value != json.Delim('[') {
		return true
	}
	for depth := 1; depth > 0; {
		token, err := decoder.Token()
		if err != nil {
			return false
		}
		switch token {
		case json.Delim('{'), json.Delim('['):
			depth++
		case json.Delim('}'), json.Delim(']'):
			depth--
		}
	}
	return true
}
