package voice

import "github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"

func defineInteraction(a providerAction, create *realtimeCreate, endConversation bool) kikiapp.Definition {
	turn := kikiapp.Turn{
		Instructions: a.instructions, ClockResult: create.clockResult, LocalResult: create.rioResult,
		ClockTool: a.clockTool, ProgramTool: a.programTool,
	}
	if route := create.route; route != nil {
		turn.Context = route.interactionContext(create.dcsFirst, create.followup, create.readFollowup)
	}
	if endConversation {
		turn.EndTool = endConversationTool
	}
	if a.timerTools {
		turn.TimerTools, turn.ConditionTools, turn.NoteTools = realTimerTools, conditionalAlertTools, flightNoteTools
	}
	if a.rioTools {
		turn.LocalTools = rioConversationTools
	}
	definition := kikiapp.DefineInteraction(turn)
	create.endTool, create.clockTool = definition.End, definition.Clock
	create.timerTools, create.conditionalTools = definition.Timer, definition.Condition
	create.rioTools = definition.Local
	create.programTool = create.programTool || definition.Program
	return definition
}
