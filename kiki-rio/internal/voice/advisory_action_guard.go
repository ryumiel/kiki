package voice

import (
	"encoding/json"
	"regexp"
	"strings"
)

var explicitCompoundAction = regexp.MustCompile(`(?i)\b(?:and|then)\s+(?:change|switch|set|tune|select|transmit|send)\b`)

// A comparison or draft does not authorize a simulator mutation. Explicit
// action verbs keep compound requests eligible for normal dispatch.
func advisoryOnlyPilotRequest(text string) bool {
	text = strings.ToLower(strings.TrimSpace(text))
	if text == "" {
		return false
	}
	negative := strings.Contains(text, "do not ") || strings.Contains(text, "don't ") || strings.Contains(text, "하지 마") || strings.Contains(text, "하지마")
	if !negative && (explicitCompoundAction.MatchString(text) || strings.Contains(text, "바꿔줘") || strings.Contains(text, "맞춰줘") || strings.Contains(text, "송신해") || strings.Contains(text, "전송해")) {
		return false
	}
	comparison := (strings.Contains(text, "fuel") && (strings.Contains(text, "versus") || strings.Contains(text, " vs ") || strings.Contains(text, "compare"))) ||
		(strings.Contains(text, "연료") && (strings.Contains(text, "대체공항") || strings.Contains(text, "비교")))
	draft := (strings.Contains(text, "summar") || strings.Contains(text, "draft") || strings.Contains(text, "one line")) && (strings.Contains(text, "wingman") || strings.Contains(text, "handoff") || strings.Contains(text, "hand over") || strings.Contains(text, "to send")) ||
		(strings.Contains(text, "정리") && (strings.Contains(text, "인계") || strings.Contains(text, "윙맨")))
	return comparison || draft
}

func (s *voiceService) pilotRequestedAdvisoryOnly(g *generation) bool {
	pilot := s.pilot
	return g != nil && pilot != nil && pilot.published && pilot.origin == g.origin &&
		pilot.epoch == g.epoch && pilot.item == g.dcsInputItem && advisoryOnlyPilotRequest(pilot.text)
}

func (s *voiceService) pilotRequestedDeferred(g *generation) bool {
	pilot := s.pilot
	if g == nil || !deferredPilotCurrent(pilot, g) {
		return false
	}
	text := strings.ToLower(pilot.text)
	for _, phrase := range []string{"wait until", "hold until", "not yet", "when i say", "don't change", "do not change", "아직", "기다려", "말하면", "이라고 하면", "라고 하면", "하지 마", "하지마"} {
		if strings.Contains(text, phrase) {
			return true
		}
	}
	return false
}

func (s *voiceService) blocksPendingSettingBypass(g *generation, call *dcsToolCall) bool {
	if s.operation == nil || call == nil || call.timerName() != "execute_jester" {
		return false
	}
	pending := s.operation.pendingSetting
	if pending != nil && !pending.belongsTo(g) {
		s.operation.pendingSetting = nil
	}
	// A release cue authorizes only the arguments saved by the original request.
	if s.operation.pendingSetting == nil && !deferredNowSpoken(s.pilot, g) && !deferredWaitSpoken(s.pilot, g) {
		return false
	}
	var args struct {
		Intent string `json:"intent"`
	}
	if json.Unmarshal([]byte(call.Arguments), &args) != nil {
		return true
	}
	return args.Intent == "JESTER.TUNE_ARC182_PRESET" || args.Intent == "JESTER.TUNE_TACAN"
}
