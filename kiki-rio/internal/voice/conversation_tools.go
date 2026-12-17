package voice

import (
	"encoding/json"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/conditions"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

// A paired speaker need not have a routing device. Keep any existing
// device lifetime as a revocation fence. Each primitive checks its own grants.
func (p *voiceAttachment) baseSpeakerActive() bool {
	if pairingRevoked(p.conn) {
		return false
	}
	if p.capabilityEnrollment.revoked != nil {
		return p.capabilityEnrollment.active()
	}
	_, paired := p.conn.(protectedAttachment)
	return paired
}

func (s *voiceService) dispatchRioConversationTool(g *generation, call *calls.Call) {
	var args object
	result := object{"result": "invalid"}
	p, op := g.origin, s.operation
	if op == nil || s.generation != g || g.retired || s.current != p || p.epoch != g.epoch ||
		g.epoch.revoked.Load() || op.ctx.Err() != nil || pairingRevoked(p.conn) {
		return
	}
	arguments := []byte(call.Arguments)
	applicationTool := op.application != nil && op.application.OwnsLocalTool(call.Name)
	if g.base != nil {
		// The registered clock can follow a save. Consume the original
		// primitive offer before any effect or asynchronous read.
		if g.baseCallHandled {
			return
		}
		g.baseCallHandled = true
		if p.baseSpeakerActive() && g.base.author.active() && g.base.definition.LocalProposals[call.Name] == interaction.ConversationProposal &&
			uniqueVoiceFields(arguments) && json.Unmarshal(arguments, &args) == nil && args != nil {
			if reply := s.runBasePrimitive(g, call, args); reply != nil {
				result = reply
			} else {
				return // The device supplies the clock result asynchronously.
			}
		}
	} else if (applicationTool || isRealTimerTool(call.Name) || p.activityAccess() && p.capabilityEnrollment.active()) && uniqueVoiceFields(arguments) &&
		json.Unmarshal(arguments, &args) == nil && args != nil {
		switch {
		case isRealTimerTool(call.Name):
			result = s.handleRealTimer(op, call.Name, args)
		case p.shared && conditions.IsTool(call.Name):
			result = s.callCondition(g, call.Name, args)
		case applicationTool:
			if op.ctx.Err() == nil {
				result = op.application.LocalTool(call.Name, args)
			} else {
				result = object{"result": "unavailable"}
			}
		case call.Name == "get_kiki_status":
			if len(args) == 0 {
				result = object{"result": "ok", "rio_connected": true, "voice_ready": p.ready,
					"voice_active": op != nil, "activity": s.activitySnapshot()["selection"]}
			}
		case call.Name == "list_rio_activities":
			if len(args) == 0 {
				result = object{"result": "ok", "activities": s.activitySnapshot()}
			}
		case call.Name == "start_rio_activity" || call.Name == "end_rio_activity":
			result = s.runConversationActivity(g, args, call.Name == "start_rio_activity")
		}
	}
	if s.operation != op || s.generation != g || g.retired || s.current != p || p.epoch != g.epoch {
		return
	}
	if s.finishQuietConversationTool(g, call, result) {
		return
	}
	s.replyRioConversationTool(g, call, result)
}

// Receipts can outlive the generation. Pin their authorization before
// finishGeneration removes the owner's turn.
func (g *generation) receiptDispatch() *providerDispatch {
	d := &providerDispatch{inherited: g.memoryContext}
	d.delivery.Bind(g.tools.Owner)
	if g.memory != nil && g.memory.scope != nil {
		d.origin = g.memory.scope.guidance
	}
	if g.dcs != nil && g.dcs.guidance != nil {
		d.origin = g.dcs.guidance
	}
	return d
}

type receiptWritten struct {
	op       *voiceOperation
	dispatch *providerDispatch
}

// A reminder can become ready on the loop step that finishes the tool.
// Give the ordered writer a chance to deliver its receipt before admitting
// independent speech. Pilot input and explicit retirement still take priority.
func (op *voiceOperation) receiptFor(g *generation) *providerDispatch {
	op.pendingReceipt = g.receiptDispatch()
	return op.pendingReceipt
}

func (op *voiceOperation) awaitingReceipt() bool {
	d := op.pendingReceipt
	return d != nil && !d.started() && d.delivery.Eligible()
}

func (s *voiceService) finishQuietConversationTool(g *generation, call *calls.Call, result object) bool {
	if result["quiet"] == true && (result["result"] == "ok" || result["result"] == "pending") {
		p, op := g.origin, s.operation
		op.writes <- providerAction{
			providerActionID: providerActionID{kind: providerProgramReceipt, turn: g.token},
			dispatch:         op.receiptFor(g),
			rioResult:        &realtimeToolReply{callID: call.Native().Call, output: result},
		}
		s.finishGeneration()
		if p.status("response_completed") != nil {
			s.detach(p)
		}
		return true
	}
	return false
}

func (s *voiceService) replyRioConversationTool(g *generation, call *calls.Call, result object) {
	op := s.operation
	g.response = ""
	g.createDispatch = g.newDispatch()
	reply := providerAction{
		providerActionID: providerActionID{kind: providerCreate, turn: g.token},
		dispatch:         g.createDispatch,
		rioResult:        &realtimeToolReply{callID: call.Native().Call, output: result},
	}
	reply.saveSequence = g.memory.completedChange()
	// After End DCS the follow-up uses the normal General instructions.
	if g.base != nil || s.activities.selection.HasCore() {
		reply.route = g.dcs.providerRoute()
	}
	op.writes <- reply
}
