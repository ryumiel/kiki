package voice

// savedProgramTurn belongs to one generation. The service owns the pending
// request across generations and supplies the current attachment on delivery.
type savedProgramTurn struct {
	offer    savedProgramOffer
	proposal *savedProgramProposal
	reply    *savedProgramRequest
	answer   *pilotTurn
	readBack *savedProgramRequest
}

type savedProgramOffer struct {
	choices  []capabilitySelection
	refresh  map[*voiceAttachment]*capabilityPublication
	replaced bool
}

func (t *savedProgramTurn) retire() {
	*t = savedProgramTurn{}
}

func (t *savedProgramTurn) beginReply(r *savedProgramRequest) {
	*t = savedProgramTurn{reply: r}
}

func (t *savedProgramTurn) offerPrograms(choices []capabilitySelection, refresh map[*voiceAttachment]*capabilityPublication) {
	t.offer.choices, t.offer.refresh = choices, refresh
}

func (t *savedProgramTurn) pendingReply() *savedProgramRequest {
	return t.reply
}

func (t *savedProgramTurn) clarifying() bool {
	return t.reply != nil && t.reply.clarification != nil
}

func (t *savedProgramTurn) bindAnswer(pilot *pilotTurn) {
	t.offer.choices = t.reply.clarification.catalog
	t.answer = pilot
}

func (t *savedProgramTurn) matchesAnswer(pilot *pilotTurn) bool {
	return pilot != nil && pilot == t.answer && pilot.origin == t.reply.origin &&
		pilot.epoch == t.reply.epoch && pilot.published && pilot.reliableASR
}

// A reliable new request supersedes the entire prior proposal. Clarification
// answers stay bound to their question even when they name a command.
func (t *savedProgramTurn) replace(pilot *pilotTurn) bool {
	if t.reply == nil || t.clarifying() || !pilot.reliableASR || !startsSpokenProgram(pilot.text) {
		return false
	}
	*t = savedProgramTurn{offer: savedProgramOffer{replaced: true}}
	return true
}

func (t *savedProgramTurn) decision(pilot *pilotTurn) savedProgramDecision {
	command, _ := t.reply.selection.definition["id"].(string)
	return classifySavedProgramReply(pilot.text, pilot.reliableASR, command)
}

func (t *savedProgramTurn) propose(p *savedProgramProposal) bool {
	if p == nil || t.pending() || (len(t.offer.choices) == 0 && len(t.offer.refresh) == 0) {
		return false
	}
	t.proposal = p
	return true
}

func (t *savedProgramTurn) pending() bool {
	return t.proposal != nil
}

// Keep the exact offer for grounding after the service finishes the generation.
func (t *savedProgramTurn) takeProposal() (*savedProgramProposal, savedProgramOffer) {
	p, offer := t.proposal, t.offer
	t.proposal, t.offer = nil, savedProgramOffer{}
	return p, offer
}

func (t *savedProgramTurn) beginReadBack(r *savedProgramRequest) {
	if r != nil {
		r.armed = false
	}
	t.readBack = r
}

func (t *savedProgramTurn) readingBack() bool {
	return t.readBack != nil
}

// Only an exact delivery of the current prompt may arm a future reply.
func (t *savedProgramTurn) verifyReadBack(current *savedProgramRequest, delivery *deliveryState, text string) bool {
	if t.readBack == nil || t.readBack != current {
		return true
	}
	if delivery == nil || text != t.readBack.readBack {
		return false
	}
	delivery.programReadBack = current
	return true
}
