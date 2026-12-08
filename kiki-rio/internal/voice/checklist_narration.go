package voice

import "math"

// The checklist itself belongs to Core. This state only records which spoken
// item was interrupted and whether a later Core read still identifies it.
type checklistNarrationItem struct {
	sessionID, checklistID, text string
	index                        uint64
}

type checklistNarrationState struct {
	current      *checklistNarrationItem
	paused       *checklistNarrationItem
	verified     bool
	verifiedTurn uint64
}

var checklistNarrationTools = []object{
	dcsTool("pause_checklist_narration", "Pause spoken checklist narration without advancing or aborting the checklist. Tell the pilot to say continue when ready.", object{}),
	dcsTool("resume_checklist_narration", "Resume the paused checklist item after verifying the current Core checklist item.", object{}),
}

func isChecklistNarrationTool(name string) bool {
	return name == "pause_checklist_narration" || name == "resume_checklist_narration"
}

func checklistObject(value any) object {
	switch value := value.(type) {
	case object:
		return value
	default:
		return nil
	}
}

func parseChecklistItem(value object) *checklistNarrationItem {
	if value["status"] != "active" {
		return nil
	}
	session, sessionOK := value["session_id"].(string)
	checklist, checklistOK := value["checklist_id"].(string)
	text, textOK := value["current_step"].(string)
	index, indexOK := value["step_index"].(float64)
	if !sessionOK || session == "" || !checklistOK || checklist == "" ||
		!textOK || text == "" || !indexOK || index < 0 || index > 9007199254740991 || math.Trunc(index) != index {
		return nil
	}
	return &checklistNarrationItem{sessionID: session, checklistID: checklist, text: text, index: uint64(index)}
}

func (s *voiceService) recordChecklistStatus(op *voiceOperation, call *dcsToolCall, result object) {
	if op == nil || op != s.operation || call == nil ||
		(call.timerName() != "query_checklist_status" && call.timerName() != "execute_checklist") {
		return
	}
	state := &op.checklistNarration
	if call.timerName() == "query_checklist_status" {
		state.verified = false
	}
	if result["outcome"] == "blocked" || result["outcome"] == "rejected" || result["outcome"] == "unavailable" || result["outcome"] == "unknown" {
		return
	}
	value := result
	if data := checklistObject(result["data"]); data != nil {
		value = data
	}
	if call.timerName() == "execute_checklist" {
		value = checklistObject(value["checklist"])
	}
	if value == nil {
		return
	}
	state.current = parseChecklistItem(value)
	if call.timerName() == "query_checklist_status" && state.paused != nil && s.generation != nil {
		state.verified = true
		state.verifiedTurn = s.generation.token
	}
}

func (s *voiceService) handleChecklistNarration(op *voiceOperation, name string, args object) object {
	if op == nil || s.operation != op || op.ctx == nil || op.ctx.Err() != nil {
		return object{"result": "unavailable"}
	}
	if len(args) != 0 {
		return object{"result": "invalid"}
	}
	state := &op.checklistNarration
	switch name {
	case "pause_checklist_narration":
		if state.current == nil {
			return object{"result": "unavailable"}
		}
		item := *state.current
		state.paused = &item
		state.verified = false
		return object{"result": "paused", "instruction": "Paused. Tell the pilot to say continue when ready."}
	case "resume_checklist_narration":
		if state.paused == nil {
			return object{"result": "not_paused"}
		}
		if !state.verified || s.generation == nil || state.verifiedTurn != s.generation.token {
			return object{"result": "needs_checklist_status"}
		}
		if state.current == nil || *state.current != *state.paused {
			state.paused = nil
			state.verified = false
			return object{"result": "checklist_changed"}
		}
		item := *state.paused
		state.paused = nil
		state.verified = false
		return object{"result": "resumed", "current_step": item.text,
			"instruction": "Read current_step to the pilot. Do not advance the checklist."}
	default:
		return object{"result": "invalid"}
	}
}
