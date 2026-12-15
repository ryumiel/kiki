package voice

import (
	"log"
	"slices"
)

func (s *voiceService) ensureGeneralInstructions() bool {
	if s.guidance != nil {
		return s.guidance.activity == "" && s.guidance.valid()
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
	var current []instructionRef
	if s.guidance != nil {
		current = s.guidance.refs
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
		old.retire()
		s.guidance = nil
		// DCS selection changes expire their own memory and relay deliveries.
		// The voice operation also owns independent elapsed timers.
		if old.activity == "" {
			s.generalAdmitted = false
			s.retireActivityVoice()
		}
	}
	s.guidance = next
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

// A registry reload may change an unrelated source. Rebind only to the
// same checkout and grant, retaining the exact in-scope commits.
func (s *voiceService) refreshInstructions() {
	for peer := range s.peers {
		if relay := peer.coreRelay; peer.corePublicationReady() {
			if err := s.memory.designateFor("relay:"+relay.binding.logicalID, relay.definition.id, relay.definition.refs); err != nil {
				s.memory.retired.Store(true)
				return
			}
		}
	}
	old := s.guidance
	if old == nil {
		return
	}
	if old.retired.Load() {
		s.withdrawInstructions()
		return
	}
	if old.activity == "" && !s.sameInstructions(s.memory.GeneralInstructions) {
		s.withdrawInstructions()
		return
	}
	next := &instructionSet{activity: old.activity, refs: old.refs, text: old.text, pins: memorySnapshot{}}
	for _, ref := range old.refs {
		src, _ := s.memory.instructionSource(old.activity, ref)
		if src == nil || !src.AllowInstructions {
			s.withdrawInstructions()
			return
		}
		for prev, pin := range old.pins {
			if prev.ID == src.ID && prev.baseline == src.baseline {
				pin.source = src
				next.pins[src] = pin
			}
		}
	}
	if len(next.pins) != len(old.pins) || !next.valid() {
		s.withdrawInstructions()
		return
	}
	s.guidance = next
}
