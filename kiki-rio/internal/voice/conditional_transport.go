package voice

func (op *voiceOperation) reconcileApplication(mission object, unavailable bool) {
	if op.application != nil {
		op.application.ReconcilePublication(mission, unavailable)
	}
}
