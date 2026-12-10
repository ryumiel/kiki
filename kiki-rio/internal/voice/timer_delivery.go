package voice

import (
	"strings"

	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
)

// timerExpired reaches the service's serialized event loop. The originating
// operation owns both the timer and any deferred announcement.
type timerExpired struct {
	operation *voiceOperation
	timerID   string
	kind      string
	reminder  string
	instance  string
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
	case "mission":
		if e.instance != "" && (op.dcsCurrent == nil || op.dcsCurrent.Binding.Instance != e.instance) {
			return
		}
		reminder, registered := op.coreTimers.Expire(e.timerID)
		if !registered {
			return
		}
		e.reminder = reminder
	default:
		return
	}
	op.pendingTimerSpeech = append(op.pendingTimerSpeech, e)
}

func (call *dcsToolCall) timerName() string {
	if call.publicationTool != nil {
		if call.publicationTool.device != nil {
			return ""
		}
		name, _ := call.publicationTool.descriptor["id"].(string)
		return name
	}
	return call.Name
}

func (op *voiceOperation) finishMissionTimerStart(call *dcsToolCall) {
	op.coreTimers.Finish(call)
}

func (s *voiceService) recordMissionTimerResult(op *voiceOperation, call *dcsToolCall, result object) {
	if call == nil {
		return
	}
	if id := op.coreTimers.AcceptResult(call.timerName(), call.Arguments, result); id != "" {
		s.onTimerExpired(timerExpired{operation: op, timerID: id, kind: coremodule.MissionTimerNotice})
	}
}

// Speech waits until pilot input and preceding output are both drained.
// The service loop calls this after handling every event.
func (s *voiceService) advanceTimerSpeech() {
	op, p := s.operation, s.current
	if op == nil || p == nil || len(op.pendingTimerSpeech) == 0 ||
		!p.ready || p.output != 0 || p.input != 0 || s.input != nil || s.admissionBlocked() ||
		op.interrupt.waiting != nil || len(op.interrupt.writes) != 0 ||
		(op.interrupt.current != nil && !op.interrupt.current.resolved) {
		return
	}
	_, ok := op.provider.(*realtimeProvider)
	if !ok {
		return
	}
	e := op.pendingTimerSpeech[0]
	op.pendingTimerSpeech = op.pendingTimerSpeech[1:]
	op.corePolicy.NoticeDelivered(e.kind, e.timerID)
	text := e.reminder
	switch e.kind {
	case "real":
		text = "Your timer is complete."
		if reminder := strings.TrimSpace(e.reminder); reminder != "" {
			text += " " + reminder
		}
	case coremodule.MissionTimerNotice:
		text = coremodule.MissionTimerAnnouncement(e.reminder)
	}

	s.nextToken++
	g := s.reserveGeneration(s.nextToken, p)
	if g.createDispatch == nil {
		g.createDispatch = &providerDispatch{}
	}
	op.writes <- providerAction{
		providerActionID: providerActionID{kind: providerCreate, turn: g.token},
		dispatch:         g.createDispatch, programSpeech: text,
	}
}

func (op *voiceOperation) QueueNotice(n coremodule.Notice) {
	op.pendingTimerSpeech = append(op.pendingTimerSpeech, timerExpired{operation: op, timerID: n.ID, kind: n.Group, reminder: n.Text})
}

func (op *voiceOperation) DiscardNotices(group, id string) {
	pending := op.pendingTimerSpeech[:0]
	for _, event := range op.pendingTimerSpeech {
		if event.kind != group || (id != "" && event.timerID != id) {
			pending = append(pending, event)
		}
	}
	op.pendingTimerSpeech = pending
}
