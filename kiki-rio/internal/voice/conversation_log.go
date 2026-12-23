package voice

import (
	"encoding/json"
	"log"
	"strconv"

	session "github.com/ryumiel/kiki/kiki-rio/internal/conversation"
)

type sharedConversation struct {
	session.Log[sharedEvent]
	messageFraming bool
	state          sharedState
	promptSets     object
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
	// Publication is final. Only model reuse and pending media depend on the source.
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

func newConversationID() string { return session.NewID() }

func (e sharedEvent) WireBytes() int { return e.wireBytes }

func (c *sharedConversation) snapshot() *sharedRecovery {
	return &sharedRecovery{
		id: c.ID(), seq: c.Sequence(), state: c.state,
		history: c.Snapshot(), historyTruncated: c.Truncated(),
	}
}

func (c *sharedConversation) append(payload object, m *memoryScope, turn uint64) (sharedEvent, bool) {
	return c.Append(func(id string, seq uint64) sharedEvent {
		event := sharedEvent{id: id, seq: seq, payload: payload}
		encoded, err := json.Marshal(event.wire("conversation_history"))
		event.wireBytes = len(encoded)
		if !c.messageFraming {
			event.wireBytes++ // NDJSON terminator
		}
		if err != nil || event.wireBytes > maxLine {
			log.Print("Invalid shared conversation history frame")
			return sharedEvent{}
		}
		event.memory = m
		if m == nil || m.activity == "" {
			event.workingTurn = turn
		}
		return event
	})
}

func (c *sharedConversation) restart() sharedEvent {
	c.Restart()
	c.state = sharedState{}
	c.promptSets = nil
	return sharedEvent{id: c.ID(), seq: c.Sequence(), payload: object{"type": "restarted", "state": c.state.wire()}}
}
