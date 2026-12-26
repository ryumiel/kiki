package voice

import "errors"

var errDCSContextChanged = errors.New("DCS turn context changed")

type dcsWriterContextChange struct {
	withdrawn bool
}

func (d dcsWriterContextChange) Error() string { return errDCSContextChanged.Error() }

func (op *voiceOperation) changeMission() {
	op.dcsMissionVersion++
	op.dcsMissionEpoch++
	if op.application != nil {
		op.application.ResetMission()
	}
}

func (s *voiceService) retireDCSWriterTurn(event dcsWriterWithdrawal) {
	g := s.generation
	if event.withdrawn && s.operation == event.operation && g != nil && g.token == event.turn && !g.retired && s.current != nil && s.current == g.origin {
		s.withdrawDCSOutput(s.current)
	}
}

func (s *voiceService) onDCSToolResult(event dcsToolResult) {
	g := event.generation
	if !g.tools.Settle(event.call) {
		return
	}
	s.applyDCSToolResult(event)
}

// The generation has claimed this exact result before any domain or provider effects.
func (s *voiceService) applyDCSToolResult(event dcsToolResult) {
	s.settleDCSOutcome(event)
	g, op := event.generation, event.operation
	defer op.finishApplicationTool(g.applicationCall)
	published := g.dcs.published(event.call.Name)
	if s.operation != op || op.ctx != nil && op.ctx.Err() != nil || g.tools.Owner != nil && g.tools.Owner.Conversation() != "" && g.tools.Owner.Conversation() != s.shared.ID() {
		return
	}
	nativeRecords := g.dcs.catalog != nil && g.dcs.catalog.moduleOwnsNotes && published != nil
	if g.dcs.missionEpoch == op.dcsMissionEpoch && !nativeRecords && op.application != nil && g.applicationCall != nil && op.application.AcceptsToolResult(g.applicationCall) {
		op.application.ApplyToolResult(g.applicationCall, event.result)
	}

	if event.result["reason"] == "context_changed" {
		if s.currentRequest(g) {
			s.withdrawDCSOutput(g.origin)
		}
		return
	}
	if s.currentRequest(g) && g.origin.ready {
		if nativeRecords && g.activityCore != nil && published != nil {
			id, _ := published.descriptor["id"].(string)
			_, module := g.activityCore.moduleTools[id]
			if data, ok := event.result["data"].(object); module && ok && s.finishQuietConversationTool(g, event.call, data) {
				return
			}
		}
		if entry := published; entry != nil && g.dcs.isTurnLocalRead(event.call) && event.result["data"] != nil {
			if entry.device != nil {
				g.coreRelaySpeech = coreRelayReadSpeech{device: entry.device}
			} else {
				g.coreRelaySpeech = coreRelayReadSpeech{relay: g.activityCore, publication: g.activityPublication}
			}
			if provider, ok := op.provider.(*realtimeProvider); ok {
				provider.relayReadHistoryPending.Store(true)
			}
		}
		var admitClock func(func() bool) bool
		if published != nil && published.device == nil && published.descriptor["id"] == clockQuery && g.activityCore != nil && event.result["data"] != nil {
			admitClock = g.activityCore.clockResultGate(supervisedVoiceOwner(op.origin.conn))
		}
		op.writes <- providerAction{
			admitClockResult: admitClock,
			providerActionID: providerActionID{kind: providerCreate, turn: g.token},
			dispatch:         g.createDispatch, route: g.dcs.providerRoute(), tool: event.call, toolResult: event.result,
			dcsResultSequence: g.tools.Count(), saveSequence: g.memory.completedChange(),
		}
	}
}
