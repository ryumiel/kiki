package voice

import (
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
)

func legacyPersonalInstructions(prompts object) string {
	return kikiapp.WithPersonalPreferences(kikiapp.PersonalInstructions, prompts)
}

// providerInteraction captures application offers for the adapter to combine
// with the admitted route definition at write time.
func (s *voiceService) providerInteraction(op *voiceOperation, action providerAction) providerAction {
	if action.announcement || action.programClarify {
		return action
	}
	if action.route == nil && action.instructions == "" && s.config.personalInstructions != nil {
		action.instructions = s.config.personalInstructions(op.state.prompts)
	}
	turn := kikiapp.Turn{
		Instructions: action.instructions, ClockResult: action.clockResult != nil, LocalResult: action.rioResult != nil,
		ClockTool: action.clockTool, ProgramTool: action.programTool, LocalTools: action.rioTools,
	}
	if s.config.generalEndTool {
		turn.EndTool = endConversationTool
	}
	if action.timerTools {
		turn.TimerTools, turn.ConditionTools, turn.NoteTools = realTimerTools, conditionalAlertTools, flightNoteTools
	}
	action.legacyInteraction = func(admitted *interaction.TurnContext) interaction.Definition {
		input := turn
		input.Context = admitted
		return kikiapp.DefineInteraction(input)
	}
	return action
}
