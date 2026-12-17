package voice

import (
	"strings"
	"time"
)

const savedCatalogRefreshFeature = "saved-catalog-refresh/1"

type savedCatalogRefresh struct {
	dispatch providerDispatch
	owner    *voiceRequest
	id       int
	provider *voiceAttachment
	request  *savedProgramRequest
	turn     uint64
	timer    *time.Timer
}

func (s *voiceService) refreshProviders() map[*voiceAttachment]*capabilityPublication {
	providers := make(map[*voiceAttachment]*capabilityPublication)
	for p := range s.peers {
		if p.savedCatalogRefresh && p.programAccess() {
			providers[p] = p.publication
		}
	}
	return providers
}

func (s *voiceService) refreshDestination(r *savedProgramRequest) *voiceAttachment {
	if r.selection.publication != nil {
		return r.selection.publication.peer
	}
	var target, local *voiceAttachment
	total, locals := 0, 0
	for p, pub := range s.refreshProviders() {
		if r.proposal.device != "" && !publicationNamesDevice(pub, r.proposal.device) {
			continue
		}
		total++
		target = p
		if p.capabilityEnrollment.device == r.origin.capabilityEnrollment.device {
			locals++
			local = p
		}
	}
	if r.proposal.device == "" && locals > 0 {
		if locals == 1 {
			return local
		}
		return nil
	}
	if total != 1 {
		return nil
	}
	return target
}

func publicationNamesDevice(pub *capabilityPublication, name string) bool {
	if pub == nil || name == "" {
		return false
	}
	if label, _ := pub.context["device"].(string); strings.EqualFold(label, name) {
		return true
	}
	for _, d := range pub.descriptors {
		if policy, ok := d["saved_program"].(object); ok && strings.EqualFold(policy["device"].(string), name) {
			return true
		}
	}
	return false
}

func (s *voiceService) requestSavedRefresh(r *savedProgramRequest, baseline map[*voiceAttachment]*capabilityPublication) bool {
	if !s.ownsAdmission(s.activeRequest, r.origin) || r.refreshUsed || !r.originCurrent(s) || s.refreshID >= maxID {
		return false
	}
	target := s.refreshDestination(r)
	if target == nil || !target.savedCatalogRefresh || !target.programAccess() {
		return false
	}
	r.refreshUsed = true
	old, ok := baseline[target]
	if r.selection.publication != nil {
		old, ok = r.selection.publication, true
	}
	if !ok {
		return false
	}
	if target.publication != nil && old != target.publication {
		s.resolveRefreshedProgram(r, target)
		return true
	}
	s.dropSavedRefresh()
	s.refreshID++
	f := &savedCatalogRefresh{owner: s.activeRequest, id: s.refreshID, provider: target, request: r, turn: s.nextToken}
	f.dispatch.delivery.Bind(f.owner.Request)
	if target.enqueue(deliveryItem{refresh: f, message: object{"type": "saved_catalog_refresh", "request_id": f.id, "conversation_id": r.conversation}}) != nil {
		return false
	}
	s.refresh = f
	f.timer = time.AfterFunc(capabilityTimeout, func() { s.post(s.ctx, f) })
	return true
}

func (s *voiceService) dropSavedRefresh() {
	if s.refresh != nil {
		s.refresh.dispatch.cancel()
		s.refresh.timer.Stop()
		s.refresh = nil
	}
}

func (s *voiceService) finishSavedRefresh(f *savedCatalogRefresh, current bool) {
	if f == nil || s.refresh != f {
		return
	}
	s.dropSavedRefresh()
	r := f.request
	if !s.ownsAdmission(f.owner, r.origin) || !r.originCurrent(s) || s.nextToken != f.turn || s.generation != nil || s.input != nil {
		return
	}
	if !current || !f.provider.programAccess() {
		s.programFailure(r.origin, r.proposal.command, "unavailable")
		return
	}
	s.resolveRefreshedProgram(r, f.provider)
}

func (s *voiceService) resolveRefreshedProgram(r *savedProgramRequest, target *voiceAttachment) {
	choices := s.savedProgramChoices()
	selected, reason := selectSavedProgram(choices, r.origin, &r.proposal)
	if reason != "" || selected.publication.peer != target || !r.originCurrent(s) {
		s.programFailure(r.origin, r.proposal.command, "unavailable")
		return
	}
	if r.selection.publication != nil {
		s.refreshSavedProgram(r)
		return
	}
	if !exactSpokenProgram(r.requestText, r.proposal, choices, selected) {
		s.programFailure(r.origin, r.proposal.command, "request_not_explicit")
		return
	}
	r.selection, r.catalog = selected, choices
	s.advanceSavedProgram(r, choices, false)
}
