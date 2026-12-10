package voice

// operationApplicationPolicy consumes admitted events and returns application
// results during the operation lifetime. Dispatch and receipts stay in Rio.
type operationApplicationPolicy interface {
	reconcilePublication(mission object, unavailable bool)
	observePublication(mission object, observation any) error
	observeSnapshot(*coreContext)
	ownsLocalTool(name string) bool
	localTool(name string, args object) object
	startTool(*dcsToolCall)
	acceptsToolResult(*dcsToolCall) bool
	applyToolResult(*dcsToolCall, object)
	finishTool(*dcsToolCall)
	resetMission()
	expireTimer(id, kind string) (string, bool)
	noticeSpeech(group, id, text string) string
}
