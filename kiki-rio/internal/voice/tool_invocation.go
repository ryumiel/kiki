package voice

import "github.com/ryumiel/kiki/kiki-rio/internal/runloop"

const maxOwnedReadProposals = runloop.MaxOwnedReadProposals

type toolInvocations = runloop.Request

func (s *voiceService) startRequest(g *generation) { g.tools = runloop.Start(s.requestScope(g)) }

func (s *voiceService) requestScope(g *generation) runloop.Scope {
	scope := runloop.Scope{Generation: g.token}
	if s.operation != nil {
		scope.Operation = s.operation.state.id
	}
	if g.origin != nil && g.origin.attachment != nil && g.origin.shared {
		scope.Conversation = s.shared.ID()
		scope.Activity = s.activities.selection.Revision
	}
	return scope
}

func (s *voiceService) currentRequest(g *generation) bool {
	return s.generation != nil && s.operation != nil && !g.retired &&
		g.tools.Current(&s.generation.tools, s.requestScope(g)) &&
		s.current == g.origin && (g.origin == nil || g.origin.epoch == g.epoch) &&
		(g.epoch == nil || !g.epoch.revoked.Load())
}

func (g *generation) rejectPendingReply(p *voiceAttachment) error {
	reply := *g.reply
	g.reply = nil
	return p.reply(reply, "not_ready", "media_not_ready")
}

func (s *voiceService) requestScopeChanged() {
	// A commit awaiting acknowledgement has no generation yet. Cancel
	// unclaimed input and consume a claimed receipt through the existing
	// superseded-input path, without admitting a new proposal.
	if in := s.input; in != nil && in.transition == providerCommit && in.origin.shared {
		s.retireInput(in.origin, true)
	}
	if g := s.generation; g != nil && g.tools.ScopeChanged(s.requestScope(g)) {
		// The transition publishes the original outcome and the new state.
		// An unsolicited completion here would overtake those events.
		if s.retireResponse(g, true) && g.reply != nil {
			if err := g.rejectPendingReply(g.origin); err != nil {
				s.detach(g.origin)
			}
		}
	}
}
