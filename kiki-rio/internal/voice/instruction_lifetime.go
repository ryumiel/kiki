package voice

import (
	"log"
	"slices"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
)

func (s *voiceService) ensureGeneralInstructions() bool {
	if s.guidance != nil {
		return s.guidance.activity == "" && s.guidance.valid()
	}
	if s.generalAdmitted || s.memory == nil {
		s.generalAdmitted = true
		if !s.generalVersion.valid() {
			s.rejectGeneralVersion()
			return false
		}
		s.guidance = s.generalVersion.delivery()
		return true
	}
	set, err := loadInstructions(s.memory, s.ctx, "", s.memory.GeneralInstructions)
	if err != nil {
		log.Printf("cannot start General: %v", err)
		return false
	}
	s.generalAdmitted = true
	s.generalVersion = set
	s.guidance = set.delivery()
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

// The conversation owns an immutable version, including empty admission.
// Each activation gets its own one-way cancellation flag. A completed
// exchange depends on the version, never on the old activation's flag.
func (set *instructionSet) delivery() *instructionSet {
	if set == nil {
		return nil
	}
	return &instructionSet{activity: set.activity, refs: set.refs, pins: set.pins, text: set.text}
}

func (m *memoryScope) generalSnapshot(set *instructionSet) *memoryScope {
	next := &memoryScope{registry: m.registry, guidance: set}
	next.documents.Store(m.documents.Load())
	next.references.Store(m.references.Load())
	next.targets.Store(m.targets.Load())
	next.expired.Store(m.expired.Load())
	return next
}

func (s *voiceService) completedMemory(m *memoryScope) *memoryScope {
	if m != nil && m.activity == "" && m.guidance != nil && m.guidance == s.guidance && m.valid() && s.generalVersion != nil {
		return m.generalSnapshot(s.generalVersion)
	}
	return m
}

func (s *voiceService) replaceInstructions(next *instructionSet) {
	if old := s.guidance; old != nil && old != next {
		if op := s.operation; op != nil && old.activity == "" {
			op.generalMemory = s.completedMemory(op.generalMemory)
			if op.memoryContext != nil && op.memoryContext.guidance == old {
				op.memoryContext = op.generalMemory
			}
		}
		old.retire()
		s.clearInstructionSession()
	}
	s.guidance = next
}

// A delayed write, lookup or provider event belongs to its originating
// admission. Only a current loss can withdraw the selected scope.
func (s *voiceService) settleInstructionTurn(set *instructionSet, turn uint64) bool {
	if set == nil || set.valid() {
		return false
	}
	if set == s.guidance {
		s.rejectInstructionWrite(turn)
		return true
	}
	if g := s.generation; g != nil && g.token == turn {
		s.discardInstructionGeneration(g)
	}
	if in := s.input; in != nil && in.token == turn {
		if in.transition == providerCommit {
			s.rejectUnsentCommit(in)
		} else {
			s.retireInput(in.origin, true)
		}
	}
	return true
}

func (s *voiceService) rejectGeneralVersion() {
	if s.memory == nil || s.memory.IsCurrent() {
		s.transitionConversation(renewConversation)
	}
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

func (g *generation) followsGeneralGrant(before *memoryScope) bool {
	return g != nil && g.announcement && g.memoryContext == before && before != nil && before.guidance != nil && before.activity == ""
}

func (s *voiceService) awaitingInstructionRefresh() bool {
	return s.memory != nil && !s.memory.IsCurrent() && !s.guidance.retired.Load()
}

func (s *voiceService) submittedGeneralNotice() bool {
	g := s.generation
	return s.operation != nil && g.followsGeneralGrant(s.operation.memoryContext) && g.createDispatch.started()
}

// Only the refreshed registry can tell whether the selected grant changed.
func (s *voiceService) rejectInstructionWrite(turn uint64) {
	if s.awaitingInstructionRefresh() {
		s.expireMemoryActivity()
		if s.input != nil {
			s.retireInput(s.input.origin, true)
		}
		if g := s.generation; g != nil {
			s.retainUnsentReminder(g.token)
			// A stale event from another turn cannot cancel a submitted notice.
			// Delivery remains fenced until installation checks the same grant.
			if g.token != turn && s.submittedGeneralNotice() {
				return
			}
			s.discardInstructionGeneration(g)
		}
		return
	}
	s.withdrawInstructions()
}

// Once completion is queued the writer owns its expiry. Until then,
// discarding the generation also removes the only producer of output_done.
func (s *voiceService) discardInstructionGeneration(g *generation) {
	// A rejected automatic response has no output to expire. Its terminal
	// still owns the history cleanup that must precede the next request.
	if g.rejectedCommit && g.retired {
		return
	}
	s.finishGeneration()
	p := s.current
	if p == nil || p != g.origin || p.epoch != g.epoch || g.progress.completionSent {
		return
	}
	if d := p.playingDelivery(); d != nil && d.token == g.token && !d.complete.Load() {
		s.retireMemoryOutput(memoryOutputExpired{p, d})
	}
}

func (s *voiceService) withdrawInstructions() {
	set := s.guidance
	if set == nil {
		return
	}
	log.Printf("ending Activity %q: required instruction unavailable", set.activity)
	if set.activity == "" {
		s.transitionConversation(renewConversation)
	} else if s.activities.selection.ID == set.activity {
		s.replaceInstructions(nil)
		s.applyActivity(nil, object{"op": "end", "activity": set.activity})
	}
}

// Observed denials are final even if exclusion publication failed or
// another registry replaced this one before the owner processed it.
type instructionPolicyObserved struct{ registry *memory.Registry }

func permitsVersion(r *memory.Registry, set *instructionSet) bool {
	if set == nil {
		return true
	}
	if set.retired.Load() || set.activity == "" && !sameInstructionRefs(set, r.GeneralInstructions) {
		return false
	}
	for _, ref := range set.refs {
		// Bind identity and reject Primary aliases exactly as at admission.
		// The observed registry may already have been superseded, so its live
		// read handles cannot be used to infer a withdrawal.
		if !r.PermitsInstruction(set.activity, ref) {
			return false
		}
	}
	return true
}

func (s *voiceService) applyInstructionDenials(r *memory.Registry) {
	if lesson := s.lessonMaterials; lesson != nil && !permitsVersion(r, lesson.guidance.Load()) {
		s.withdrawLesson(lesson, errInstructionPermission)
	}
	if !permitsVersion(r, s.guidance) {
		s.withdrawInstructions()
	}
	if !permitsVersion(r, s.generalVersion) {
		s.transitionConversation(renewConversation)
	}
}

func (s *voiceService) installMemoryRegistry(next *memory.Registry) {
	previous := s.memory
	s.memory = next
	if lesson := s.lessonMaterials; lesson != nil {
		if rebound := s.rebindInstructions(lesson.guidance.Load()); rebound != nil {
			lesson.guidance.rebind(rebound)
		} else if next.IsCurrent() || !permitsVersion(next, lesson.guidance.Load()) {
			s.withdrawLesson(lesson, errInstructionPermission)
		}
	}
	if s.memoryScope != nil && s.memoryScope.guidance != nil {
		s.expireMemoryActivity()
	} else if op := s.operation; op != nil && len(op.memoryItems) > 0 {
		// Retire provider input without cancelling an independent lesson
		// when a registry reload replaces the optional lookup scope.
		op.retireMemoryItems()
	}
	s.refreshInstructions()
	s.memoryScope = nil
	if !next.IsCurrent() {
		return
	}
	s.shared.Redact(func(event sharedEvent) sharedEvent {
		if event.memory != nil && event.memory.registry == previous && event.memory.guidance != nil && event.memory.activity == "" {
			event.memory = s.rebindGeneralMemory(event.memory)
		}
		return event
	})
	if op := s.operation; op != nil {
		before := op.memoryContext
		prior := op.generalMemory
		op.generalMemory = s.rebindGeneralMemory(prior)
		if op.memoryContext == prior {
			op.memoryContext = op.generalMemory
		} else {
			op.memoryContext = s.rebindGeneralMemory(op.memoryContext)
		}
		// Until adoption, only setupFinished knows whether the provider
		// received a restoration. Let it retire stale General items without
		// cancelling an independent Activity for a removed citation.
		if op.setupCtx != nil && s.activities.selection.ID != "" && op.generalMemory != nil &&
			op.generalMemory.guidance != nil && op.memoryContext == op.generalMemory {
			return
		}
		if !op.memoryContext.valid() || !op.generalMemory.valid() {
			s.lose()
			return
		}
		// Independent notices have no user turn. Follow only the same verified
		// General binding. Never retarget a submitted conversational request.
		if g := s.generation; g.followsGeneralGrant(before) && op.memoryContext != before {
			g.memoryContext = op.memoryContext
		}
	}
}

// Copy dependencies only across unchanged bindings. Never update a scope
// already attached to a queued write or bless newly excluded documents.
func (s *voiceService) rebindGeneralMemory(m *memoryScope) *memoryScope {
	if m == nil || m.activity != "" || m.expired.Load() || m.registry == s.memory || (m.guidance == nil && s.guidance == nil && s.generalVersion == nil) {
		return m
	}
	if m.guidance != nil && (m.guidance.retired.Load() || s.generalVersion == nil) {
		return m
	}
	next := m.generalSnapshot(nil)
	if m.guidance != nil {
		next.guidance = s.generalVersion
	}
	next.registry = s.memory
	if refs := m.references.Load(); refs != nil {
		next.references.Store(nil)
		for _, ref := range *refs {
			rebound, ok := s.memory.RebindRead(ref)
			if !ok {
				return m
			}
			next.retainReference(rebound)
		}
	}
	if !next.valid() {
		return m
	}
	return next
}

func (s *voiceService) refreshInstructions() {
	if old := s.generalVersion; old != nil {
		if next := s.rebindInstructions(old); next != nil {
			s.generalVersion = next
		} else {
			s.transitionConversation(renewConversation)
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
			if err := s.memory.DesignateFor(peer.designationOwner(), relay.definition.id, relay.definition.refs); err != nil {
				s.memory.Retire()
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
	next := &instructionSet{activity: old.activity, refs: old.refs, text: old.text, pins: memory.Snapshot{}}
	for _, ref := range old.refs {
		src, _ := s.memory.InstructionSource(old.activity, ref)
		if src == nil || !src.AllowInstructions {
			return nil
		}
		for _, pin := range old.pins {
			if rebound, ok := pin.Rebind(src); ok {
				next.pins[src] = rebound
			}
		}
	}
	if len(next.pins) != len(old.pins) || !next.valid() {
		return nil
	}
	return next
}
