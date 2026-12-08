package voice

import (
	"encoding/json"
	"regexp"
	"strings"
)

type deferredSetting struct {
	origin           *voiceAttachment
	epoch            *deliveryEpoch
	binding          coreBinding
	core             *attachedCoreRelay
	activityRevision uint64
	createdTurn      uint64
	arguments        string
}

var deferredSettingTools = []object{
	dcsTool("defer_pilot_setting", "Only when the pilot explicitly requests waiting, save an F-14 RIO radio preset or TACAN setting without executing it. A later explicit 'now' applies the original setting. Never use for an immediate change.", object{
		"intent":  enum("JESTER.TUNE_ARC182_PRESET", "JESTER.TUNE_TACAN"),
		"channel": object{"type": "integer", "minimum": 1, "maximum": 126},
		"band":    enum("X", "Y"), "mode": enum("TR", "AA"),
	}, "intent", "channel"),
	dcsTool("resolve_deferred_setting", "Apply the pending setting only after the pilot explicitly says now; cancel when the pilot requests cancellation. Never use for reported or future speech.", object{
		"decision": enum("now", "cancel"),
	}, "decision"),
}

func isDeferredSettingTool(name string) bool {
	return name == "defer_pilot_setting" || name == "resolve_deferred_setting"
}

func currentDeferredBinding(g *generation) (coreBinding, bool) {
	if g == nil || g.dcs == nil {
		return coreBinding{}, false
	}
	if g.activityBound {
		if g.activityCore == nil || g.activityCore.mission == nil || g.activityCore.missionUnavailable {
			return coreBinding{}, false
		}
		raw, err := json.Marshal(g.activityCore.mission)
		if err != nil {
			return coreBinding{}, false
		}
		var binding coreBinding
		if json.Unmarshal(raw, &binding) != nil || !binding.matches(binding) {
			return coreBinding{}, false
		}
		return binding, true
	}
	baseline := g.dcs.baseline.Load()
	if baseline == nil || !baseline.usable() {
		return coreBinding{}, false
	}
	return baseline.Binding, true
}

func (p *deferredSetting) belongsTo(g *generation) bool {
	binding, ok := currentDeferredBinding(g)
	return ok && p.binding.matches(binding) && p.origin == g.origin && p.epoch == g.epoch &&
		p.core == g.activityCore && (!g.activityBound || p.activityRevision == g.activityRevision)
}

func canDeferJester(g *generation) bool {
	if g.activityBound {
		if !g.origin.activityAccess() || !g.origin.capabilityEnrollment.active() || g.dcs.catalog == nil {
			return false
		}
		for _, tool := range g.dcs.catalog.byName {
			if tool.device == nil && tool.descriptor["id"] == "execute_jester" && tool.descriptor["readOnly"] == false {
				return true
			}
		}
		return false
	}
	return g.dcs.actions && g.dcs.actionLifetime() != nil && g.dcs.actionLifetime().Err() == nil
}

func validDeferredArguments(args object) bool {
	intent, _ := args["intent"].(string)
	if !fields(args, "intent channel", "band mode") {
		return false
	}
	switch intent {
	case "JESTER.TUNE_ARC182_PRESET":
		return len(args) == 2 && integer(args["channel"], 1, 30)
	case "JESTER.TUNE_TACAN":
		band, _ := args["band"].(string)
		mode, _ := args["mode"].(string)
		return len(args) == 4 && integer(args["channel"], 1, 126) && (band == "X" || band == "Y") && (mode == "TR" || mode == "AA")
	default:
		return false
	}
}

var deferredNowPattern = regexp.MustCompile(`(?i)^(now|now please|do it now|change it now|set it now|execute now|go ahead|지금|지금 해|지금 해줘|지금 바꿔|지금 바꿔줘|지금 실행해|지금 실행해줘)[.!\s]*$`)

func deferredPilotCurrent(pilot *pilotTurn, g *generation) bool {
	return pilot != nil && pilot.published && pilot.origin == g.origin && pilot.epoch == g.epoch &&
		g.dcsInputItem != "" && pilot.item == g.dcsInputItem
}

