package voice

import (
	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/voiceruntime"
)

func baseArguments(properties object, required ...string) object {
	return voiceruntime.FunctionDescriptor("", "", properties, required...)["parameters"].(object)
}

var basePrimitives = map[string]object{
	baseStatusPrimitive: baseArguments(object{}),
	"activity_list":     baseArguments(object{}),
	"activity_select": baseArguments(object{
		"activity":    object{"type": "string", "minLength": 1},
		"target_name": object{"type": "string"},
	}, "activity"),
	"activity_end": baseArguments(object{
		"activity": object{"type": "string", "minLength": 1},
	}, "activity"),
	"device_clock":         baseArguments(object{}),
	"elapsed_timer_start":  realTimerTools[0]["parameters"].(object),
	"elapsed_timer_cancel": realTimerTools[1]["parameters"].(object),
}

func primitiveName(tool object) string {
	name, _ := tool["primitive"].(string)
	return name
}

func (s *voiceService) runBasePrimitive(g *generation, call *calls.Call, args object) object {
	p := g.origin
	enrolled := p.capabilityEnrollment.active() && !pairingRevoked(p.conn)
	switch g.base.primitives[call.Name] {
	case baseStatusPrimitive:
		if len(args) == 0 {
			return object{"result": "ok", "rio_connected": true, "voice_ready": p.ready,
				"voice_active": true, "activity": s.activitySnapshot()["selection"]}
		}
	case "activity_list":
		if len(args) == 0 && p.activityAccess() && enrolled {
			return object{"result": "ok", "activities": s.activitySnapshot()}
		}
	case "activity_select", "activity_end":
		if p.activityAccess() && enrolled {
			return s.runConversationActivity(g, args, g.base.primitives[call.Name] == "activity_select")
		}
	case "device_clock":
		if len(args) == 0 && !g.tools.ClockUsed() && !g.progress.terminal {
			s.dispatchDeviceClock(g, call)
			return nil
		}
	case "elapsed_timer_start":
		if enrolled {
			result := s.handleRealTimer(s.operation, "start_real_timer", args)
			if id, ok := result["timer_id"].(string); ok && g.base.general {
				s.operation.previousTimer = timerReference{id, g.epoch, g.base.author, g.activityRevision}
			}
			return result
		}
	case "elapsed_timer_cancel":
		if enrolled {
			if g.activityRevision != s.activities.selection.Revision {
				return object{"result": "stale"}
			}
			return s.handleRealTimer(s.operation, "cancel_real_timer", args)
		}
	}
	return object{"result": "invalid"}
}

func (s *voiceService) runConversationActivity(g *generation, args object, start bool) object {
	activity, _ := args["activity"].(string)
	target, hasTarget := args["target_name"]
	if !isCapabilityID(activity) || !fields(args, "activity", "target_name") ||
		hasTarget && !(start && activity != ReservedTrainingActivity && activityText(target)) {
		return object{"result": "invalid"}
	}
	if g.activityRevision != s.activities.selection.Revision {
		return object{"result": "stale"}
	}
	args["op"] = "end"
	if start {
		args["op"] = "start"
	}
	s.selectingRequest = s.activeRequest
	result := s.applyActivity(g.origin, args)
	s.selectingRequest = nil
	if result == "ok" && g == s.generation {
		g.tools.SelectedActivity(s.requestScope(g).Activity)
	}
	return object{"result": result}
}
