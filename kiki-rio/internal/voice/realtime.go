package voice

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"net"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"
	"unicode/utf8"

	"github.com/coder/websocket"
)

const maxRealtimeID = 128
const maxRealtimeResponses = 4096
const maxRealtimeInputIDs = 8192
const maxTranscriptRunes = 4096
const realtimeSetupTimeout = 9 * time.Second

var errRealtime = errors.New("invalid realtime provider event")

type realtimeConnect func(context.Context, object) (*websocket.Conn, error)

// The injected connection is already configured. Each Start independently
// owns its setup time and the resulting socket.
func serveRealtime(ctx context.Context, ln net.Listener, connect realtimeConnect, deadline func() (<-chan time.Time, func())) error {
	return serveVoice(ctx, ln, realtimeServiceConfig(connect, deadline))
}

func realtimeServiceConfig(connect realtimeConnect, deadline func() (<-chan time.Time, func())) serviceConfig {
	return realtimeConfig(connect, deadline, false)
}

func grokServiceConfig(connect realtimeConnect, deadline func() (<-chan time.Time, func())) serviceConfig {
	return realtimeConfig(connect, deadline, true)
}

func realtimeConfig(connect realtimeConnect, deadline func() (<-chan time.Time, func()), grok bool) serviceConfig {
	return serviceConfig{
		truncateAnyPart:  grok,
		respondsOnCommit: grok,
		deadline:         deadline,
		setupTimeout:     realtimeSetupTimeout,
		setup: func(ctx context.Context, prompts object) (streamingProvider, error) {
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
			provider := newRealtimeProvider(conn)
			provider.grok = grok
			return provider, nil
		},
	}
}

// The caller supplies the connected transport. Authentication and endpoint
// selection are intentionally outside this internal serving boundary.
type realtimeProvider struct {
	conn *websocket.Conn
	grok bool

	expected      atomic.Uint64
	inputDispatch atomic.Pointer[providerActionID]
	editMu        sync.Mutex // Serializes receipt snapshot changes by the writer and owner.
	edits         atomic.Pointer[map[historyEdit]realtimeEdit]
	editEvents    map[string]struct{} // owned by the single reader
}

type realtimeEdit struct {
	id           providerActionID
	writeSettled bool
}

func newRealtimeProvider(conn *websocket.Conn) *realtimeProvider {
	conn.SetReadLimit(maxLine)
	return &realtimeProvider{conn: conn}
}

func (p *realtimeProvider) close() { p.conn.CloseNow() }