func deferredNowSpoken(pilot *pilotTurn, g *generation) bool {
	return deferredPilotCurrent(pilot, g) && deferredNowPattern.MatchString(strings.TrimSpace(pilot.text))
}

var deferredCancelPattern = regexp.MustCompile(`(?i)^(cancel|cancel it|never mind|취소|취소해|취소해줘|하지 마|하지마)[.!\s]*$`)

func deferredWaitSpoken(pilot *pilotTurn, g *generation) bool {
	if !deferredPilotCurrent(pilot, g) {
		return false
	}
	text := strings.ToLower(strings.TrimSpace(pilot.text))
	if strings.HasSuffix(text, "?") {
		return false
	}
	for _, phrase := range []string{"wait", "hold", "until i", "when i say", "기다", "말하면", "말할 때", "이라고 하면", "라고 하면", "그때"} {
		if strings.Contains(text, phrase) {
			return true
		}
	}
	return false
}

func (s *voiceService) handleDeferredSetting(g *generation, call *dcsToolCall, args object) (object, bool) {
	op := s.operation
	if op == nil || g == nil || s.generation != g || g.retired || s.current != g.origin || g.origin.epoch != g.epoch || op.ctx.Err() != nil {
		return object{"result": "unavailable"}, false
	}
	if call.Name == "defer_pilot_setting" {
		if !validDeferredArguments(args) {
			return object{"result": "invalid"}, false
		}
		if !deferredWaitSpoken(s.pilot, g) {
			return object{"result": "awaiting_explicit_wait"}, false
		}
		binding, ok := currentDeferredBinding(g)
		if !ok || !canDeferJester(g) {
			return object{"result": "unavailable"}, false
		}
		raw, err := json.Marshal(args)
		if err != nil {
			return object{"result": "invalid"}, false
		}
		op.pendingSetting = &deferredSetting{origin: g.origin, epoch: g.epoch, binding: binding, core: g.activityCore, activityRevision: g.activityRevision, createdTurn: g.token, arguments: string(raw)}
		return object{"result": "pending"}, false
	}
	if call.Name != "resolve_deferred_setting" || !fields(args, "decision", "") {
		return object{"result": "invalid"}, false
	}
	decision, _ := args["decision"].(string)
	if decision != "cancel" && decision != "now" {
		return object{"result": "invalid"}, false
	}
	pending := op.pendingSetting
	if pending == nil {
		return object{"result": "not_found"}, false
	}
	if decision == "cancel" {
		if !deferredPilotCurrent(s.pilot, g) || !deferredCancelPattern.MatchString(strings.TrimSpace(s.pilot.text)) {
			return object{"result": "awaiting_explicit_cancel"}, false
		}
		op.pendingSetting = nil
		return object{"result": "cancelled"}, false
	}
	if pending.createdTurn == g.token || !deferredNowSpoken(s.pilot, g) {
		return object{"result": "awaiting_explicit_now"}, false
	}
	if !pending.belongsTo(g) || !canDeferJester(g) {
		op.pendingSetting = nil
		return object{"result": "context_changed"}, false
	}
	action := &dcsToolCall{Name: "execute_jester", ItemID: call.ItemID, CallID: call.CallID, Arguments: pending.arguments}
	if g.activityBound {
		for name, tool := range g.dcs.catalog.byName {
			if tool.device == nil && tool.descriptor["id"] == "execute_jester" && tool.descriptor["readOnly"] == false {
				action.Name = name
				action.publicationTool = tool
				break
			}
		}
		if action.publicationTool == nil {
			op.pendingSetting = nil
			return object{"result": "unavailable"}, false
		}
	} else if !g.dcs.bindCoreDescriptor(action) || action.coreDescriptor == nil || action.readOnly() {
		op.pendingSetting = nil
		return object{"result": "unavailable"}, false
	}
	op.pendingSetting = nil
	g.dcsToolUsed = true
	g.dcsToolCount++
	g.deferredReleaseAuthorized = true
	s.dispatchDCSTool(g, action)
	return nil, true
}
