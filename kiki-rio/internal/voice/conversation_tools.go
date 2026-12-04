package voice

import (
	"encoding/json"
	"fmt"
	"reflect"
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
	dcsTool("get_mission_time", "Check whether Rio has an authoritative mission clock. Do not use the real-world clock for an explicitly requested mission time.", object{}),
}

const rioConversationRouting = "\nUse get_kiki_status for explicit Kiki status, or for an unspecified status without a current DCS mission. Use the selected Core's query_flight_state for flight status in a current DCS mission. If flight readings are unavailable, say so. Use get_mission_time for mission time and for an unspecified time when a DCS mission is current. Use only the capturing device's clock for explicit real-world time or unspecified time without a current mission. Report unavailable sources. For the tools that change activities, call only after an explicit request. Send a single tool call before speaking."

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
	case "list_rio_activities", "start_rio_activity", "start_fallon_drill", "end_rio_activity", "get_kiki_status", "get_mission_time":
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
	if p.capabilityEnrollment.active() && uniqueVoiceFields(arguments) &&
		json.Unmarshal(arguments, &args) == nil && args != nil {
		switch call.Name {
		case "get_mission_time":
			if len(args) == 0 {
				s.readMissionClock(g, call)
				return
			}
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
	s.replyRioConversationTool(g, call, result)
}

func (s *voiceService) readMissionClock(g *generation, call *dcsToolCall) {
	op, peer := s.operation, g.origin
	finish := func(outcome string, output object) {
		if s.generation != g || g.retired || s.operation != op || s.current != peer || peer.epoch != g.epoch {
			return
		}
		result := object{"result": "unavailable", "source": "mission_clock"}
		relay := g.activityCore
		if outcome == "executed" && peer.capabilityEnrollment.active() && relay != nil &&
			g.activityRevision == s.activities.selectionRevision && relay.state.current.id == g.activityPublication &&
			output["source"] == "mission_clock" && reflect.DeepEqual(output["binding"], relay.mission) {
			if clock, ok := missionClockTime(output); ok {
				result["result"], result["mission_time"] = "ok", clock
				g.coreRelaySpeech = coreRelayReadSpeech{relay: relay, publication: g.activityPublication}
			} else if output["status"] == "stale" {
				result["status"] = "stale"
			}
		}
		s.replyRioConversationTool(g, call, result)
	}
	if g.activityRevision != s.activities.selectionRevision ||
		!s.invokeSelectedCore(g.activityCore, g.activityPublication, "query_mission_time", object{}, true, finish) {
		finish("unavailable", nil)
	}
}

func missionClockTime(output object) (string, bool) {
	seconds, ok := output["seconds_since_midnight"].(float64)
	if output["status"] != "current" || !ok || seconds < 0 || seconds >= 86400 || seconds != float64(int(seconds)) {
		return "", false
	}
	n := int(seconds)
	return fmt.Sprintf("%02d:%02d:%02d", n/3600, n/60%60, n%60), true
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
	if call.Name == "get_mission_time" && result["result"] == "ok" {
		reply.rioResult.turnLocalID = dcsResultItemID(g.token)
	}
	// After End DCS the follow-up uses the normal General instructions.
	if s.activities.selection.kind == activityDCS {
		reply.dcs = g.dcs
	}
	op.writes <- reply
}
