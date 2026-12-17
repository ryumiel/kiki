package voice

import (
	"context"
	"errors"
	"time"
)

// Context snapshots and events share the Core-owned observation. A gap or
// lost stream is an availability change; only a verified snapshot can prove
// a new mission identity.
type dcsContextUpdate struct {
	operation     *voiceOperation
	current       *coreContext
	onlyIfMissing bool
}

var errDCSContextChanged = errors.New("DCS turn context changed")

func (t *dcsTurn) verifyBinding() (*coreContext, error) {
	if t.route == nil {
		return nil, nil
	}
	return t.core.Verify(t.ctx, t.route.readJSON, t.observeContext)
}

type dcsWriterContextChange struct {
	current   *coreContext
	withdrawn bool
}

func (d dcsWriterContextChange) Error() string { return errDCSContextChanged.Error() }

func (s *voiceService) updateDCSContext(op *voiceOperation, current *coreContext) {
	if s.operation != op {
		return
	}
	previous := op.dcsCurrent
	if current != nil {
		if op.dcsRetiredInstances[current.Binding.Instance] {
			return
		}
		if last := op.dcsLast; last != nil && current.Binding.Instance == last.Binding.Instance &&
			(current.Binding.Sequence < last.Binding.Sequence ||
				current.Binding.SameMission(last.Binding) && current.Binding.Revision < last.Binding.Revision) {
			return
		}
		if current.Lifecycle.Status != "unknown" {
			confirmed := op.dcsConfirmed
			if confirmed == nil && op.dcsLast != nil && op.dcsLast.Lifecycle.Status != "unknown" {
				confirmed = op.dcsLast
			}
			if confirmed != nil && !confirmed.Binding.SameMission(current.Binding) {
				op.changeMission()
			} else if confirmed != nil && current.Binding.Revision != confirmed.Binding.Revision {
				op.dcsMissionVersion++
			}
			op.dcsConfirmed = current
		}
		if op.dcsLast != nil && op.dcsLast.Binding.Instance != current.Binding.Instance {
			if op.dcsRetiredInstances == nil {
				op.dcsRetiredInstances = make(map[string]bool)
			}
			op.dcsRetiredInstances[op.dcsLast.Binding.Instance] = true
		}
		op.dcsLast = current
		if op.dcsFenced != nil {
			if op.dcsFenced.Matches(current.Binding) {
				return
			}
			op.dcsFenced = nil
		}
	}
	op.dcsCurrent = current
	if current != nil && current.Usable() {
		for _, id := range current.MissionTimerCompletions {
			s.onTimerExpired(timerExpired{operation: op, timerID: id, kind: "mission", instance: current.Binding.Instance})
		}
	}
	if op.application != nil {
		op.application.ObserveSnapshot(current)
	}
	if p := s.current; p != nil && previous != nil && previous.Usable() {
		if current == nil || !current.Usable() || !previous.Binding.Matches(current.Binding) || s.dcsObservationWithdrawn(p, *current) {
			if in := s.input; in != nil && in.origin == p && in.dcs != nil {
				in.dcs.dispatch.cancel()
				in.dcs.withdrawBaseline()
			}
			if g := s.generation; g != nil && g.origin == p && g.dcs != nil {
				g.dcs.dispatch.cancel()
				g.dcs.withdrawBaseline()
			}
			observation := current
			if observation == nil {
				observation = &coreContext{}
			}
			if s.dcsObservationWithdrawn(p, *observation) {
				s.withdrawDCSOutput(p)
			}
		}
	}
	s.publishDCSHealth()
}

func (op *voiceOperation) changeMission() {
	op.dcsMissionVersion++
	op.dcsMissionEpoch++
	if op.application != nil {
		op.application.ResetMission()
	}
}

