package voice

import (
	"strings"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

// timerExpired reaches the service's serialized event loop. The originating
// operation owns both the timer and any deferred announcement.
type timerExpired struct {
	operation   *voiceOperation
	timerID     string
	kind        string
	reminder    string
	instance    string
	relayNotice *relayNotice
}

func (s *voiceService) onTimerExpired(e timerExpired) {
	op := s.operation
	if op == nil || op != e.operation || e.timerID == "" {
		return
	}
	switch e.kind {
	case "real":
		if op.realTimers[e.timerID] == nil {
			return
		}
		delete(op.realTimers, e.timerID)
	default:
		if e.instance != "" && (op.dcsCurrent == nil || op.dcsCurrent.Binding.Instance != e.instance) {
			return
		}
		if op.application == nil {
			return
		}
		reminder, registered := op.application.ExpireTimer(e.timerID, e.kind)
		if !registered {
			return
		}
		e.reminder = reminder
	}
	op.pendingTimerSpeech = append(op.pendingTimerSpeech, e)
}

func (call *ApplicationCall) RawArguments() string { return call.Arguments }
func (call *ApplicationCall) TimerName() string    { return call.Name }

func (t *dcsTurn) applicationCall(call *calls.Call) *ApplicationCall {
	name := call.Name
	if entry := t.published(call.Name); entry != nil {
		name = ""
		if entry.device == nil {
			name, _ = entry.descriptor["id"].(string)
		}
	}
	return &ApplicationCall{Name: name, Arguments: call.Arguments}
}

func (op *voiceOperation) finishApplicationTool(call *ApplicationCall) {
	if op.application != nil && call != nil {
		op.application.FinishTool(call)
	}
}

// Speech waits until pilot input and preceding output are both drained.
// The service loop calls this after handling every event.
func (s *voiceService) advanceTimerSpeech() {
	op, p := s.operation, s.current
	if op == nil || p == nil ||
		!p.ready || p.output != 0 || p.input != 0 || s.input != nil || s.admissionBlocked() ||
		op.interrupt.waiting != nil || len(op.interrupt.writes) != 0 ||
		(op.interrupt.current != nil && !op.interrupt.current.resolved) {
		return
	}
	_, ok := op.provider.(*realtimeProvider)
	if !ok {
		return
	}
	if len(op.pendingTimerSpeech) == 0 {
		if c := op.watches; c != nil && c.ready {
			if notice, ok := c.evaluator.Next(c.scope); ok {
				s.announceTimerSpeech(p, op, notice.Text, true, nil)
			}
		}
		return
	}
	e := op.pendingTimerSpeech[0]
	op.pendingTimerSpeech = op.pendingTimerSpeech[1:]
	text := e.reminder
	if e.kind == "real" {
		text = "Your timer is complete."
		if reminder := strings.TrimSpace(e.reminder); reminder != "" {
			text += " " + reminder
		}
	} else if e.relayNotice != nil {
		if !s.selectRelayNotice(e.relayNotice, p) {
			return
		}
	} else if op.application != nil {
		text = op.application.NoticeSpeech(e.kind, e.timerID, text)
	}

	s.announceTimerSpeech(p, op, text, false, e.relayNotice)
}

func (s *voiceService) announceTimerSpeech(p *voiceAttachment, op *voiceOperation, text string, condition bool, notice *relayNotice) {
	s.nextToken++
	g := s.reserveGeneration(s.nextToken, p)
	if condition {
		// Keep the publication fence after Next consumes the one-shot.
		g.coreRelaySpeech = coreRelayReadSpeech{relay: g.activityCore, publication: g.activityPublication}
	} else if notice != nil {
		relay := notice.peer.coreRelay
		g.coreRelaySpeech = coreRelayReadSpeech{relay: relay, publication: relay.noticeScope.publication}
	}
	if g.createDispatch == nil {
		g.createDispatch = &providerDispatch{}
	}
	op.writes <- providerAction{
		providerActionID: providerActionID{kind: providerCreate, turn: g.token},
		dispatch:         g.createDispatch, announcement: true, instructions: interaction.AnnouncementInstructions(text),
	}
}

func (op *voiceOperation) enqueueNotice(group, id, text string) {
	op.pendingTimerSpeech = append(op.pendingTimerSpeech, timerExpired{operation: op, timerID: id, kind: group, reminder: text})
}

func (op *voiceOperation) discardNotices(group, id string) {
	pending := op.pendingTimerSpeech[:0]
	for _, event := range op.pendingTimerSpeech {
		if event.kind != group || (id != "" && event.timerID != id) {
			pending = append(pending, event)
		}
	}
	op.pendingTimerSpeech = pending
}
