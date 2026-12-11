package voice

import (
	"encoding/json"

	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

func (s *voiceService) dispatchRioConversationTool(g *generation, call *dcsToolCall) {
	var args object
	result := object{"result": "invalid"}
	p, op := g.origin, s.operation
	if op == nil || s.generation != g || g.retired || s.current != p || p.epoch != g.epoch {
		return
	}
	arguments := []byte(call.Arguments)
	applicationTool := op.application != nil && op.application.OwnsLocalTool(call.Name)
	if g.base != nil {
		if g.base.author.active() && g.base.definition.LocalProposals[call.Name] == interaction.ConversationProposal &&
			uniqueVoiceFields(arguments) && json.Unmarshal(arguments, &args) == nil && args != nil && len(args) == 0 {
			result = object{"result": "ok", "voice_ready": p.ready, "activity": s.activitySnapshot()["selection"]}
		}
	} else if (applicationTool || isRealTimerTool(call.Name) || p.capabilityEnrollment.active()) && uniqueVoiceFields(arguments) &&
		json.Unmarshal(arguments, &args) == nil && args != nil {
		switch {
		case isRealTimerTool(call.Name):
			result = s.handleRealTimer(op, call.Name, args)
		case applicationTool:
			if op.ctx.Err() == nil {
				result = op.application.LocalTool(call.Name, args)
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
		case call.Name == "start_rio_activity" || call.Name == "end_rio_activity":
			activity, _ := args["activity"].(string)
			target, hasTarget := args["target_name"]
			start := call.Name == "start_rio_activity"
			policy, known := legacyActivity(activity)
			if known &&
				fields(args, "activity", "target_name") &&
				(!hasTarget || start && policy.core && activityText(target)) {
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
	if g.base != nil || s.activities.selection.hasCore() {
		reply.route = g.dcs.providerRoute()
	}
	op.writes <- reply
}
