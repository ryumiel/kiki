package voice

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"strconv"
	"strings"
	"sync/atomic"
	"time"
	"unicode/utf8"

	"github.com/coder/websocket"
)

const maxRealtimeID = 128
const maxRealtimeResponses = 4096
const maxRealtimeInputIDs = 8192
const realtimeSetupTimeout = 9 * time.Second

var errRealtime = errors.New("invalid realtime provider event")

type realtimeConnect func(context.Context, object) (*websocket.Conn, error)

// The injected connection is already configured. Each Start independently
// owns its setup time and the resulting socket.
func serveRealtime(ctx context.Context, ln net.Listener, connect realtimeConnect, deadline func() (<-chan time.Time, func())) error {
	return serveVoice(ctx, ln, realtimeServiceConfig(connect, deadline))
}

func realtimeServiceConfig(connect realtimeConnect, deadline func() (<-chan time.Time, func())) serviceConfig {
	return serviceConfig{
		deadline: deadline,
		setup: func(ctx context.Context, prompts object) (streamingProvider, error) {
			ctx, cancel := context.WithTimeout(ctx, realtimeSetupTimeout)
			defer cancel()
			conn, err := connect(ctx, prompts)
			if err != nil {
				if conn != nil {
					conn.CloseNow()
				}
				return nil, err
			}
			if conn == nil {
				return nil, errRealtime
			}
			return newRealtimeProvider(conn), nil
		},
	}
}

// The caller supplies the connected transport. Authentication and endpoint
// selection are intentionally outside this internal serving boundary.
type realtimeProvider struct {
	conn *websocket.Conn

	expected      atomic.Uint64
	inputDispatch atomic.Pointer[providerActionID]
}

func newRealtimeProvider(conn *websocket.Conn) *realtimeProvider {
	conn.SetReadLimit(maxLine)
	return &realtimeProvider{conn: conn}
}

func (p *realtimeProvider) close() { p.conn.CloseNow() }

