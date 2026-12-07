package voice

// Only owned DCS read continuations can accept another proposal. Its current
// turn can return a cached read result for a previously spent call ID.
func (p *realtimeProvider) acceptDCSTool(create realtimeCreate, settlement *realtimeDCSSettlement, seenCalls map[string]struct{}, fact *providerFact) bool {
	call := fact.tool
	if call != nil && create.dcs != nil {
		// This settlement also carries Rio-local tools. Only Core catalog
		// entries acquire Core's read-only classification.
		create.dcs.bindCoreDescriptor(call)
	}
	if call == nil || !(create.dcsFirst || create.readFollowup && create.dcs.allowsFollowupRead(call)) || len(seenCalls) >= maxRealtimeResponses ||
		(settlement.audioPart.item != "" && settlement.audioPart != fact.part) {
		return false
	}
	if _, duplicate := seenCalls[call.CallID]; duplicate && !create.dcs.hasOwnedRead(*call) {
		return false
	}
	seenCalls[call.CallID] = struct{}{}
	if call.publicationTool != nil && call.readOnly() {
		p.relayReadHistoryPending.Store(true)
	}
	settlement.terminal = true
	if settlement.audioPart.item != "" && fact.part != settlement.donePart {
		settlement.lateAudio = fact.part
	}
	p.rememberDCSHistory(call.ItemID)
	fact.kind = factDCSTool
	return true
}

func (t *dcsTurn) allowsFollowupRead(call *dcsToolCall) bool {
	if t == nil || !call.readOnly() {
		return false
	}
	if t.catalog != nil {
		entry := t.catalog.byName[call.Name]
		return entry != nil && entry == call.publicationTool && entry.device == nil
	}
	return t.attachment != nil
}

func checkRealtimeDCSObservation(create realtimeCreate, fact providerFact, emit func(providerFact) bool) bool {
	return !create.followup || create.dcs == nil || create.dcs.ctx.Err() != nil ||
		create.dcs.observationCurrent() ||
		emit(providerFact{kind: factDCSObservationWithdrawn, token: fact.token, response: fact.response})
}

func (t *dcsTurn) availableTools(followup, readFollowup bool) []object {
	if t.relayTools != nil {
		if followup {
			if !readFollowup || t.catalog == nil {
				return []object{}
			}
			reads := []object{}
			for _, tool := range t.relayTools {
				name, _ := tool["name"].(string)
				entry := t.catalog.byName[name]
				if entry != nil && entry.device == nil && entry.descriptor["readOnly"] == true {
					reads = append(reads, tool)
				}
			}
			return reads
		}
		return t.relayTools
	}
	if t.baseline.Load() == nil {
		return []object{}
	}
	if followup {
		if readFollowup && t.canOfferMoreReads() {
			if t.attachment != nil && t.coreTools.Load() != nil {
				return t.coreCatalogTools(true)
			}
			if t.attachment != nil && t.route != nil && t.route.supervised {
				return []object{}
			}
			return ownedDCSReadTools
		}
		return []object{}
	}
	return t.tools()
}
