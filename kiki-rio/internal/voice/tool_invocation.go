package voice

import "github.com/ryumiel/kiki/kiki-rio/internal/runloop"

const maxOwnedReadProposals = runloop.MaxOwnedReadProposals

type toolInvocations = runloop.Tools

// The event loop owns the admission independently of provider generations.
// A queued writer retains only its original runloop request.
type voiceRequest struct {
	exercise      *trainingMaterials
	activityReply *activityReply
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
		if r := s.programRequest; r != nil && r.owner == old {
			s.programRequest = nil
		}
		old.Cancel()
		if reply := old.activityReply; reply != nil {
			reply.settle(false)
		}
	}
}

// Detached work must retain its own admission, even after the provider turn ends.
func (s *voiceService) ownsAdmission(r *voiceRequest, p *voiceAttachment) bool {
	return s.ownsInput(r, p) && r.Current(r.Request, s.scopeFor(r.token, p)) &&
		(r.exercise == nil || s.currentExercise(r.exercise))
}

// A claimed commit is acknowledged against its admission. An Activity
// transition retires the lease on the loop. Only a new effect needs to
// match the current Activity revision as well.
func (s *voiceService) ownsInput(r *voiceRequest, p *voiceAttachment) bool {
	return r != nil && r == s.activeRequest && r.operation == s.operation && r.origin == p &&
		p == s.current && (p == nil || r.epoch == p.epoch) && (r.epoch == nil || !r.epoch.revoked.Load()) &&
		r.Live() && r.Conversation() == s.scopeFor(r.token, p).Conversation
}

func (s *voiceService) currentRequest(g *generation) bool {
	r := s.activeRequest
	return g != nil && s.generation == g && s.operation != nil && !g.retired &&
		s.ownsAdmission(r, g.origin) && g.tools.Owner == r.Request && r.epoch == g.epoch
}

func (g *generation) newDispatch() *providerDispatch {
	d := &providerDispatch{}
	d.delivery.Bind(g.tools.Owner)
	return d
}

func (g *generation) rejectPendingReply(p *voiceAttachment, reason string) error {
	reply := *g.reply
	g.reply = nil
	return p.reply(reply, "not_ready", reason)
}

// A canceled, unclaimed dispatch cannot produce a terminal. A completed
// response may still be waiting for transcription or playback on the loop.
func (g *generation) noTerminalOutstanding() bool {
	unsent := g.createDispatch != nil && g.createDispatch.cancel()
	return unsent || g.progress.terminal
}

// The original command remains pending until the first local PCM.
func (s *voiceService) rejectRetiredResponse(g *generation, reason string) {
	g.tools.Owner.Cancel()
	if g.activityOutput != nil && s.operation != nil {
		s.stopActivityPlaybackTimer(s.operation)
	}
	if s.retireResponse(g, true) && g.reply != nil {
		if err := g.rejectPendingReply(g.origin, reason); err != nil {
			s.detach(g.origin)
		}
	}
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
	if r != nil {
		s.programRequest = nil
		if f := s.refresh; f != nil && f.owner == r {
			s.dropSavedRefresh()
		}
		if p := r.origin; p != nil && p == s.current && p.output != 0 && p.delivery != nil && p.delivery.owner == r.Request && p.epoch == r.epoch && s.generation == nil {
			s.withdrawDCSOutput(p)
		}
	}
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
	// Activity audio settles on its own lane even after a claimed write.
	if g.activityOutput != nil || g.noTerminalOutstanding() || pending || g.reply != nil {
		s.rejectRetiredResponse(g, "media_not_ready")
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
