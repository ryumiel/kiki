package voice

func (r *trainingDirectorResult) apply(service *voiceService) {
	service.trainingDirection(r)
}

type trainingDirectorRecovered struct{}

func (trainingDirectorRecovered) apply(service *voiceService) {
	op := service.operation
	if op == nil {
		return
	}
	op.directorRecovering = false
	final := op.pendingFinal
	if final == nil {
		return
	}
	op.pendingFinal = nil
	if service.current != final.Peer || final.Peer.epoch != final.Epoch || service.generation == nil || service.generation.token != final.Turn {
		return
	}
	provider, ok := op.provider.(*trainingProvider)
	if !ok {
		service.lose()
		return
	}
	service.sendTrainingInput(provider, *final)
}

type trainingDraftResult trainingDirectorResult

func (r *trainingDraftResult) apply(service *voiceService) {
	op := service.operation
	if op == nil || r == nil {
		return
	}
	draft := op.draft
	input := r.input
	if draft != nil && !draft.fence.Load() && input.DraftFence == draft.fence && input.Operation == op && input.Turn == draft.turn && input.Epoch == draft.epoch && input.Item == draft.item {
		draft.result = (*trainingDirectorResult)(r)
		service.finishTrainingDraft(op)
	}
}

func (r *trainingStreamEvent) apply(service *voiceService) {
	service.startTrainingPreview(r)
}

func (r *trainingAssessmentResult) apply(service *voiceService) {
	if state := service.training.current(service.operation); state != nil {
		state.receiveAssessment(service.operation, service.current, r)
	}
}

func (*trainingProvider) acceptFact(generation *generation, fact providerFact) bool {
	switch fact.kind {
	case factCommitted, factCleared, factInputError, factPilotFinal, factPilotPartial:
		return !fact.auxiliary
	case factCreated, factPCM, factPartDone, factTerminal, factInvalid, factAssistantItem, factHistoryEdited, factHistoryRejected:
		if !fact.auxiliary {
			return generation != nil && generation.role
		}
		return fact.kind == factHistoryEdited || fact.kind == factHistoryRejected ||
			generation != nil && generation.instructor
	default:
		return true
	}
}
