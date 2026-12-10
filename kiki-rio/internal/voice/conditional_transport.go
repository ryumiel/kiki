package voice

import "github.com/ryumiel/kiki/kiki-rio/internal/coremodule"

type pilotAlertObservation = coremodule.PilotAlertObservation
type coreNoteObservation = coremodule.NoteObservation

func (s *voiceService) reconcileConditionalPublication(op *voiceOperation, mission object, unavailable bool) {
	binding, _ := coremodule.DecodeBinding(mission)
	op.corePolicy.ReconcileCondition(binding, mission == nil && unavailable, true, op)
}

func (s *voiceService) reconcileNotePublication(op *voiceOperation, mission object, unavailable bool) {
	binding, _ := coremodule.DecodeBinding(mission)
	op.corePolicy.ReconcileNote(s.noteStore, binding, mission == nil && unavailable, op)
}