func (p *realtimeProvider) writeAction(ctx context.Context, a providerAction) error {
	if a.isInterruption() {
		return p.writeInterruption(ctx, a)
	}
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
		if p.grok {
			return errRealtime
		}
		id := strconv.FormatUint(a.turn, 10)
		m = object{"type": "response.create", "event_id": "rio-" + id,
			"response": object{"metadata": object{"turn": id}}}
	default:
		return errRealtime
	}
	raw, err := json.Marshal(m)
	if err != nil {
		return err
	}
	writeBy := time.Now().Add(providerIOTimeout)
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
	if started, err := a.dispatch.claimBefore(a.cutoff); !started {
		return err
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

func (p *realtimeProvider) writeInterruption(ctx context.Context, a providerAction) error {
	if a.kind == providerProbe {
		ctx, stop := context.WithDeadline(ctx, a.probeUntil)
		defer stop()
		if ctx.Err() != nil || !a.dispatch.start() {
			return context.DeadlineExceeded
		}
		if err := p.conn.Ping(ctx); err != nil {
			return err
		}
		now := a.probeNow
		if now == nil {
			now = time.Now
		}
		// Ping may choose the Pong arm even if its deadline is also ready.
		if !now().Before(a.probeUntil) {
			return context.DeadlineExceeded
		}
		return nil
	}
	var m object
	switch a.kind {
	case providerCancel:
		m = object{"type": "response.cancel", "response_id": a.response}
	case providerTruncate:
		m = object{"type": "conversation.item.truncate", "item_id": a.edit.part.item,
			"content_index": a.edit.part.index, "audio_end_ms": a.edit.endMS}
	case providerDelete:
		m = object{"type": "conversation.item.delete", "item_id": a.edit.part.item}
	}
	m["event_id"] = interruptionEventID(a.providerActionID)
	raw, err := json.Marshal(m)
	if err != nil {
		return err
	}
	ctx, stop := context.WithTimeout(ctx, providerIOTimeout)
	defer stop()
	if a.kind == providerCancel {
		if ctx.Err() != nil || !a.dispatch.start() {
			return ctx.Err()
		}
		return p.conn.Write(ctx, websocket.MessageText, raw)
	}
	p.editMu.Lock()
	edits := p.historyEditsWith(a.edit, realtimeEdit{id: a.providerActionID})
	// After preparation, arbitrate the original cutoff and withdrawal at
	// the writer's single commitment to call the library. The reader can
	// now retain this immutable receipt lookup independently of the owner.
	if ctx.Err() != nil || !a.dispatch.startBefore(a.cutoff) {
		p.editMu.Unlock()
		return context.DeadlineExceeded
	}
	p.edits.Store(&edits)
	p.editMu.Unlock()
	err = p.conn.Write(ctx, websocket.MessageText, raw)
	if err == nil {
		p.markHistoryEditWritten(a.edit, a.providerActionID)
	}
	return err
}

func (p *realtimeProvider) markHistoryEditWritten(edit historyEdit, id providerActionID) {
	p.editMu.Lock()
	defer p.editMu.Unlock()
	if current := p.edits.Load(); current != nil && (*current)[edit].id == id {
		next := p.historyEditsWith(edit, realtimeEdit{id: id, writeSettled: true})
		p.edits.Store(&next)
	}
}

func (p *realtimeProvider) retireHistoryEdit(edit historyEdit, id providerActionID) {
	p.editMu.Lock()
	defer p.editMu.Unlock()
	if current := p.edits.Load(); current != nil && (*current)[edit].id == id {
		next := maps.Clone(*current)
		delete(next, edit)
		p.edits.Store(&next)
	}
}

// The caller holds editMu. Readers may still own earlier snapshots.
func (p *realtimeProvider) historyEditsWith(edit historyEdit, action realtimeEdit) map[historyEdit]realtimeEdit {
	var next map[historyEdit]realtimeEdit
	if current := p.edits.Load(); current != nil {
		next = maps.Clone(*current)
	} else {
		next = make(map[historyEdit]realtimeEdit)
	}
	next[edit] = action
	return next
}

func interruptionEventID(id providerActionID) string {
	return fmt.Sprintf("stop-%d-%d", id.turn, id.kind)
}

func historyRejection(eventID string, receipts map[historyEdit]realtimeEdit) providerFact {
	for edit, action := range receipts {
		if interruptionEventID(action.id) == eventID {
			return providerFact{kind: factHistoryRejected, action: action.id, edit: edit}
		}
	}
	return providerFact{}
}

func (p *realtimeProvider) historyAcknowledgment(raw []byte, kind providerActionKind, receipts map[historyEdit]realtimeEdit) providerFact {
	var ack struct {
		EventID string `json:"event_id"`
		ItemID  string `json:"item_id"`
		Index   *int   `json:"content_index"`
		EndMS   *int   `json:"audio_end_ms"`
	}
	edit := historyEdit{kind: kind}
	if json.Unmarshal(raw, &ack) != nil || !validRealtimeID(ack.ItemID) ||
		(!validRealtimeID(ack.EventID) && (!p.grok || ack.EventID != "")) {
		return providerFact{}
	}
	edit.part.item = ack.ItemID
	if kind == providerTruncate {
		if ack.Index == nil || ack.EndMS == nil || *ack.Index < 0 || *ack.EndMS < 0 {
			return providerFact{}
		}
		edit.part.index, edit.endMS = *ack.Index, *ack.EndMS
	}
	if ack.EventID != "" {
		if p.editEvents == nil {
			p.editEvents = make(map[string]struct{})
		}
		if _, duplicate := p.editEvents[ack.EventID]; duplicate || len(p.editEvents) >= maxRealtimeInputIDs {
			return providerFact{}
		}
		p.editEvents[ack.EventID] = struct{}{}
	}
	binding := receipts[edit]
	return providerFact{kind: factHistoryEdited, action: binding.id, edit: edit, afterWrite: binding.writeSettled}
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
	acks  map[string]realtimeInputReceipt
	items map[string]struct{}
}

type realtimeInputReceipt struct {
	kind providerFactKind
	item string
}

func (h realtimeInputHistory) ack(raw []byte, kind providerFactKind, grok bool) (providerFact, error) {
	var m struct {
		Event string          `json:"event_id"`
		Item  json.RawMessage `json:"item_id"`
	}
	if json.Unmarshal(raw, &m) != nil || (!validRealtimeID(m.Event) && !(grok && m.Event == "" && kind == factCommitted)) {
		if grok && kind == factCommitted {
			return providerFact{}, errRealtime
		}
		return providerFact{}, nil
	}
	fact := providerFact{kind: kind}
	var receipt realtimeInputReceipt
	if grok {
		if kind == factCommitted && (json.Unmarshal(m.Item, &fact.item) != nil || !validRealtimeID(fact.item)) {
			return providerFact{}, errRealtime
		}
		// A reused event ID is evidence of replay only if it still names
		// the same receipt and item.
		receipt = realtimeInputReceipt{kind: kind, item: fact.item}
	}
	if m.Event != "" {
		if previous, reused := h.acks[m.Event]; reused {
			if grok && previous != receipt {
				return providerFact{}, errRealtime
			}
			return providerFact{}, nil
		}
		if len(h.acks) >= maxRealtimeInputIDs {
			return providerFact{}, errRealtime
		}
		h.acks[m.Event] = receipt
	}
	if kind == factCommitted {
		if !grok && (json.Unmarshal(m.Item, &fact.item) != nil || !validRealtimeID(fact.item)) {
			return providerFact{}, nil
		}
		if _, reused := h.items[fact.item]; reused {
			return providerFact{}, nil
		}
		if len(h.items) >= maxRealtimeInputIDs {
			return providerFact{}, errRealtime
		}
		h.items[fact.item] = struct{}{}
	}
	return fact, nil
}

func realtimePilotFinal(raw []byte) providerFact {
	return realtimePilotTranscript(raw, false)
}

func realtimePilotTranscript(raw []byte, grok bool) providerFact {
	var m struct {
		Item  string             `json:"item_id"`
		Index *int               `json:"content_index"`
		Text  realtimeTranscript `json:"transcript"`
	}
	if !utf8.Valid(raw) || json.Unmarshal(raw, &m) != nil || !validRealtimeID(m.Item) ||
		(m.Index == nil && !grok) || (m.Index != nil && *m.Index != 0) || m.Text == nil {
		return providerFact{}
	}
	text, valid := m.Text.decodedText()
	if !valid {
		return providerFact{}
	}
	return providerFact{kind: factPilotFinal, item: m.Item, text: text}
}

type realtimeHeader struct {
	Type       string           `json:"type"`
	ResponseID realtimeHeaderID `json:"response_id"`
	Response   struct {
		ID       realtimeHeaderID `json:"id"`
		Metadata json.RawMessage  `json:"metadata"`
	} `json:"response"`
	Error struct {
		EventID string `json:"event_id"`
	} `json:"error"`
}

type realtimeHeaderID struct {
	value string
	empty bool // Present as an empty or null ID, rather than omitted.
}

func (id *realtimeHeaderID) UnmarshalJSON(raw []byte) error {
	id.empty = string(raw) == "null" || string(raw) == `""`
	return json.Unmarshal(raw, &id.value)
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
				Type       string             `json:"type"`
				Text       *string            `json:"text"`
				Transcript realtimeTranscript `json:"transcript"`
			} `json:"content"`
		} `json:"output"`
	} `json:"response"`
}