func (s *voiceService) dcsObservationWithdrawn(p *voiceAttachment, current coreContext) bool {
	if g := s.generation; g != nil && g.dcs != nil && g.origin == p && g.epoch == p.epoch {
		if observation := g.dcs.currentObservation(); observation != nil && !observation.Matches(current) {
			return true
		}
	}
	if d := p.delivery; d != nil && d.dcsHistory != nil &&
		d.dcsHistory.owner == (dcsOutputOwner{operation: s.operation, peer: p, epoch: p.epoch}) {
		if observation := d.dcsHistory.observation; observation != nil && !observation.Matches(current) {
			return true
		}
	}
	if s.operation != nil {
		if correction := s.operation.interrupt.current; correction != nil && correction.origin == p && correction.delivery != nil && !correction.consumed {
			if g := s.generation; g != nil && g.dcs != nil && g.origin == p && g.epoch == correction.epoch && g.token == correction.delivery.token {
				if observation := g.dcs.currentObservation(); observation != nil && !observation.Matches(current) {
					return true
				}
			}
			history := correction.delivery.dcsHistory
			if history == nil && correction.dcsRetirement != nil {
				history = correction.dcsRetirement.history
			}
			if history != nil && history.owner == (dcsOutputOwner{operation: s.operation, peer: p, epoch: correction.epoch}) &&
				history.observation != nil && !history.observation.Matches(current) {
				return true
			}
		}
	}
	return false
}

func (s *voiceService) retireDCSWriterTurn(event dcsWriterWithdrawal) {
	op := event.operation
	if s.operation != op {
		return
	}
	input := s.input != nil && s.input.token == event.turn && s.input.dcs != nil && s.input.dcs.ctx.Err() == nil
	generation := s.generation != nil && s.generation.token == event.turn && !s.generation.retired
	if !input && !generation {
		return
	}
	if event.current != nil {
		s.updateDCSContext(op, event.current)
		return
	}
	if event.withdrawn {
		if generation && s.current != nil && s.current == s.generation.origin {
			s.withdrawDCSOutput(s.current)
		}
		return
	}
	if event.rejected != nil {
		s.fenceDCSBinding(op, *event.rejected)
		if s.generation != nil && !s.generation.retired && s.generation.token == event.turn && s.current == s.generation.origin {
			s.withdrawDCSOutput(s.current)
		}
	}
}

func (s *voiceService) fenceDCSBinding(op *voiceOperation, rejected coreBinding) {
	observed := op.dcsCurrent
	if observed == nil {
		// Transport gaps withdraw authority but retain the last verified
		// identity. A rejection for that exact identity survives resync.
		observed = op.dcsLast
	}
	if observed == nil || !rejected.Matches(observed.Binding) ||
		op.dcsFenced != nil && rejected.Matches(*op.dcsFenced) {
		return
	}
	op.dcsFenced = &rejected
	s.updateDCSContext(op, nil)
	if s.operation != op {
		return
	}

	// An early rejection retires the old authority before the stream sees
	// it. Request a fresh snapshot for later explicit input.
	s.launch(func() {
		ctx, cancel := context.WithTimeout(op.ctx, time.Second)
		defer cancel()
		if current, err := s.config.dcs.readContext(ctx); err == nil && current.Valid() {
			s.post(op.ctx, dcsContextUpdate{operation: op, current: &current, onlyIfMissing: true})
		}
	})
}

type dcsHealthUpdate struct{ operation *voiceOperation }

func (s *voiceService) dcsHealth() string {
	if s.current == nil || s.operation == nil || s.config.dcs == nil ||
		s.operation.dcsCurrent == nil || !s.operation.dcsCurrent.Usable() {
		return "unavailable"
	}
	return coreStatus(s.config.dcs)
}

func (s *voiceService) publishDCSHealth() {
	if p := s.current; p != nil && p.hello && p.reportedCore != s.dcsHealth() {
		if err := p.status("core_health_changed"); err != nil {
			s.detach(p)
		}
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
	if s.operation != op || g.dcs.actionAuthorityRevoked() || g.tools.Owner != nil && g.tools.Owner.Conversation() != "" && g.tools.Owner.Conversation() != s.shared.ID() {
		return
	}
	nativeRecords := g.dcs.catalog != nil && g.dcs.catalog.moduleOwnsNotes && published != nil
	if g.dcs.missionEpoch == op.dcsMissionEpoch && !nativeRecords && op.application != nil && g.applicationCall != nil && op.application.AcceptsToolResult(g.applicationCall) {
		op.application.ApplyToolResult(g.applicationCall, event.result)
	}

	if event.result["reason"] == "context_changed" {
		// A sent action can settle after its speech was retired. Its
		// rejection still fences that exact authority, never a newer one.
		if baseline := g.dcs.baselineSnapshot(); baseline != nil {
			s.fenceDCSBinding(op, baseline.Binding)
		}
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