func (p *realtimeProvider) writeAction(ctx context.Context, a providerAction) error {
	m := object{"event_id": inputEventID(a.providerActionID)}
	switch a.kind {
	case providerAppend:
		m["type"] = "input_audio_buffer.append"
		m["audio"] = base64.StdEncoding.EncodeToString(a.pcm)
	case providerCommit:
		m["type"] = "input_audio_buffer.commit"
	case providerClear:
		m["type"] = "input_audio_buffer.clear"
	case providerCreate:
		id := strconv.FormatUint(a.turn, 10)
		m = object{"type": "response.create", "event_id": "rio-" + id, "response": object{"metadata": object{"turn": id}}}
	default:
		return errRealtime
	}
	raw, err := json.Marshal(m)
	if err != nil {
		return err
	}
	writeBy := time.Now().Add(5 * time.Second)
	if !a.cutoff.at.IsZero() && a.cutoff.at.Before(writeBy) {
		writeBy = a.cutoff.at
	}
	ctx, cancel := context.WithDeadline(ctx, writeBy)
	defer cancel()
	// A command that has not entered transport by its input cutoff is
	// still provably unsent, even if the owner has not handled its timer.
	if a.cutoff.expired() {
		return context.DeadlineExceeded
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	if !a.dispatch.start() {
		return nil
	}
	switch a.kind {
	case providerCreate:
		p.expected.Store(a.turn)
	case providerCommit, providerClear:
		id := a.providerActionID
		p.inputDispatch.Store(&id)
	}
	return p.conn.Write(ctx, websocket.MessageText, raw)
}

func inputEventID(id providerActionID) string {
	return fmt.Sprintf("input-%d-%d-%d", id.turn, id.kind, id.appendIndex)
}

func parseInputEventID(value string) (providerActionID, bool) {
	parts := strings.Split(value, "-")
	if len(parts) != 4 || parts[0] != "input" {
		return providerActionID{}, false
	}
	turn, turnErr := strconv.ParseUint(parts[1], 10, 64)
	kind, kindErr := strconv.ParseUint(parts[2], 10, 8)
	index, indexErr := strconv.Atoi(parts[3])
	id := providerActionID{providerActionKind(kind), turn, index}
	if turnErr != nil || kindErr != nil || indexErr != nil || turn == 0 ||
		id.kind < providerAppend || id.kind > providerClear ||
		(id.kind == providerAppend && (index <= 0 || index > maxUtterance)) ||
		(id.kind != providerAppend && index != 0) || inputEventID(id) != value {
		return providerActionID{}, false
	}
	return id, true
}

type realtimeInputHistory struct {
	acks  map[string]struct{}
	items map[string]struct{}
}

func (h realtimeInputHistory) ack(raw []byte, kind providerFactKind) (providerFact, error) {
	var m struct {
		Event string          `json:"event_id"`
		Item  json.RawMessage `json:"item_id"`
	}
	if json.Unmarshal(raw, &m) != nil || !validRealtimeID(m.Event) {
		return providerFact{}, nil
	}
	if _, reused := h.acks[m.Event]; reused {
		return providerFact{}, nil
	}
	if len(h.acks) >= maxRealtimeInputIDs {
		return providerFact{}, errRealtime
	}
	h.acks[m.Event] = struct{}{}
	fact := providerFact{kind: kind}
	if kind == factCommitted {
		if json.Unmarshal(m.Item, &fact.item) != nil || !validRealtimeID(fact.item) {
			return providerFact{}, nil
		}
		if _, reused := h.items[fact.item]; reused {
			return providerFact{}, nil
		}
		h.items[fact.item] = struct{}{}
	}
	return fact, nil
}

func realtimePilotFinal(raw []byte) providerFact {
	var m struct {
		Item  string  `json:"item_id"`
		Index *int    `json:"content_index"`
		Text  *string `json:"transcript"`
	}
	if !utf8.Valid(raw) || json.Unmarshal(raw, &m) != nil || !validRealtimeID(m.Item) ||
		m.Index == nil || *m.Index != 0 || m.Text == nil || utf8.RuneCountInString(*m.Text) > 4096 {
		return providerFact{}
	}
	return providerFact{kind: factPilotFinal, item: m.Item, text: *m.Text}
}

type realtimeHeader struct {
	Type       string `json:"type"`
	ResponseID string `json:"response_id"`
	Response   struct {
		ID       string          `json:"id"`
		Metadata json.RawMessage `json:"metadata"`
	} `json:"response"`
	Error struct {
		EventID string `json:"event_id"`
	} `json:"error"`
}

func createEventToken(eventID string) uint64 {
	raw, ok := strings.CutPrefix(eventID, "rio-")
	if !ok {
		return 0
	}
	token, err := strconv.ParseUint(raw, 10, 64)
	if err != nil || raw != strconv.FormatUint(token, 10) {
		return 0
	}
	return token
}

type realtimeEnvelope struct {
	Type         string `json:"type"`
	ResponseID   string `json:"response_id"`
	ItemID       string `json:"item_id"`
	ContentIndex *int   `json:"content_index"`
	Delta        string `json:"delta"`
	Response     struct {
		ID       string            `json:"id"`
		Status   string            `json:"status"`
		Metadata map[string]string `json:"metadata"`
		Output   []struct {
			ID      string `json:"id"`
			Type    string `json:"type"`
			Role    string `json:"role"`
			Status  string `json:"status"`
			Content []struct {
				Type       string  `json:"type"`
				Text       *string `json:"text"`
				Transcript *string `json:"transcript"`
			} `json:"content"`
		} `json:"output"`
	} `json:"response"`
}

func validRealtimeID(id string) bool { return len(id) > 0 && len(id) <= maxRealtimeID }

func (m realtimeEnvelope) terminalPart() (assistantPart, error) {
	if m.Response.Status != "completed" || m.Response.Output == nil {
		return assistantPart{}, errRealtime
	}
	var part assistantPart
	for _, item := range m.Response.Output {
		if !validRealtimeID(item.ID) || item.Type != "message" || item.Role != "assistant" || item.Status != "completed" || item.Content == nil {
			return assistantPart{}, errRealtime
		}
		for index, c := range item.Content {
			if c.Type == "output_text" {
				if c.Text == nil {
					return assistantPart{}, errRealtime
				}
				continue
			}
			if c.Type != "output_audio" || c.Transcript == nil {
				return assistantPart{}, errRealtime
			}
			if part.item != "" {
				return assistantPart{}, errRealtime
			}
			part = assistantPart{item.ID, index}
		}
	}
	return part, nil
}

func (p *realtimeProvider) run(ctx context.Context, emit func(providerFact) bool) error {
	var token uint64
	var response string
	seenResponses := make(map[string]struct{})
	inputHistory := realtimeInputHistory{acks: make(map[string]struct{}), items: make(map[string]struct{})}
	for {
		kind, raw, err := p.conn.Read(ctx)
		if err != nil {
			return err
		}
		dispatched := p.inputDispatch.Load()
		var h realtimeHeader
		if kind != websocket.MessageText || json.Unmarshal(raw, &h) != nil {
			return errRealtime
		}
		expected := p.expected.Load()
		var fact providerFact
		switch h.Type {
		case "input_audio_buffer.committed", "input_audio_buffer.cleared":
			ackKind := factCommitted
			if h.Type == "input_audio_buffer.cleared" {
				ackKind = factCleared
			}
			fact, err = inputHistory.ack(raw, ackKind)
			if err != nil {
				return err
			}
			// Success ACKs have no client request ID. Freeze the wire slot
			// observed at receipt before forwarding to the service owner.
			if dispatched != nil {
				fact.action = *dispatched
			}
		case "conversation.item.input_audio_transcription.completed":
			fact = realtimePilotFinal(raw)
		case "response.created":
			if expected <= token {
				continue
			}
			var metadata map[string]string
			if json.Unmarshal(h.Response.Metadata, &metadata) != nil || metadata["turn"] != strconv.FormatUint(expected, 10) {
				continue
			}
			_, reused := seenResponses[h.Response.ID]
			if !validRealtimeID(h.Response.ID) || reused || len(seenResponses) >= maxRealtimeResponses {
				return errRealtime
			}
			seenResponses[h.Response.ID] = struct{}{}
			token, response = expected, h.Response.ID
			fact = providerFact{kind: factCreated, token: token, response: response}
		case "response.output_audio.delta", "response.output_audio.done", "response.done":
			id := h.ResponseID
			if h.Type == "response.done" {
				id = h.Response.ID
			}
			if response == "" || id != response || token != expected {
				continue
			}
			fact = providerFact{token: token, response: response}
			if err := decodeRealtimeMedia(raw, &fact); err != nil {
				// Settlement and acceptance of another turn may race this decode.
				// Preserve the originating token even for invalid payloads.
				fact.kind = factInvalid
			}
		case "error":
			if id, ok := parseInputEventID(h.Error.EventID); ok {
				fact = providerFact{kind: factInputError, action: id}
				break
			}
			origin := createEventToken(h.Error.EventID)
			if origin == 0 || origin > expected {
				return errRealtime
			}
			if origin != expected {
				continue
			}
			fact = providerFact{kind: factInvalid, token: origin}
		default:
			continue
		}
		if fact.kind != 0 && !emit(fact) {
			return ctx.Err()
		}
	}
}

func decodeRealtimeMedia(raw []byte, f *providerFact) error {
	var m realtimeEnvelope
	if err := json.Unmarshal(raw, &m); err != nil {
		return err
	}
	if m.Type == "response.done" {
		f.kind = factTerminal
		part, err := m.terminalPart()
		f.part = part
		return err
	}
	if !validRealtimeID(m.ItemID) || m.ContentIndex == nil || *m.ContentIndex < 0 {
		return errRealtime
	}
	f.part = assistantPart{m.ItemID, *m.ContentIndex}
	f.kind = factPartDone
	if m.Type == "response.output_audio.delta" {
		f.kind = factPCM
		pcm, err := base64.StdEncoding.Strict().DecodeString(m.Delta)
		if err != nil || len(pcm) == 0 || len(pcm)%2 != 0 {
			return errRealtime
		}
		f.pcm = pcm
	}
	return nil
}
