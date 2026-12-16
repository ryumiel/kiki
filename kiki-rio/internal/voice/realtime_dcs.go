package voice

import (
	"slices"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
)

// Only owned DCS read continuations can accept another proposal. Its current
// turn can return a cached read result for a previously spent call ID.
func (p *realtimeProvider) acceptDCSTool(create realtimeCreate, settlement *realtimeDCSSettlement, registry *calls.Registry, fact *providerFact) bool {
	call := fact.tool
	if call == nil {
		return false
	}
	if definition := create.registeredDefinition; definition != nil &&
		!slices.ContainsFunc(definition.Tools, func(tool object) bool { return tool["name"] == call.Name }) {
		return false
	}
	memory := create.memoryOffered && memoryName(call.Name)
	if create.memoryFollowup && !memory && !create.saveReads[call.Name] {
		return false
	}
	if !(create.dcsFirst || create.readFollowup && (memory || create.saveReads[call.Name] || create.route.allowsFollowupRead(call))) ||
		(settlement.audioPart.item != "" && settlement.audioPart != fact.part) {
		return false
	}
	if !create.registerCall(registry, fact) {
		return false
	}

	if !memory && create.route.isTurnLocalRead(call) {
		p.relayReadHistoryPending.Store(true)
	}
	settlement.terminal = true
	if settlement.audioPart.item != "" && fact.part != settlement.donePart {
		settlement.lateAudio = fact.part
	}
	if !memory {
		p.rememberDCSHistory(call.ItemID)
	}
	fact.kind = factScopedTool
	return true
}

func checkRealtimeObservation(create realtimeCreate, fact providerFact, emit func(providerFact) bool) bool {
	return !create.followup || create.route == nil || create.route.turnContext().Err() != nil ||
		create.route.observationCurrent() ||
		emit(providerFact{kind: factObservationWithdrawn, token: fact.token, response: fact.response})
}

// Correlation permits a fresh request to reuse a native ID. Preserve the
// operation-wide replay fence for effects, including registered aliases.
func (create realtimeCreate) registerCall(registry *calls.Registry, fact *providerFact) bool {
	call := fact.tool
	if !validRealtimeID(call.CallID) {
		return false
	}
	owned := false
	if registry.Seen(call.CallID) {
		turn, _ := create.route.(*dcsTurn)
		clockAlias := turn != nil && turn.base != nil && turn.base.primitives[call.Name] == "device_clock"
		switch {
		case create.memoryOffered && memoryRead(call.Name), fact.kind == factDeviceClock, clockAlias:
			// These reads still need a fresh generation.
		case create.localProposals[call.Name] != 0 || create.route == nil || fact.kind == factSavedProgram || fact.kind == factEndConversation:
			return false
		default:
			if !create.route.isTurnLocalRead(call) && create.route.resultScope(*call) != scopedReadResult {
				return false
			}
			owned = create.route.hasOwnedRead(*call)
		}
	}
	return registry.Register(fact.token, fact.response, call, owned)
}
