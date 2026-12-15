package voice

import "github.com/ryumiel/kiki/kiki-rio/internal/corewire"

// OperationApplication consumes admitted events and returns application
// results during the operation lifetime. Dispatch and receipts stay in Rio.
type OperationApplication interface {
	ReconcilePublication(mission object, unavailable bool)
	ObservePublication(mission object, observation any) error
	ObserveSnapshot(*corewire.Snapshot)
	OwnsLocalTool(name string) bool
	LocalTool(name string, args object) object
	StartTool(*ApplicationCall)
	AcceptsToolResult(*ApplicationCall) bool
	ApplyToolResult(*ApplicationCall, object)
	FinishTool(*ApplicationCall)
	ResetMission()
	ExpireTimer(id, kind string) (string, bool)
	NoticeSpeech(group, id, text string) string
}

// ApplicationCall carries the exact dispatch identity into application policy.
type ApplicationCall struct {
	Name, Arguments string
}

type OperationEffects struct {
	Enqueue func(group, id, text string)
	Discard func(group, id string)
	NextID  func() string
}

func (op *voiceOperation) applicationEffects() OperationEffects {
	return OperationEffects{Enqueue: op.enqueueNotice, Discard: op.discardNotices, NextID: newConversationID}
}
