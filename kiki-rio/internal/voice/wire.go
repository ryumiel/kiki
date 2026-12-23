package voice

import (
	"bufio"
	"bytes"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math"
	"slices"
	"strconv"
	"strings"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/voiceruntime"
	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

const (
	wireVersion    = 3
	maxPromptBytes = 2048
	maxLine        = 65536
	maxFrame       = 480
	maxUtterance   = 480000
	maxID          = 2147483647
)

var errWire = errors.New("invalid voice message")

type object = map[string]any

// The caller consumes the frame before the reader is advanced again.
func readLine(r *bufio.Reader) ([]byte, error) {
	line, err := r.ReadSlice('\n')
	if err == io.EOF && len(line) > 0 {
		return nil, io.ErrUnexpectedEOF
	}
	if err != nil {
		return nil, err
	}
	if len(line) > maxLine || !utf8.Valid(line) {
		return nil, errWire
	}
	return line[:len(line)-1], nil
}

func fields(m object, required, optional string) bool {
	return voiceruntime.Fields(m, required, optional)
}

func integer(v any, min, max int) bool {
	n, ok := v.(float64)
	return ok && n == math.Trunc(n) && n >= float64(min) && n <= float64(max)
}
func operation(v any) bool {
	s, ok := v.(string)
	if !ok || len(s) != 32 || s != strings.ToLower(s) {
		return false
	}
	_, err := hex.DecodeString(s)
	return err == nil
}
func featureList(v any) bool {
	list, ok := v.([]any)
	if !ok || len(list) > 32 {
		return false
	}
	seen := make(map[string]struct{}, len(list))
	for _, entry := range list {
		id, ok := entry.(string)
		if !ok || len(id) == 0 || len(id) > 64 {
			return false
		}
		for i, ch := range id {
			if (ch >= 'a' && ch <= 'z') || (ch >= '0' && ch <= '9') || (i > 0 && strings.ContainsRune("._/-", ch)) {
				continue
			}
			return false
		}
		if _, duplicate := seen[id]; duplicate {
			return false
		}
		seen[id] = struct{}{}
	}
	return true
}

func prompts(v any) bool {
	m, ok := v.(map[string]any)
	if !ok || !fields(m, "", "user_profile ai_persona") {
		return false
	}
	for _, v := range m {
		s, ok := v.(string)
		if !ok || len(s) > maxPromptBytes {
			return false
		}
	}
	return true
}
func interruption(v any, allowNone bool) bool {
	m, ok := v.(map[string]any)
	if !ok {
		return false
	}
	switch m["kind"] {
	case "none":
		return allowNone && fields(m, "kind", "")
	case "position_estimated":
		return fields(m, "kind output_id played_samples", "") && integer(m["output_id"], 1, maxID) && integer(m["played_samples"], 0, maxID)
	case "position_unavailable":
		return fields(m, "kind output_id", "") && integer(m["output_id"], 1, maxID)
	}
	return false
}
func route(v any) bool {
	m, ok := v.(map[string]any)
	if !ok {
		return false
	}
	if fields(m, "recipient_class", "") {
		s, ok := m["recipient_class"].(string)
		return ok && s != ""
	}
	if index, indexed := m["radio_index"]; indexed {
		if !fields(m, "ptt_channel radio_index", "recipient_class") || !integer(index, 0, 9007199254740990) {
			return false
		}
		if class, exists := m["recipient_class"]; exists {
			if name, ok := class.(string); !ok || name == "" {
				return false
			}
		}
	} else if !fields(m, "ptt_channel", "") {
		return false
	}
	ch, ok := m["ptt_channel"].(map[string]any)
	if !ok || !fields(ch, "channel radio_name frequency_mhz recipient recipient_type recipient_category", "") {
		return false
	}
	switch ch["channel"] {
	case "TX1", "TX2", "TX3", "TX4":
	default:
		return false
	}
	switch ch["recipient_type"] {
	case "Radio", "Ics", "SystemAgent":
	default:
		return false
	}
	for _, k := range []string{"radio_name", "recipient", "recipient_category"} {
		if _, ok := ch[k].(string); !ok && ch[k] != nil {
			return false
		}
	}
	_, number := ch["frequency_mhz"].(float64)
	return number || ch["frequency_mhz"] == nil
}

type command struct {
	world                    *worldmodel.Definition
	memoryPins               memory.Snapshot // Local admission only, never decoded from the wire.
	kind                     string
	data                     object
	pcm                      []byte
	invalidCapabilityBody    bool
	rejectedPublicationReply string
}

func uniqueVoiceFields(line []byte, only ...string) bool {
	decoder := json.NewDecoder(bytes.NewReader(line))
	if start, err := decoder.Token(); err != nil || start != json.Delim('{') {
		return false
	}
	seen := make(map[string]struct{})
	for decoder.More() {
		token, err := decoder.Token()
		key, ok := token.(string)
		if err != nil || !ok {
			return false
		}
		if len(only) == 0 || slices.Contains(only, key) {
			if _, duplicate := seen[key]; duplicate {
				return false
			}
			seen[key] = struct{}{}
		}
		var value json.RawMessage
		if decoder.Decode(&value) != nil {
			return false
		}
	}
	return true
}

func (c command) num(k string) int { return int(c.data[k].(float64)) }
func (d relayPayloadPolicy) decodeShared(line []byte, shared bool) (command, error) {
	return d.decodeControl(line, shared, wireVersion)
}

func (d relayPayloadPolicy) decodeControl(line []byte, shared bool, version int) (command, error) {
	var m object
	if !utf8.Valid(line) {
		return command{}, errWire
	}
	if json.Unmarshal(line, &m) != nil {
		return d.decodeCapabilityPublication(line, shared)
	}
	kind, _ := m["type"].(string)
	if strings.HasPrefix(kind, "character_") {
		return characterFrame(line, m, kind, shared)
	}
	if retiredPublicationReply(kind) != "" {
		return d.decodeCapabilityPublication(line, shared)
	}
	if isActivityCommand(kind) {
		return d.decodeActivityCommand(line, m, kind, shared)
	}
	if kind == privateTaskRequest {
		if !shared || !uniqueCapabilityFields(line) || !validPrivateTaskRequest(line, m) {
			return command{}, errWire
		}
		return command{kind: kind, data: m}, nil
	}
	if kind == generalGet || kind == generalPut {
		if !shared || !integer(m["request_id"], 1, maxID) || !uniqueCapabilityFields(line) ||
			!realtimeTranscript(line).hasPairedSurrogates() || kind == generalPut && !operation(m["expected_revision"]) {
			return command{}, errWire
		}
		return command{kind: kind, data: m}, nil
	}
	if kind == baseDefinitionRequest {
		if !shared || !uniqueCapabilityFields(line) || !validBaseDefinitionRequest(m) {
			return command{}, errWire
		}
		return command{kind: kind, data: m}, nil
	}
	if ((shared && kind == "hello") || kind == confirmationGet || kind == confirmationSet || kind == voiceSelect || kind == "manual_core_auth_begin" || kind == "manual_core_auth_prove") && !uniqueVoiceFields(line) {
		return command{}, errWire
	}
	if kind == capabilityResult && !uniqueCapabilityFields(line) {
		return command{}, errWire
	}
	c := command{kind: kind, data: m}
	// Each admitted shape is closed. JSON numbers here are bounded to 31 bits.
	var required, optional string
	valid := true
	switch kind {
	case "hello":
		required = "request_id version"
		optional = "optional_features"
		valid = m["version"] == float64(version) ||
			(shared && integer(m["version"], 1, maxID))
		if v, exists := m["optional_features"]; exists {
			valid = valid && (shared || version == wireVersion) && featureList(v)
		}
	case confirmationGet:
		required = "request_id"
	case confirmationSet:
		required = "request_id value"
		_, valid = m["value"].(bool)
	case capabilityPublish, coreRelayPublish:
		return d.decodeCapabilityPublication(line, shared)
	case "saved_catalog_refresh_reply":
		required = "request_id result"
		var envelope map[string]json.RawMessage
		if !shared || !uniqueCapabilityFields(line) || json.Unmarshal(line, &envelope) != nil {
			return command{}, errWire
		}
		if _, ok := publicationRequestID(envelope["request_id"]); !ok {
			return command{}, errWire
		}
		switch m["result"] {
		case "current":
			required += " publication_id"
			valid = valid && operation(m["publication_id"])
		case "unavailable":
		default:
			valid = false
		}
	case capabilityResult:
		required = "conversation_id call_id provider_id publication_id result"
		if m["result"] == "executed" {
			required += " output"
			output, ok := m["output"].(object)
			valid = ok && output != nil
		} else if m["result"] == "unknown" {
			required += " reason"
			valid = m["reason"] == "start_unconfirmed" || m["reason"] == "completion_unconfirmed" ||
				m["reason"] == "dispatch_unconfirmed"
		} else if m["result"] == "rejected" {
			optional = "reason"
			if reason, supplied := m["reason"]; supplied {
				switch reason {
				case "unavailable", "invalid_inputs", "definition_changed_before_execution", "target_changed", "deadline_elapsed", "start_failed", "nonzero_exit":
				default:
					valid = false
				}
			}
		} else {
			valid = false
		}
		valid = valid && shared && operation(m["conversation_id"]) && operation(m["provider_id"]) &&
			operation(m["publication_id"]) && validCapabilityCallID(m["call_id"])
	case "conversation_restart":
		required = "request_id conversation_id"
		valid = operation(m["conversation_id"])
	case voiceSelect:
		required = "request_id conversation_id voice_revision"
		valid = shared && operation(m["conversation_id"]) && validVoiceRevision(m["voice_revision"])
	case "media_ready":
		required = "request_id ready"
		_, valid = m["ready"].(bool)
	case "start":
		required = "request_id"
		optional = "prompts"
		if v, ok := m["prompts"]; ok {
			valid = prompts(v)
		}
		if v, exists := m["prompt_sets"]; exists && shared {
			optional = "prompt_sets"
			sets, ok := v.(object)
			valid = ok && fields(sets, "general dcs", "") && prompts(sets["general"]) &&
				prompts(sets["dcs"]) && uniqueVoiceFields(line)
		}
	case "end", "outcomes":
		required = "request_id operation_id"
	case "utterance_start":
		required = "request_id operation_id utterance_id interruption"
		optional = "context"
		valid = interruption(m["interruption"], true)
		if v, ok := m["context"]; ok {
			valid = valid && route(v)
		}
	case "input_abort":
		required = "request_id operation_id utterance_id"
	case "utterance_end":
		required = "request_id operation_id utterance_id final_samples"
		valid = integer(m["final_samples"], 0, maxUtterance)
	case "input_audio":
		if version != wireVersion {
			return command{}, errWire
		}
		required = "operation_id utterance_id start_sample pcm_base64"
		s, ok := m["pcm_base64"].(string)
		if !ok || len(s) > 4*((maxFrame*2+2)/3) {
			return command{}, errWire
		}
		b, err := base64.StdEncoding.Strict().DecodeString(s)
		valid = err == nil && len(b) > 0 && len(b)%2 == 0 && len(b) <= maxFrame*2 && base64.StdEncoding.EncodeToString(b) == s && integer(m["start_sample"], 0, maxID)
		c.pcm = b
	case "playback":
		if m["state"] == "aborted" {
			required = "operation_id state interruption"
			valid = interruption(m["interruption"], false)
		} else {
			required = "operation_id output_id played_samples state"
			valid = (m["state"] == "complete" || m["state"] == "playing") && integer(m["output_id"], 1, maxID) && integer(m["played_samples"], 0, maxID)
		}
	case "heartbeat":
	case "manual_core_auth_begin":
		required = "request_id"
		valid = !shared
	case "manual_core_auth_prove":
		required = "request_id proof"
		proof, ok := m["proof"].(string)
		valid = !shared && ok && len(proof) == 64 && proof == strings.ToLower(proof)
		if valid {
			_, err := hex.DecodeString(proof)
			valid = err == nil
		}
	default:
		return command{}, errWire
	}
	if !valid || !fields(m, strings.TrimSpace("type "+required), optional) {
		return command{}, errWire
	}
	for _, k := range []string{"request_id", "utterance_id"} {
		if v, ok := m[k]; ok && !integer(v, 1, maxID) {
			return command{}, errWire
		}
	}
	if v, ok := m["operation_id"]; ok && !operation(v) && !(kind == "end" && v == nil) {
		return command{}, errWire
	}
	return c, nil
}

// A uniquely addressed publication can reject an invalid body without
// detaching its provider. Validate the address before converting the body.
func retiredPublicationReply(kind string) string {
	for _, v2 := range []string{coreRelayPublish, capabilityPublish} {
		family := strings.TrimSuffix(v2, "_v2")
		if kind == family {
			return family + "_reply"
		}
	}
	return ""
}

func (d relayPayloadPolicy) decodeCapabilityPublication(line []byte, shared bool) (command, error) {
	var envelope map[string]json.RawMessage
	var kind string
	if !shared || json.Unmarshal(line, &envelope) != nil ||
		json.Unmarshal(envelope["type"], &kind) != nil ||
		!uniqueVoiceFields(line, "type", "request_id") {
		return command{}, errWire
	}
	requestID, ok := publicationRequestID(envelope["request_id"])
	if !ok {
		return command{}, errWire
	}
	c := command{kind: kind, data: object{"request_id": requestID}}
	if reply := retiredPublicationReply(kind); reply != "" {
		c.rejectedPublicationReply = reply
		c.invalidCapabilityBody = true
		return c, nil
	}
	if kind != coreRelayPublish && kind != capabilityPublish {
		return command{}, errWire
	}
	if kind == coreRelayPublish {
		var body object
		c.invalidCapabilityBody = !uniqueCapabilityFields(line) || json.Unmarshal(line, &body) != nil ||
			!d.validCoreRelayPublication(body)
		if raw, ok := body["world_model"]; ok && !c.invalidCapabilityBody {
			c.world = worldmodel.Normalize(raw)
			c.invalidCapabilityBody = c.world == nil || !validClockRegistration(c.world, body) || body["availability"] != "available" || body["activity_definition"] == nil
		}
		if !c.invalidCapabilityBody {
			body["request_id"] = requestID
			c.data = body
		}
		return c, nil
	}
	var items []any
	var ctx object
	c.invalidCapabilityBody = len(envelope) != 4 || json.Unmarshal(envelope["context"], &ctx) != nil || !validPublicationContext(ctx) || !uniqueCapabilityFields(line) ||
		json.Unmarshal(envelope["capabilities"], &items) != nil || items == nil
	if !c.invalidCapabilityBody {
		c.data["context"] = ctx
		c.data["capabilities"] = items
	}
	return c, nil
}

// Normalize an already syntax-checked JSON number without rounding a
// fractional request ID to a neighboring integer.
func publicationRequestID(raw json.RawMessage) (uint64, bool) {
	return exactVoiceInteger(raw, 1, maxID)
}

func exactVoiceInteger(raw json.RawMessage, min, max uint64) (uint64, bool) {
	number := string(raw)
	if min == 0 {
		mantissa := number
		if i := strings.IndexAny(number, "eE"); i >= 0 {
			mantissa = number[:i]
		}
		if mantissa != "" && strings.Trim(mantissa, "-0.") == "" {
			return 0, true
		}
	}
	if number == "" || number[0] < '0' || number[0] > '9' {
		return 0, false
	}
	var exponent int64
	if index := strings.IndexAny(number, "eE"); index >= 0 {
		var err error
		exponent, err = strconv.ParseInt(number[index+1:], 10, 32)
		if err != nil {
			return 0, false
		}
		number = number[:index]
	}
	whole, fraction, _ := strings.Cut(number, ".")
	digits := strings.TrimLeft(whole+fraction, "0")
	significant := strings.TrimRight(digits, "0")
	scale := exponent - int64(len(fraction)) + int64(len(digits)-len(significant))
	if significant == "" || scale < 0 || int64(len(significant))+scale > 16 {
		return 0, false
	}
	id, err := strconv.ParseUint(significant+strings.Repeat("0", int(scale)), 10, 53)
	return id, err == nil && id >= min && id <= max
}

func encode(w io.Writer, m object) error {
	b, err := json.Marshal(m)
	if err != nil {
		return err
	}
	if len(b)+1 > maxLine {
		return fmt.Errorf("%w: outgoing line too large", errWire)
	}
	_, err = io.Copy(w, bytes.NewReader(append(b, '\n')))
	return err
}
