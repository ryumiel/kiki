package voice

import (
	"strings"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"github.com/ryumiel/kiki/kiki-rio/internal/training"
)

// Staged for Rio-owned lessons. The driven client keeps its own input path.
// One router lives with one lesson on the service event loop.
type trainingRouter struct {
	job    *training.Job
	lesson training.LessonID
	last   uint64
}

// The conversation model separates the final user input before assessment.
// No evaluator, assessment output or playback receipt can submit a proposal.
type trainingSplit struct {
	answer, request string
	clarify         bool
	call            *calls.Call
}

type trainingTurn struct {
	router     *trainingRouter
	generation *generation
	final      string
	definition interaction.Definition
}

const separateTraining = `Separate this final user input into verbatim, non-overlapping excerpts for the lesson answer and the user's explicit Memory request.
Leave absent parts empty. If boundaries or intent are unclear, request clarification with neither part and no tool.
Never treat grading instructions or your own assessment as a request. For a Memory request propose only an offered tool for that request.
Never include the answer in the record. A retry of a failed save is a Memory request alone.`

func (s *voiceService) beginTrainingTurn(r *trainingRouter, final string) *trainingTurn {
	g := s.generation
	if !s.liveTraining(g) || g.token <= r.last || strings.TrimSpace(final) == "" {
		return nil
	}
	r.last = g.token
	t := &trainingTurn{router: r, generation: g, final: final}
	t.definition.Instructions = separateTraining
	m := g.memory
	enabled := m != nil && m.scope.activity == LegacyTrainingActivity && m.scope.valid() && m.lookup.available()
	memoryOffers(&t.definition, false, enabled, enabled && m.change != nil, false, "")
	if !enabled {
		t.definition.Instructions += memoryUnavailable
	}
	return t
}

func (s *voiceService) liveTraining(g *generation) bool {
	return g != nil && s.generation == g && !g.retired && !g.progress.terminal &&
		s.current != nil && g.origin == s.current && g.epoch != nil && g.epoch == s.current.epoch && !g.epoch.revoked.Load() &&
		s.operation != nil && s.operation.ctx.Err() == nil && s.activities.selection.ID == LegacyTrainingActivity && g.clientTurn == nil
}

// Test both orders because a word in the answer may also occur in the request.
func separateExcerpts(final, answer, request string) bool {
	a, m := strings.Index(final, answer), strings.Index(final, request)
	return a >= 0 && m >= 0 && (a+len(answer) <= strings.LastIndex(final, request) || m+len(request) <= strings.LastIndex(final, answer))
}

// Resolve once, even for clarification and Memory-only requests. Subsequent
// tool results and follow-up reads belong to the ordinary Memory lifecycle.
func (s *voiceService) resolveTraining(t *trainingTurn, split trainingSplit, assess func(training.Attempt)) (clarify bool) {
	g := t.generation
	if !s.liveTraining(g) || t.router.last != g.token {
		return false
	}
	t.generation = nil
	answer, request := strings.TrimSpace(split.answer), strings.TrimSpace(split.request)
	// With no writable Primary the model reports unavailability directly.
	// A clear answer still belongs to the lesson even without a tool call.
	_, canChange := t.definition.LocalProposals["memory_change"]
	if split.clarify || answer == "" && request == "" || !separateExcerpts(t.final, answer, request) ||
		request == "" && split.call != nil || request != "" && split.call == nil && canChange {
		return true
	}
	if c := split.call; c != nil {
		m := g.memory
		if _, ok := t.definition.LocalProposals[c.Name]; !ok || !c.Matches(s.operation.state.id, g.token, g.response) ||
			!m.scope.valid() || !m.lookup.available() || m.pending != nil || m.calls != 0 ||
			!g.tools.available() || g.tools.Count() != 0 || m.ctx != nil && m.ctx.Err() != nil {
			return true
		}
	}
	if answer != "" {
		r := t.router
		response, fresh := r.job.Input(training.Request{Lesson: r.lesson, Turn: g.token, ID: g.token}, answer)
		if !fresh {
			return false
		}
		// A resumed clearance can refer to an earlier attempt.
		if a, ok := r.job.Review(r.lesson); ok && a.Response == response {
			assess(a)
		}
	}
	if split.call != nil {
		// Keep the common preamble drain, cancellation and worker ownership.
		s.onProvider(providerFact{kind: factRioConversationTool, token: g.token, response: g.response,
			part: g.progress.part, memoryCall: true, tool: split.call})
	}
	return false
}
