package voice

import (
	"slices"
	"strings"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

// timerExpired reaches the service's serialized event loop. The originating
// operation owns both the timer and any deferred announcement.
type timerExpired struct {
	operation      *voiceOperation
	timerID        string
	kind           string
	reminder       string
	instance       string
	relayNotice    *relayNotice
	conditionID    string
	conditionOwner *conditionSession
	mission        *missionTimers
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
	if op == nil || p == nil || op.awaitingReceipt() || s.refresh != nil ||
		!p.ready || p.output != 0 || p.input != 0 || s.input != nil || s.admissionBlocked() ||
		op.interrupt.waiting != nil || len(op.interrupt.writes) != 0 ||
		(op.interrupt.current != nil && !op.interrupt.current.resolved) {
		return
	}
	_, ok := op.provider.(*realtimeProvider)
	if !ok {
		return
	}
	// The writer cannot admit speech while the registry is being
	// replaced. Keep the one-shot queued until the owner refreshes it.
	if len(op.pendingTimerSpeech) == 0 || !s.guidance.valid() {
		return
	}
	dispatch := &providerDispatch{}
	e, ok := op.selectTimerSpeech(dispatch)
	if !ok {
		return
	}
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
	} else if e.mission == nil && e.conditionID == "" && op.application != nil {
		text = op.application.NoticeSpeech(e.kind, e.timerID, text)
	}

	s.nextToken++
	g := s.reserveGeneration(s.nextToken, p)
	if e.mission != nil {
		g.missionSpeech = &e
		g.coreRelaySpeech = coreRelayReadSpeech{relay: e.mission.relay, publication: e.mission.publication}
	} else if e.conditionID != "" {
		// Keep the publication fence after Next consumes the one-shot.
		g.coreRelaySpeech = coreRelayReadSpeech{relay: g.activityCore, publication: g.activityPublication}
	} else if e.relayNotice != nil {
		relay := e.relayNotice.peer.coreRelay
		g.coreRelaySpeech = coreRelayReadSpeech{relay: relay, publication: relay.noticeScope.publication}
	}
	dispatch.delivery.Bind(g.tools.Owner)
	g.createDispatch = dispatch
	if e.kind == "real" || e.conditionID != "" {
		g.pendingReminder = &e
	}
	op.writes <- providerAction{
		providerActionID: providerActionID{kind: providerCreate, turn: g.token},
		dispatch:         g.createDispatch, announcement: true, instructions: interaction.AnnouncementInstructions(text),
	}
}

// A registry interruption can return an unsent notice only to the
// operation and watch that selected it. Other retirement consumes it.
func (op *voiceOperation) settleReminder(g *generation, restore bool) {
	e := g.pendingReminder
	if e == nil || op == nil || e.operation != op {
		return
	}
	g.pendingReminder = nil
	c := e.conditionOwner
	if c != nil {
		if c != op.watches || c.selected != g.createDispatch {
			return
		}
		c.selected = nil
	}
	if restore {
		op.pendingTimerSpeech = append([]timerExpired{*e}, op.pendingTimerSpeech...)
	}
	if c != nil && c.ready {
		c.evaluator.Resume(c.scope)
	}
}

// Refill on the first owner step after claim, before a new scoped record
// can take the selected condition's place.
func (s *voiceService) settleClaimedCondition() {
	g := s.generation
	if g != nil && g.pendingReminder != nil && g.pendingReminder.conditionOwner != nil && g.createDispatch.started() {
		s.operation.settleReminder(g, false)
	}
}

func (s *voiceService) retainUnsentReminder(turn uint64) {
	g := s.generation
	if g != nil && g.token == turn && g.pendingReminder != nil && g.createDispatch != nil && g.createDispatch.cancel() {
		s.operation.settleReminder(g, true)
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

// Local conditions and scoped relay notices share the original bound.
// Real timers and application reminders retain their independent admission.
func (op *voiceOperation) noticeRoom() bool {
	n := 0
	// During Next's refill the selected notice can still return to the queue.
	if c := op.watches; c != nil && c.selected != nil {
		n++
	}
	for _, e := range op.pendingTimerSpeech {
		if e.relayNotice != nil || e.conditionID != "" {
			n++
		}
	}
	return n < maxRelayNotices
}

func (op *voiceOperation) TryQueueCondition(id string) bool {
	if !op.noticeRoom() {
		return false
	}
	op.pendingTimerSpeech = append(op.pendingTimerSpeech, timerExpired{operation: op, conditionID: id})
	return true
}

func (op *voiceOperation) DiscardCondition(id string) {
	op.pendingTimerSpeech = slices.DeleteFunc(op.pendingTimerSpeech, func(e timerExpired) bool {
		return e.conditionID != "" && (id == "" || e.conditionID == id)
	})
}

func (op *voiceOperation) retireConditions() {
	if op.watches != nil {
		op.watches.evaluator.End(op.watches.scope)
		op.watches = nil
	}
}

func (op *voiceOperation) selectTimerSpeech(dispatch *providerDispatch) (timerExpired, bool) {
	c := op.watches
	for i, e := range op.pendingTimerSpeech {
		// A suspended watch cannot hold up unrelated reminders.
		if e.mission != nil && !e.mission.ready {
			continue
		}
		if e.conditionID != "" && (c == nil || !c.ready) {
			continue
		}
		op.pendingTimerSpeech = slices.Delete(op.pendingTimerSpeech, i, i+1)
		if e.conditionID != "" {
			// Next already consumed this notice before the registry reload.
			if e.conditionOwner != nil {
				if e.conditionOwner != c {
					return timerExpired{}, false
				}
				c.selected = dispatch
				return e, true
			}
			c.selected = dispatch
			notice, ok := c.evaluator.Next(c.scope)
			if !ok || notice.ID != e.conditionID {
				c.selected = nil
				return timerExpired{}, false
			}
			e.reminder = notice.Text
			e.conditionOwner = c
		} else if e.relayNotice != nil && c != nil && c.ready {
			c.evaluator.Resume(c.scope)
		}
		return e, true
	}
	return timerExpired{}, false
}
