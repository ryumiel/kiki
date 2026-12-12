package voice

import (
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"log"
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
	promptSets       object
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
	workingTurn uint64 // Admitted order for model context only. Zero excludes the event.
	memory      *memoryScope
	id          string
	seq         uint64
	payload     object
	wireBytes   int
}

func (e sharedEvent) wire(kind string) object {
	if !e.memory.valid() || e.memory != nil && e.memory.activity != "" && kind == "conversation_history" {
		e.payload = expiredMemoryTranscript(e.payload)
	}
	return object{"type": kind, "conversation_id": e.id, "seq": strconv.FormatUint(e.seq, 10), "event": e.payload}
}

type sharedRecovery struct {
	id                 string
	seq                uint64
	state              sharedState
	history            []sharedEvent
	historyTruncated   bool
	availability       object
	voiceState         object
	activityState      object
	activityModelAudio bool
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

func (c *sharedConversation) snapshot() *sharedRecovery {
	return &sharedRecovery{
		id: c.id, seq: c.seq, state: c.state,
		history: slices.Clone(c.history), historyTruncated: c.historyTruncated,
	}
}

func (c *sharedConversation) append(payload object) (sharedEvent, bool) {
	if c.id == "" {
		return sharedEvent{}, false
	}
	event := sharedEvent{id: c.id, seq: c.seq + 1, payload: payload}
	encoded, err := json.Marshal(event.wire("conversation_history"))
	if err != nil || len(encoded)+1 > maxLine {
		log.Print("Invalid shared conversation history frame")
		return sharedEvent{}, false
	}
	event.wireBytes = len(encoded) + 1
	c.retain(event)
	c.seq = event.seq
	return event, true
}

func (c *sharedConversation) restart() sharedEvent {
	*c = sharedConversation{id: newConversationID(), seq: c.seq + 1}
	return sharedEvent{id: c.id, seq: c.seq, payload: object{"type": "restarted", "state": c.state.wire()}}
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
