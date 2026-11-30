package voice

// A provider can propose one DCS call only on the first completed response.
// Call IDs remain spent for the lifetime of the provider session.
func (p *realtimeProvider) acceptDCSTool(create realtimeCreate, settlement *realtimeDCSSettlement, seenCalls map[string]struct{}, fact *providerFact) bool {
	call := fact.tool
	if !create.dcsFirst || call == nil || len(seenCalls) >= maxRealtimeResponses ||
		(settlement.audioPart.item != "" && settlement.audioPart != fact.part) {
		return false
	}
	if _, duplicate := seenCalls[call.CallID]; duplicate {
		return false
	}
	seenCalls[call.CallID] = struct{}{}
	settlement.terminal = true
	if settlement.audioPart.item != "" && fact.part != settlement.donePart {
		settlement.lateAudio = fact.part
	}
	p.rememberDCSHistory(call.ItemID)
	fact.kind = factDCSTool
	return true
}

func checkRealtimeDCSObservation(create realtimeCreate, fact providerFact, emit func(providerFact) bool) bool {
	return !create.followup || create.dcs == nil || create.dcs.ctx.Err() != nil ||
		create.dcs.observationCurrent() ||
		emit(providerFact{kind: factDCSObservationWithdrawn, token: fact.token, response: fact.response})
}

func (t *dcsTurn) availableTools(followup bool) []object {
	if followup || t.baseline.Load() == nil {
		return []object{}
	}
	return t.tools()
}
