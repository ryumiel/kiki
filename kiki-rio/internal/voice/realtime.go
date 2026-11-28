package voice

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"net"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	"github.com/coder/websocket"
)

const maxRealtimeID = 128
const maxRealtimeResponses = 4096
const realtimeSetupTimeout = 9 * time.Second

var errRealtime = errors.New("invalid realtime provider event")

type realtimeConnect func(context.Context, object) (*websocket.Conn, error)

// The injected connection is already configured. Each Start independently
// owns its setup time and the resulting socket.
func serveRealtime(ctx context.Context, ln net.Listener, connect realtimeConnect, deadline func() (<-chan time.Time, func())) error {
	return serveVoice(ctx, ln, serviceConfig{
		deadline: deadline,
		setup: func(ctx context.Context, prompts object) (voiceProvider, error) {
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
	})
}

// The caller supplies the connected transport. Authentication and endpoint
// selection are intentionally outside this internal serving boundary.
type realtimeProvider struct {
	conn     *websocket.Conn
	expected atomic.Uint64
}

func newRealtimeProvider(conn *websocket.Conn) *realtimeProvider {
	conn.SetReadLimit(maxLine)
	return &realtimeProvider{conn: conn}
}

func (p *realtimeProvider) close() { p.conn.CloseNow() }

func writeRealtime(ctx context.Context, conn *websocket.Conn, m object) error {
	ctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	b, err := json.Marshal(m)
	if err != nil {
		return err
	}
	return conn.Write(ctx, websocket.MessageText, b)
}

func (p *realtimeProvider) create(ctx context.Context, token uint64, pcm []byte, _ func(providerFact) bool) error {
	p.expected.Store(token)
	// Bound each provider message even for a maximum-size committed v3 turn.
	const chunk = 24 * maxFrame * 2
	for offset := 0; offset < len(pcm); offset += chunk {
		m := object{"type": "input_audio_buffer.append", "audio": base64.StdEncoding.EncodeToString(pcm[offset:min(len(pcm), offset+chunk)])}
		if err := writeRealtime(ctx, p.conn, m); err != nil {
			return err
		}
	}
	if err := writeRealtime(ctx, p.conn, object{"type": "input_audio_buffer.commit"}); err != nil {
		return err
	}
	id := strconv.FormatUint(token, 10)
	return writeRealtime(ctx, p.conn, object{"type": "response.create", "event_id": "rio-" + id, "response": object{"metadata": object{"turn": id}}})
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
	for {
		kind, raw, err := p.conn.Read(ctx)
		if err != nil {
			return err
		}
		var h realtimeHeader
		if kind != websocket.MessageText || json.Unmarshal(raw, &h) != nil {
			return errRealtime
		}
		expected := p.expected.Load()
		var fact providerFact
		switch h.Type {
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
		if !emit(fact) {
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
