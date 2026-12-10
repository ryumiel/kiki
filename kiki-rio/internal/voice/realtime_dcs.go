package voice

import "slices"

// Only owned DCS read continuations can accept another proposal. Its current
// turn can return a cached read result for a previously spent call ID.
func (p *realtimeProvider) acceptDCSTool(create realtimeCreate, settlement *realtimeDCSSettlement, seenCalls map[string]struct{}, fact *providerFact) bool {
	call := fact.tool
	if call == nil {
		return false
	}
	if definition := create.registeredDefinition; definition != nil &&
		!slices.ContainsFunc(definition.Tools, func(tool object) bool { return tool["name"] == call.Name }) {
		return false
	}
	if create.route != nil {
		// This settlement also carries Rio-local tools. Only Core catalog
		// entries acquire Core's read-only classification.
		create.route.classifyCall(call)
	}
	if !(create.dcsFirst || create.readFollowup && create.route.allowsFollowupRead(call)) || len(seenCalls) >= maxRealtimeResponses ||
		(settlement.audioPart.item != "" && settlement.audioPart != fact.part) {
		return false
	}
	if _, duplicate := seenCalls[call.CallID]; duplicate && !create.route.hasOwnedRead(*call) {
		return false
	}
	seenCalls[call.CallID] = struct{}{}
	if create.route.isTurnLocalRead(call) {
		p.relayReadHistoryPending.Store(true)
	}
	settlement.terminal = true
	if settlement.audioPart.item != "" && fact.part != settlement.donePart {
		settlement.lateAudio = fact.part
	}
	p.rememberDCSHistory(call.ItemID)
	fact.kind = factScopedTool
	return true
}

func checkRealtimeObservation(create realtimeCreate, fact providerFact, emit func(providerFact) bool) bool {
	return !create.followup || create.route == nil || create.route.turnContext().Err() != nil ||
		create.route.observationCurrent() ||
		emit(providerFact{kind: factObservationWithdrawn, token: fact.token, response: fact.response})
}
