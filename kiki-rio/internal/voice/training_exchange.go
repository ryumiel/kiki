package voice

import (
	"context"

	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

func (s *voiceService) trainingActive() bool { return s.currentExercise(s.lessonMaterials) }

func (s *voiceService) routeTraining(g *generation, final string) {
	if !s.liveTraining(g) || g.localMemory != nil || s.activeRequest.activityReply != nil {
		return
	}
	l := s.lessonMaterials
	r := &activityReply{ctx: l.ctx, guidance: &l.guidance, generation: g, request: s.activeRequest}
	s.activeRequest.exercise = l
	s.activeRequest.activityReply = r
	if l.session == nil || !l.exercise.Admit(g.token, boundedActivityTranscript(final)) {
		s.failActivityReply(r)
		return
	}
	s.dispatchTraining(l, r, final)
}

// The transcript has already consumed its exercise token. Resume only the
// original admission and verify the pinned files again after each rebind.
func (s *voiceService) dispatchTraining(l *trainingMaterials, r *activityReply, final string) {
	g := r.generation
	if !s.currentExercise(l) || !s.liveTraining(g) || s.activeRequest != r.request ||
		r.request.activityReply != r || !r.admitted() || g.localMemory != nil {
		return
	}
	in, err := l.input()
	if err != nil {
		if err == errInstructionPermission && l.guidance.Load().pending() {
			l.guidance.held = append(l.guidance.held, func() { s.dispatchTraining(l, r, final) })
			return
		}
		if err == errInstructionRead {
			s.withdrawLesson(l, err)
		}
		if s.currentRequest(g) {
			s.failActivityReply(r)
		}
		return
	}
	x := newActivityMemory(s, r)
	g.localMemory = x
	x.request = final
	x.resume = func() { s.speakTrainingLine(r, trainingLine{"instructor", x.announcement}) }
	def := trainingDefinition(g)
	r.continueModel = func(result object) { s.acceptTrainingDecision(x, result, def) }
	s.activityModelRequest(r, activityPrompt{decide: func(ctx context.Context) (*primaryDecision, error) {
		return l.session.decide(ctx, in, def, final)
	}})
}

func (s *voiceService) acceptTrainingDecision(x *activityMemory, result object, def interaction.Definition) {
	r := x.reply
	g := r.generation
	if !s.liveTraining(g) || len(result) != 2 || r.decision == nil || !r.decision.history.valid() {
		s.failActivityReply(r)
		return
	}
	if role, ok := result["speaker_role"].(string); ok {
		r.memory = r.decision.history
		text, _ := result["line"].(string)
		s.speakTrainingLine(r, trainingLine{role, text})
		return
	}
	call, ok := x.proposal(result, def)
	m := g.memory
	if !ok || call == nil || !call.Matches(s.operation.state.id, g.token, g.response) ||
		m.calls != 0 || !m.scope.valid() || !m.canCall(call.Name) ||
		!g.tools.Available() || g.tools.Count() != 0 || m.ctx != nil && m.ctx.Err() != nil {
		s.failActivityReply(r)
		return
	}
	// The proposal used the Primary conversation. Keep its access checks
	// through Memory work, isolated continuation and queued speech.
	m.scope.retainAccess(r.decision.history)
	r.memory = m.scope
	s.onProvider(providerFact{kind: factRioConversationTool, token: g.token, response: g.response, part: g.progress.part, memoryCall: true, tool: call})
}