// Keep the original JSON string available to validate its Unicode before Go's
// decoder can replace malformed encodings. Null still represents absence.
type realtimeTranscript []byte

func (t *realtimeTranscript) UnmarshalJSON(raw []byte) error {
	if string(raw) == "null" {
		*t = nil
		return nil
	}
	if len(raw) < 2 || raw[0] != '"' {
		return errRealtime
	}
	*t = append((*t)[:0], raw...)
	return nil
}

func (t realtimeTranscript) decodedText() (string, bool) {
	if !utf8.Valid(t) || !t.hasPairedSurrogates() {
		return "", false
	}
	var text string
	if json.Unmarshal(t, &text) != nil || utf8.RuneCountInString(text) > maxTranscriptRunes {
		return "", false
	}
	return text, true
}

// t is a syntactically valid JSON string. Escaped backslashes are consumed like
// other escapes so literal text such as \uD800 is not treated as a code unit.
func (t realtimeTranscript) hasPairedSurrogates() bool {
	for i := 1; i < len(t)-1; i++ {
		if t[i] != '\\' {
			continue
		}
		i++
		if t[i] != 'u' {
			continue
		}
		if i+5 > len(t)-1 {
			return false
		}
		unit, _ := strconv.ParseUint(string(t[i+1:i+5]), 16, 16)
		i += 4
		switch {
		case unit >= 0xdc00 && unit <= 0xdfff:
			return false
		case unit >= 0xd800 && unit <= 0xdbff:
			if i+7 > len(t)-1 || t[i+1] != '\\' || t[i+2] != 'u' {
				return false
			}
			low, _ := strconv.ParseUint(string(t[i+3:i+7]), 16, 16)
			if low < 0xdc00 || low > 0xdfff {
				return false
			}
			i += 6
		}
	}
	return true
}

