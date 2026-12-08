package voice

import (
	"encoding/json"
)

var rioConversationTools = []object{
	dcsTool("list_rio_activities", "Show the selected Rio activity and available DCS Cores.", object{}),
	dcsTool("start_rio_activity", "Select DCS or enable Flight Training without beginning the drill. An optional target is a named DCS Core or host.", object{
		"activity": enum("dcs", "flight_training"), "target_name": object{"type": "string"},
	}, "activity"),
	dcsTool("start_fallon_drill", "Begin the Fallon briefing when the pilot explicitly says Start Flight Training or Start the Fallon drill. Use start_rio_activity to only enable Flight Training.", object{}),
	dcsTool("end_rio_activity", "End the selected Rio activity only on explicit request. Ending DCS returns the shared conversation to General and leaves the simulator and local controls running.", object{
		"activity": enum("dcs", "flight_training"),
	}, "activity"),
	dcsTool("get_kiki_status", "Report Kiki connection, voice operation and Rio activity status. Do not use this for aircraft readings.", object{}),
}

const rioConversationRouting = "\nUse get_kiki_status for explicit Kiki status or an unspecified status without a current mission. Use the capturing device clock for real-world time or unspecified time without a mission. When a requested source is missing, report it unavailable. Change activities only on an explicit request. Send a single tool call before speaking."

func decodeRioConversationTool(raw []byte, fact *providerFact) bool {
	if !endConversationIdentityIsUnambiguous(raw, fact.response) {
		return false
	}
	candidate := *fact
	call, err := dcsResponseCall(raw, &candidate)
	if err != nil || call == nil || candidate.part.item != "" {
		return false
	}
	switch call.Name {
	case "list_rio_activities", "start_rio_activity", "start_fallon_drill", "end_rio_activity", "get_kiki_status", "start_real_timer", "cancel_real_timer", "set_condition_alert", "cancel_condition_alert", "remember_flight_observation", "read_remembered_flight", "save_flight_note", "list_flight_notes", "record_landing_note", "defer_pilot_setting", "resolve_deferred_setting", "pause_checklist_narration", "resume_checklist_narration":
		candidate.tool = call
		candidate.kind = factRioConversationTool
		*fact = candidate
		return true
	default:
		return false
	}
}

func (s *voiceService) dispatchRioConversationTool(g *generation, call *dcsToolCall) {
	var args object
	result := object{"result": "invalid"}
	p, op := g.origin, s.operation
	if op == nil || s.generation != g || g.retired || s.current != p || p.epoch != g.epoch {
		return
	}
	arguments := []byte(call.Arguments)
	if (isRioLocalTool(call.Name) || p.capabilityEnrollment.active()) && uniqueVoiceFields(arguments) &&
		json.Unmarshal(arguments, &args) == nil && args != nil {
		switch call.Name {
		case "start_real_timer", "cancel_real_timer":
			result = s.handleRealTimer(op, call.Name, args)
		case "set_condition_alert", "cancel_condition_alert":
			result = s.handleConditionalAlert(op, call.Name, args)
		case "remember_flight_observation", "read_remembered_flight", "save_flight_note", "list_flight_notes", "record_landing_note":
			result = s.handleFlightNote(op, call.Name, args)
		case "defer_pilot_setting", "resolve_deferred_setting":
			var dispatched bool
			result, dispatched = s.handleDeferredSetting(g, call, args)
			if dispatched {
				return
			}
		case "pause_checklist_narration", "resume_checklist_narration":
			if call.Name == "resume_checklist_narration" && len(args) == 0 && op.checklistNarration.paused != nil {
				if s.startChecklistResume(g, call) {
					return
				}
				result = object{"result": "needs_checklist_status"}
				break
			}
			result = s.handleChecklistNarration(op, call.Name, args)
		case "get_kiki_status":
			if len(args) == 0 {
				result = object{"result": "ok", "rio_connected": true, "voice_ready": p.ready,
					"voice_active": op != nil, "activity": s.activitySnapshot()["selection"]}
			}
		case "list_rio_activities":
			if len(args) == 0 {
				result = object{"result": "ok", "activities": s.activitySnapshot()}
			}
		case "start_fallon_drill":
			if len(args) == 0 {
				result["result"] = s.requestHostedBriefing(g)
			}
		case "start_rio_activity", "end_rio_activity":
			activity, _ := args["activity"].(string)
			target, hasTarget := args["target_name"]
			start := call.Name == "start_rio_activity"
			if (activity == "dcs" || activity == "flight_training") &&
				fields(args, "activity", "target_name") &&
				(!hasTarget || start && activity == "dcs" && activityText(target)) {
				if g.activityRevision != s.activities.selectionRevision {
					result["result"] = "stale"
				} else {
					args["op"] = "end"
					if start {
						args["op"] = "start"
					}
					result["result"] = s.applyActivity(p, args)
				}
			}
		}
	}
	if s.operation != op || s.generation != g || g.retired || s.current != p || p.epoch != g.epoch {
		return
	}
	if result["quiet"] == true && (result["result"] == "ok" || result["result"] == "pending") {
		op.writes <- providerAction{
			providerActionID: providerActionID{kind: providerProgramReceipt, turn: g.token},
			dispatch:         &providerDispatch{},
			rioResult:        &realtimeToolReply{callID: call.CallID, output: result},
		}
		s.finishGeneration()
		if p.status("response_completed") != nil {
			s.detach(p)
		}
		return
	}
	s.replyRioConversationTool(g, call, result)
}

func (s *voiceService) replyRioConversationTool(g *generation, call *dcsToolCall, result object) {
	op := s.operation
	g.response = ""
	g.createDispatch = &providerDispatch{}
	reply := providerAction{
		providerActionID: providerActionID{kind: providerCreate, turn: g.token},
		dispatch:         g.createDispatch,
		rioResult:        &realtimeToolReply{callID: call.CallID, output: result},
	}
	// After End DCS the follow-up uses the normal General instructions.
	if s.activities.selection.kind == activityDCS {
		reply.dcs = g.dcs
	}
	op.writes <- reply
}
