package kikiapp

import "github.com/ryumiel/kiki/kiki-rio/internal/voiceruntime"

var rioConversationTools = []map[string]any{
	voiceruntime.FunctionDescriptor("list_rio_activities", "Show the selected Rio activity and available DCS Cores.", map[string]any{}),
	voiceruntime.FunctionDescriptor("start_rio_activity", "Select DCS or enable Flight Training without beginning the drill. An optional target is a named DCS Core or host.", map[string]any{
		"activity": map[string]any{"type": "string", "enum": []string{"dcs", "flight_training"}}, "target_name": map[string]any{"type": "string"},
	}, "activity"),
	voiceruntime.FunctionDescriptor("start_fallon_drill", "Begin the Fallon briefing when the pilot explicitly says Start Flight Training or Start the Fallon drill. Use start_rio_activity to only enable Flight Training.", map[string]any{}),
	voiceruntime.FunctionDescriptor("end_rio_activity", "End the selected Rio activity only on explicit request. Ending DCS returns the shared conversation to General and leaves the simulator and local controls running.", map[string]any{
		"activity": map[string]any{"type": "string", "enum": []string{"dcs", "flight_training"}},
	}, "activity"),
	voiceruntime.FunctionDescriptor("get_kiki_status", "Report Kiki connection, voice operation and Rio activity status. Do not use this for aircraft readings.", map[string]any{}),
}

var rioModuleConversationTools = []map[string]any{
	rioConversationTools[0],
	voiceruntime.FunctionDescriptor("start_rio_activity", "Select DCS. An optional target is a named Core or host.", map[string]any{
		"activity": map[string]any{"type": "string", "enum": []string{"dcs"}}, "target_name": map[string]any{"type": "string"},
	}, "activity"),
	rioConversationTools[3],
	rioConversationTools[4],
}

// ConversationTools returns the offers for the installed activity composition.
func ConversationTools(hostedCompatibility bool) []map[string]any {
	if hostedCompatibility {
		return rioConversationTools
	}
	return rioModuleConversationTools
}
