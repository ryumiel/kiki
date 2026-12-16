package voice

import (
	"github.com/ryumiel/kiki/kiki-rio/internal/conditions"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
)

// providerInteraction captures application offers for the adapter to combine
// with the admitted route definition at write time.
func (s *voiceService) providerInteraction(op *voiceOperation, action providerAction) providerAction {
	if action.announcement || action.programClarify {
		return action
	}
	turn := interaction.Turn{
		Instructions: action.instructions, ClockResult: action.clockResult != nil, LocalResult: action.rioResult != nil,
		ClockTool: action.clockTool, ProgramTool: action.programTool, LocalTools: action.rioTools,
		UseGeneralInstructions: s.config.generalInstructions || action.rioTools != nil || action.preference.Observe != nil,
		Preferences:            op.state.prompts, Preference: action.preference,
	}
	if s.config.generalEndTool {
		turn.EndTool = endConversationTool
	}
	if action.timerTools {
		turn.TimerTools, turn.ConditionTools, turn.NoteTools = realTimerTools, s.config.integration.Conditions, s.config.integration.Notes
	}
	define := s.config.turnPolicy.Define
	if define == nil {
		define = interaction.Define
	}
	action.defineInteraction = func(admitted *interaction.TurnContext) interaction.Definition {
		input := turn
		input.Context = admitted
		if admitted != nil && admitted.Registered && admitted.AllowConditions {
			input.ConditionTools = conditions.Tools
		}
		if action.general != nil {
			input.Preferences = nil
			input.Preference = interaction.Preference{}
			input.UseGeneralInstructions = false
		}
		d := define(input)
		if action.general != nil {
			route, _ := action.route.(*dcsTurn)
			if action.route == nil || route != nil && (route.base != nil || route.catalog != nil && route.catalog.generalActivity && !route.catalog.registered) {
				d.Instructions = kikiapp.GeneralInstructions(action.general.Settings)
				if route != nil && route.previousTimerID != "" && admitted != nil && admitted.First {
					d.Instructions += "\nThe preceding turn started an elapsed timer with timer_id " + route.previousTimerID + "."
				}
			} else {
				d.Instructions += kikiapp.ActivityDetail(action.general.Settings)
			}
		}
		if s.config.mode == "general" && action.memory == nil && action.saveSequence == 0 {
			route, _ := action.route.(*dcsTurn)
			initial := !turn.LocalResult && !turn.ClockResult && action.tool == nil
			// A registered General turn keeps the same instructions through
			// the provider's bounded foreground continuation.
			if route != nil && route.base != nil && route.base.general || initial && (action.route == nil || route != nil && route.base == nil) {
				d.Instructions += memoryUnavailable
			}
		}
		return d
	}
	return action
}
