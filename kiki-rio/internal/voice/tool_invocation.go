package voice

import "github.com/ryumiel/kiki/kiki-rio/internal/runloop"

const maxOwnedReadProposals = runloop.MaxOwnedReadProposals

type toolInvocations = runloop.Tools

// The event loop owns the admission independently of provider generations.
// A queued writer retains only its original runloop request.
type voiceRequest struct {
	*runloop.Request
	operation *voiceOperation
	origin    *voiceAttachment
	epoch     *deliveryEpoch
	token     uint64
}

func (s *voiceService) scopeFor(token uint64, p *voiceAttachment) runloop.Scope {
	scope := runloop.Scope{Admission: token}
	if s.operation != nil {
		scope.Operation = s.operation.state.id
	}
	if p != nil && p.attachment != nil && p.shared {
		scope.Conversation = s.shared.ID()
		scope.Activity = s.activities.selection.Revision
	}
	return scope
}

func (s *voiceService) requestScope(g *generation) runloop.Scope {
	if r := s.activeRequest; r != nil && g.tools.Owner == r.Request {
		return s.scopeFor(r.token, g.origin)
	}
	return s.scopeFor(g.token, g.origin)
}

func (s *voiceService) admitRequest(token uint64, p *voiceAttachment) *voiceRequest {
	s.cancelRequest()
	r := &voiceRequest{Request: runloop.Start(s.scopeFor(token, p)), operation: s.operation, origin: p, token: token}
	if p != nil {
		r.epoch = p.epoch
	}
	s.activeRequest = r
	return r
}

func (s *voiceService) cancelRequest() {
	if old := s.activeRequest; old != nil {
		s.activeRequest = nil
		old.Cancel()
	}
}

func (s *voiceService) currentRequest(g *generation) bool {
	r := s.activeRequest
	return g != nil && r != nil && r.operation == s.operation && s.generation == g && s.operation != nil && !g.retired &&
		g.tools.Owner.Current(r.Request, s.requestScope(g)) &&
		s.current == g.origin && r.origin == g.origin && r.epoch == g.epoch && (g.origin == nil || g.origin.epoch == g.epoch) &&
		(g.epoch == nil || !g.epoch.revoked.Load())
}

func (g *generation) newDispatch() *providerDispatch {
	d := &providerDispatch{}
	d.delivery.Bind(g.tools.Owner)
	return d
}

func (g *generation) rejectPendingReply(p *voiceAttachment) error {
	reply := *g.reply
	g.reply = nil
	return p.reply(reply, "not_ready", "media_not_ready")
}

func (s *voiceService) requestScopeChanged() {
	r := s.activeRequest
	if r != nil && r.Current(r.Request, s.scopeFor(r.token, r.origin)) {
		return
	}
	if r != nil && s.selectingRequest == r && r.Conversation() == s.shared.ID() {
		// Only a synchronous selection may report the transition it performed.
		return
	}
	s.cancelRequest()
	if in := s.input; in != nil && in.origin != nil && in.origin.attachment != nil && in.origin.shared && in.transition != providerClear {
		if in.transition == 0 {
			s.abortCapture(in)
		}
		s.retireInput(in.origin, true)
	}
	g := s.generation
	if g == nil || g.retired || g.tools.Owner == nil {
		return
	}
	if g.memoryContext != nil && g.memoryContext.guidance != nil && !g.memoryContext.guidance.valid() {
		s.discardInstructionGeneration(g)
		return
	}
	pending := g.tools.ScopeChanged(s.requestScope(g))
	if pending || g.reply != nil || g.createDispatch != nil && g.createDispatch.cancel() {
		if s.retireResponse(g, true) && g.reply != nil {
			if err := g.rejectPendingReply(g.origin); err != nil {
				s.detach(g.origin)
			}
		}
		return
	}
	// A claimed response can still arrive. Drain its provider identity while
	// preventing playback, new history and follow-ups on the replacement.
	if g.origin.output != 0 && g.origin.delivery != nil && g.origin.delivery.token == g.token {
		s.withdrawDCSOutput(g.origin)
		return
	}
	g.retire()
	s.cancelRetiredGeneration(g)
}
