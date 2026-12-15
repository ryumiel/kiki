package voice

import (
	"log"
	"slices"
)

func (s *voiceService) ensureGeneralInstructions() bool {
	if s.guidance != nil {
		return s.guidance.activity == "" && s.guidance.valid()
	}
	if paused := s.pausedGeneral; paused != nil {
		if !paused.valid() {
			s.restartConversation()
			return false
		}
		s.guidance, s.pausedGeneral = paused, nil
		return true
	}
	if s.generalAdmitted || s.memory == nil {
		s.generalAdmitted = true
		return true
	}
	set, err := s.memory.loadInstructions(s.ctx, "", s.memory.GeneralInstructions)
	if err != nil {
		log.Printf("cannot start General: %v", err)
		return false
	}
	s.generalAdmitted = true
	s.guidance = set
	return true
}

func (s *voiceService) sameInstructions(refs []instructionRef) bool {
	return sameInstructionRefs(s.guidance, refs)
}

func sameInstructionRefs(set *instructionSet, refs []instructionRef) bool {
	var current []instructionRef
	if set != nil {
		current = set.refs
	}
	var unique []instructionRef
	for _, ref := range refs {
		if !slices.Contains(unique, ref) {
			unique = append(unique, ref)
		}
	}
	return slices.Equal(current, unique)
}

func (s *voiceService) replaceInstructions(next *instructionSet) {
	if old := s.guidance; old != nil && old != next {
		if old.activity == "" {
			// Fence old writes but retain this conversation's exact pins on return.
			s.pausedGeneral = &instructionSet{refs: old.refs, pins: old.pins, text: old.text}
		}
		old.retire()
		s.clearInstructionSession()
		if op := s.operation; op != nil && old.activity == "" {
			// Keep the ordinary document fences for items still in provider history.
			// Do not mutate the scope already held by queued General writes.
			if prior := op.generalMemory; prior != nil && prior.guidance == old {
				retained := &memoryScope{registry: prior.registry}
				retained.documents.Store(prior.documents.Load())
				retained.references.Store(prior.references.Load())
				retained.targets.Store(prior.targets.Load())
				retained.expired.Store(prior.expired.Load())
				op.generalMemory = retained
			}
			if op.memoryContext != nil && op.memoryContext.guidance == old {
				op.memoryContext = op.generalMemory
			}
		}
	}
	s.guidance = next
}

// Serialize the reset behind already claimed writes and before the next turn.
func (s *voiceService) clearInstructionSession() {
	op := s.operation
	if op == nil {
		return
	}
	if p, ok := op.provider.(*realtimeProvider); ok && p.grok {
		select {
		case op.writes <- providerAction{providerActionID: providerActionID{kind: providerClearInstructions}}:
		default:
			// A saturated lane cannot guarantee removal of session instructions.
			p.close()
		}
	}
}

// current() fences old deliveries before watchMemory can load the replacement.
// Only the refreshed registry can tell whether the selected grant changed.
func (s *voiceService) rejectInstructionWrite() {
	if s.memory != nil && !s.memory.current() && !s.guidance.retired.Load() {
		s.expireMemoryActivity()
		if s.input != nil {
			s.retireInput(s.input.origin, true)
		}
		if s.generation != nil {
			s.finishGeneration()
		}
		return
	}
	s.withdrawInstructions()
}

func (s *voiceService) withdrawInstructions() {
	set := s.guidance
	if set == nil {
		return
	}
	log.Printf("ending Activity %q: required instruction unavailable", set.activity)
	if set.activity == "" {
		s.restartConversation()
	} else if s.activities.selection.id == set.activity {
		s.replaceInstructions(nil)
		s.applyActivity(nil, object{"op": "end", "activity": set.activity})
	}
}

func (s *voiceService) installMemoryRegistry(next *memoryRegistry) {
	s.memory = next
	if s.memoryScope != nil && s.memoryScope.guidance != nil {
		s.expireMemoryActivity()
	}
	s.refreshInstructions()
	s.memoryScope = nil
	if s.operation != nil && !s.operation.memoryContext.valid() {
		s.lose()
	}
}

func (s *voiceService) refreshInstructions() {
	// A failed publication for another relay must not skip an active withdrawal.
	if paused := s.pausedGeneral; paused != nil {
		if next := s.rebindInstructions(paused); next != nil {
			s.pausedGeneral = next
		} else {
			paused.retire()
		}
	}
	if s.guidance != nil {
		if next := s.rebindInstructions(s.guidance); next != nil {
			s.guidance = next
		} else {
			s.withdrawInstructions()
		}
	}
	for peer := range s.peers {
		if relay := peer.coreRelay; peer.corePublicationReady() {
			if err := s.memory.designateFor(peer.designationOwner(), relay.definition.id, relay.definition.refs); err != nil {
				s.memory.retired.Store(true)
				return
			}
		}
	}
}

// Rebind only to the same checkout and grant, retaining in-scope commits.
func (s *voiceService) rebindInstructions(old *instructionSet) *instructionSet {
	if old.retired.Load() || old.activity == "" && !sameInstructionRefs(old, s.memory.GeneralInstructions) {
		return nil
	}
	next := &instructionSet{activity: old.activity, refs: old.refs, text: old.text, pins: memorySnapshot{}}
	for _, ref := range old.refs {
		src, _ := s.memory.instructionSource(old.activity, ref)
		if src == nil || !src.AllowInstructions {
			return nil
		}
		for prev, pin := range old.pins {
			if prev.ID == src.ID && prev.baseline == src.baseline {
				pin.source = src
				next.pins[src] = pin
			}
		}
	}
	if len(next.pins) != len(old.pins) || !next.valid() {
		return nil
	}
	return next
}
