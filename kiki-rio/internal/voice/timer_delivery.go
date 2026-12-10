package voice

import (
	"encoding/json"
	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
	"strings"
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
		reminder, registered := op.missionTimers[e.timerID]
		if !registered {
			// A completion can arrive before the tool reply carrying its ID.
			if len(op.pendingTimerStarts) != 0 && len(op.earlyMissionTimers) < 128 {
				if op.earlyMissionTimers == nil {
					op.earlyMissionTimers = make(map[string]bool)
				}
				op.earlyMissionTimers[e.timerID] = true
			}
			return
		}
		e.reminder = reminder
		delete(op.missionTimers, e.timerID)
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
	delete(op.pendingTimerStarts, call)
	if len(op.pendingTimerStarts) == 0 {
		clear(op.earlyMissionTimers)
	}
}

func (s *voiceService) recordMissionTimerResult(op *voiceOperation, call *dcsToolCall, result object) {
	if call == nil || result["outcome"] != "executed" {
		return
	}
	payload := result
	if nested, ok := result["data"].(object); ok {
		payload = nested
	} else if nested, ok := result["data"].(map[string]any); ok {
		payload = object(nested)
	}
	id, ok := payload["timer_id"].(string)
	if !ok || id == "" {
		return
	}
	switch call.timerName() {
	case "start_mission_timer":
		if op.missionTimers == nil {
			op.missionTimers = make(map[string]string)
		}
		var args struct {
			Reminder string `json:"reminder"`
		}
		_ = json.Unmarshal([]byte(call.Arguments), &args)
		op.missionTimers[id] = args.Reminder
		if op.earlyMissionTimers[id] {
			delete(op.earlyMissionTimers, id)
			s.onTimerExpired(timerExpired{operation: op, timerID: id, kind: "mission"})
		}
	case "cancel_mission_timer":
		delete(op.missionTimers, id)
		delete(op.earlyMissionTimers, id)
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
	if alert := op.conditionalAlerts[e.timerID]; e.kind == "condition" && alert != nil && alert.kind == "completed" {
		delete(op.conditionalAlerts, e.timerID)
	}
	text := "Your timer is complete."
	if e.kind == "condition" || e.kind == "note" {
		text = e.reminder
	}
	if e.kind == "mission" {
		text = "Your mission timer is complete."
	}
	if reminder := strings.TrimSpace(e.reminder); e.kind != "condition" && e.kind != "note" && reminder != "" {
		text += " " + reminder
	}
	s.nextToken++
	g := s.reserveGeneration(s.nextToken, p)
	if g.createDispatch == nil {
		g.createDispatch = &providerDispatch{}
	}
	op.writes <- providerAction{
		providerActionID: providerActionID{kind: providerCreate, turn: g.token},
		dispatch:         g.createDispatch, announcement: true, instructions: kikiapp.AnnouncementInstructions(text),
	}
}