func validRealtimeID(id string) bool { return len(id) > 0 && len(id) <= maxRealtimeID }

func (m realtimeEnvelope) terminalAudio() (assistantPart, string, error) {
	completed := m.Response.Status == "completed"
	if (!completed && m.Response.Status != "cancelled") || m.Response.Output == nil {
		return assistantPart{}, "", errRealtime
	}
	var part assistantPart
	var transcript realtimeTranscript
	for _, item := range m.Response.Output {
		if !validRealtimeID(item.ID) || item.Type != "message" || item.Role != "assistant" ||
			(completed && item.Status != "completed") || item.Content == nil {
			return assistantPart{}, "", errRealtime
		}
		for index, c := range item.Content {
			if c.Type == "output_text" {
				if c.Text == nil {
					return assistantPart{}, "", errRealtime
				}
				continue
			}
			if c.Type != "output_audio" || c.Transcript == nil {
				return assistantPart{}, "", errRealtime
			}
			if part.item != "" {
				return assistantPart{}, "", errRealtime
			}
			part = assistantPart{item.ID, index}
			transcript = c.Transcript
		}
	}
	if completed && transcript != nil {
		text, _ := transcript.decodedText()
		return part, text, nil
	}
	return part, "", nil
}

func (p *realtimeProvider) run(ctx context.Context, emit func(providerFact) bool) error {
	var token uint64
	var response string
	var grokReply grokResponse
	var grokCommittedTurn uint64
	seenResponses := make(map[string]struct{})
	var grokItems map[string]string
	if p.grok {
		grokItems = make(map[string]string)
	}
	inputHistory := realtimeInputHistory{acks: make(map[string]realtimeInputReceipt), items: make(map[string]struct{})}
	for {
		kind, raw, err := p.conn.Read(ctx)
		if err != nil {
			return err
		}
		dispatched := p.inputDispatch.Load()
		var receipts map[historyEdit]realtimeEdit
		if snapshot := p.edits.Load(); snapshot != nil {
			receipts = *snapshot
		}
		var h realtimeHeader
		if kind != websocket.MessageText {
			return errRealtime
		}
		var malformedMediaID bool
		if json.Unmarshal(raw, &h) != nil {
			if !p.grok {
				return errRealtime
			}
			h, malformedMediaID = malformedGrokMediaHeader(raw)
			if !malformedMediaID {
				return errRealtime
			}
		}
		expected := p.expected.Load()
		if p.grok {
			expected = grokCommittedTurn
		}
		var fact providerFact
		switch h.Type {
		case "conversation.item.truncated":
			fact = p.historyAcknowledgment(raw, providerTruncate, receipts)
		case "conversation.item.deleted":
			fact = p.historyAcknowledgment(raw, providerDelete, receipts)
		case "input_audio_buffer.committed", "input_audio_buffer.cleared":
			ackKind := factCommitted
			if h.Type == "input_audio_buffer.cleared" {
				ackKind = factCleared
			}
			fact, err = inputHistory.ack(raw, ackKind, p.grok)
			if err != nil {
				return err
			}
			// Success ACKs have no client request ID. Freeze the wire slot
			// observed at receipt before forwarding to the service owner.
			if dispatched != nil {
				fact.action = *dispatched
			}
			if p.grok && fact.kind == factCommitted {
				if grokItems[fact.item] != "" || fact.action.kind != providerCommit || fact.action.turn <= grokCommittedTurn {
					return errRealtime
				}
				// Forward this receipt before reading response.created. The
				// service can establish the generation in the same order.
				grokCommittedTurn = fact.action.turn
			}
		case "conversation.item.input_audio_transcription.completed":
			fact = realtimePilotTranscript(raw, p.grok)
		case "response.created":
			id := h.Response.ID.value
			if p.grok {
				id, err = grokResponseID(h)
				if err != nil {
					return err
				}
				// An old ID cannot acquire a later commit.
				if _, seen := seenResponses[id]; seen {
					continue
				}
				if expected <= token || len(seenResponses) >= maxRealtimeResponses {
					return errRealtime
				}
				seenResponses[id] = struct{}{}
				grokReply = grokResponse{}
			} else {
				if expected <= token {
					continue
				}
				var metadata map[string]string
				if json.Unmarshal(h.Response.Metadata, &metadata) != nil || metadata["turn"] != strconv.FormatUint(expected, 10) {
					continue
				}
				_, reused := seenResponses[id]
				if !validRealtimeID(id) || reused || len(seenResponses) >= maxRealtimeResponses {
					return errRealtime
				}
				seenResponses[id] = struct{}{}
			}
			token, response = expected, id
			fact = providerFact{kind: factCreated, token: token, response: response}
		case "response.output_item.added", "response.output_item.done":
			id := h.ResponseID.value
			if p.grok {
				id, err = grokResponseID(h)
				if err != nil {
					continue
				}
			}
			if response == "" || id != response || token != expected || (p.grok && grokReply.terminal) {
				continue
			}
			var output struct {
				Item struct {
					ID   string `json:"id"`
					Type string `json:"type"`
					Role string `json:"role"`
				} `json:"item"`
			}
			if json.Unmarshal(raw, &output) == nil && validRealtimeID(output.Item.ID) &&
				output.Item.Type == "message" && output.Item.Role == "assistant" {
				if p.grok {
					if !grokReply.observeItem(grokItems, inputHistory.items, response, output.Item.ID) {
						return errRealtime
					}
					// Grok's history becomes eligible only after response.done.
					continue
				}
				fact = providerFact{kind: factAssistantItem, token: token, response: response, item: output.Item.ID}
			} else if p.grok {
				// This operation offers no tools and expects a single assistant message.
				return errRealtime
			}
		case "response.output_audio.delta", "response.output_audio.done", "response.audio.delta", "response.audio.done",
			"response.output_audio_transcript.done", "response.audio_transcript.done", "response.done":
			if !p.grok && h.Type != "response.output_audio.delta" && h.Type != "response.output_audio.done" && h.Type != "response.done" {
				continue
			}
			id := h.ResponseID.value
			if p.grok {
				id, err = grokResponseID(h)
				if malformedMediaID || h.ResponseID.empty || h.Response.ID.empty || err != nil {
					// Stop a reply with a known ambiguous gap. An unrelated
					// or already terminal response has no output to revoke.
					if response != "" && token == expected && !grokReply.terminal &&
						(h.ResponseID.value == response || h.Response.ID.value == response) {
						fact = providerFact{kind: factAmbiguousMedia, token: token, response: response}
						break
					}
					continue
				}
			} else if h.Type == "response.done" {
				id = h.Response.ID.value
			}
			if response == "" || id != response || token != expected {
				continue
			}
			fact = providerFact{token: token, response: response}
			if p.grok {
				err = grokReply.decode(raw, h, grokItems, inputHistory.items, &fact)
			} else {
				err = decodeRealtimeMedia(raw, &fact)
			}
			if err != nil {
				// Settlement and acceptance of another turn may race this decode.
				// Preserve the originating token even for invalid payloads.
				fact.kind = factInvalid
			}
		case "error":
			if strings.HasPrefix(h.Error.EventID, "stop-") {
				fact = historyRejection(h.Error.EventID, receipts)
				break
			}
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
