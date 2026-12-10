package voice

import (
	"encoding/json"

	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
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

var rioModuleConversationTools = []object{
	rioConversationTools[0],
	dcsTool("start_rio_activity", "Select DCS. An optional target is a named Core or host.", object{
		"activity": enum("dcs"), "target_name": object{"type": "string"},
	}, "activity"),
	rioConversationTools[3],
	rioConversationTools[4],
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
		switch {
		case isRealTimerTool(call.Name):
			result = s.handleRealTimer(op, call.Name, args)
		case coremodule.IsPilotTool(call.Name):
			if op.ctx.Err() == nil {
				result = op.corePolicy.HandleTool(call.Name, args, newConversationID, s.noteStore, op)
			} else {
				result = object{"result": "unavailable"}
			}
		case call.Name == "get_kiki_status":
			if len(args) == 0 {
				result = object{"result": "ok", "rio_connected": true, "voice_ready": p.ready,
					"voice_active": op != nil, "activity": s.activitySnapshot()["selection"]}
			}
		case call.Name == "list_rio_activities":
			if len(args) == 0 {
				result = object{"result": "ok", "activities": s.activitySnapshot()}
			}
		case call.Name == "start_fallon_drill":
			if len(args) == 0 {
				result["result"] = s.requestHostedBriefing(g)
			}
		case call.Name == "start_rio_activity" || call.Name == "end_rio_activity":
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
		reply.route = g.dcs.providerRoute()
	}
	op.writes <- reply
}
