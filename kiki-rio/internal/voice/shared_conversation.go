package voice

import (
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"log"
	"net"
	"slices"
	"strconv"
)

const (
	maxSharedHistoryRecords   = 4096
	maxSharedHistoryWireBytes = 8 << 20
)

// The voice owner alone changes this state. A recovery item reads an immutable
// prefix of history, and the same attachment writer serializes it with live events.
type sharedConversation struct {
	id               string
	seq              uint64
	state            sharedState
	history          []sharedEvent
	historyWireBytes int
	historyTruncated bool
}

type sharedState struct {
	operation string
	activity  string
}

func (s sharedState) wire() object {
	var operation, activity any
	if s.operation != "" {
		operation = s.operation
	}
	if s.activity != "" {
		activity = s.activity
	}
	return object{"operation_id": operation, "activity": activity}
}

type sharedEvent struct {
	id        string
	seq       uint64
	payload   object
	wireBytes int
}

func (e sharedEvent) wire(kind string) object {
	return object{"type": kind, "conversation_id": e.id, "seq": strconv.FormatUint(e.seq, 10), "event": e.payload}
}

type sharedRecovery struct {
	id               string
	seq              uint64
	state            sharedState
	history          []sharedEvent
	historyTruncated bool
}

func (r *sharedRecovery) write(conn net.Conn) error {
	seq := strconv.FormatUint(r.seq, 10)
	if err := writeMessage(conn, object{
		"type": "conversation_snapshot", "conversation_id": r.id, "seq": seq, "state": r.state.wire(),
		"history_truncated": r.historyTruncated,
	}, voiceWriteTimeout); err != nil {
		return err
	}
	for _, event := range r.history {
		if err := writeMessage(conn, event.wire("conversation_history"), voiceWriteTimeout); err != nil {
			return err
		}
	}
	return writeMessage(conn, object{
		"type": "conversation_ready", "conversation_id": r.id, "seq": seq,
	}, voiceWriteTimeout)
}

func newConversationID() string {
	var id [16]byte
	rand.Read(id[:])
	return hex.EncodeToString(id[:])
}

func (c *sharedConversation) open() {
	if c.id == "" {
		c.id = newConversationID()
	}
}

func (s *voiceService) subscribeShared(peer *voiceAttachment) error {
	c := &s.shared
	return peer.enqueue(deliveryItem{recovery: &sharedRecovery{
		id: c.id, seq: c.seq, state: c.state,
		history: slices.Clone(c.history), historyTruncated: c.historyTruncated,
	}})
}

func (s *voiceService) publishSharedRecord(payload object) {
	s.publishSharedEvent(payload, true)
}

func (s *voiceService) publishSharedEvent(payload object, keep bool) {
	c := &s.shared
	if c.id == "" {
		return
	}
	event := sharedEvent{id: c.id, seq: c.seq + 1, payload: payload}
	if keep {
		encoded, err := json.Marshal(event.wire("conversation_history"))
		if err != nil || len(encoded)+1 > maxLine {
			log.Print("Invalid shared conversation history frame")
			return
		}
		event.wireBytes = len(encoded) + 1
		c.retain(event)
	}
	c.seq = event.seq
	message := event.wire("conversation_event")
	for peer := range s.peers {
		if peer.shared && peer.hello {
			if err := peer.send(message); err != nil {
				s.detach(peer)
			}
		}
	}
}

func (c *sharedConversation) retain(event sharedEvent) {
	c.history = append(c.history, event)
	c.historyWireBytes += event.wireBytes
	for len(c.history) > maxSharedHistoryRecords || c.historyWireBytes > maxSharedHistoryWireBytes {
		c.historyWireBytes -= c.history[0].wireBytes
		c.history[0] = sharedEvent{}
		c.history = c.history[1:]
		c.historyTruncated = true
	}
}

func (s *voiceService) publishSharedState() {
	c := &s.shared
	if c.id == "" {
		return
	}
	state := sharedState{operation: s.state.id}
	if state.operation != "" && s.config.mode != "general" {
		state.activity = s.config.mode
	}
	if state != c.state {
		c.state = state
		s.publishSharedRecord(object{"type": "state", "state": state.wire()})
	}
}

func (p *voiceAttachment) allowsConversationCommand(c command) bool {
	if c.kind == "conversation_restart" {
		return p.shared && p.hello
	}
	_, advertisesFeatures := c.data["optional_features"]
	return p.shared || !advertisesFeatures
}

func (p *voiceAttachment) handleObserver(c command) error {
	switch c.kind {
	case "heartbeat":
		return p.handle(c)
	case "input_audio", "playback":
		return errWire
	default:
		return p.reply(c, "not_ready", "media_not_ready")
	}
}

func (p *voiceAttachment) ignoresRestartedMedia(c command) bool {
	// Reports already queued on the voice device can arrive after several
	// restarts. The current operation still goes through normal validation.
	return p.retiredMediaAfterRestart && c.data["operation_id"] != p.id() &&
		(c.kind == "input_audio" || c.kind == "playback")
}

func (s *voiceService) restartShared(requester *voiceAttachment, c command) error {
	shared := &s.shared
	result := "stale"
	if c.data["conversation_id"] == shared.id {
		// Fence the old operation before publishing the new identity. Media
		// readiness and the selected attachment belong to the connection.
		op := s.operation
		if p := s.current; p != nil && op != nil {
			if s.state.id != "" {
				p.retiredMediaAfterRestart = true
			}
			if err := s.revoke(p, true); err != nil {
				s.detach(p)
			} else {
				p.resetMedia()
			}
		}
		s.end()
		if op != nil && op.provider == nil {
			s.setupStatus(op, s.current, "not_ready", "operation_ended")
		} else if p := s.current; p != nil && p.hello {
			if err := p.status("operation_ended"); err != nil {
				s.detach(p)
			}
		}
		shared.id = newConversationID()
		shared.state = sharedState{}
		shared.history = nil
		shared.historyWireBytes = 0
		shared.historyTruncated = false
		s.publishSharedEvent(object{"type": "restarted", "state": shared.state.wire()}, false)
		result = "ok"
	}
	if _, attached := s.peers[requester]; !attached {
		return net.ErrClosed
	}
	return requester.send(object{
		"type": "conversation_restart_reply", "request_id": c.data["request_id"],
		"conversation_id": shared.id, "seq": strconv.FormatUint(shared.seq, 10), "result": result,
	})
}
