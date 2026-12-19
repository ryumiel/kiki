package voice

import (
	"strings"

	"github.com/ryumiel/kiki/kiki-rio/internal/training"
)

// One finalized utterance owns the split and any Memory continuations.
// Only the first result can supply lesson input.
type trainingExchange struct {
	*activityMemory
	answer   string
	coaching bool
}

func (s *voiceService) trainingActive() bool {
	return s.activities.selection.ID == LegacyTrainingActivity && s.lessonMaterials != nil && s.lessonMaterials.router != nil
}

func (s *voiceService) routeTraining(g *generation, final string) {
	if !s.liveTraining(g) || !s.currentRequest(g) || g.localMemory != nil {
		return
	}
	l := s.lessonMaterials
	reply := &activityReply{ctx: l.ctx, guidance: &l.guidance, generation: g, request: s.activeRequest}
	t := s.beginTrainingTurn(l.router, boundedActivityTranscript(final))
	if t == nil {
		s.failActivityReply(reply)
		return
	}
	x := &trainingExchange{activityMemory: newActivityMemory(s, reply)}
	x.resume = func() { x.respond(s) }
	g.localMemory = x.activityMemory
	s.activeRequest.activityReply = reply
	stage, _ := l.router.job.Scene(l.router.lesson)
	data := object{"stage": trainingStages[stage], "utterance": final, "tools": t.definition.Tools}
	fields := object{"answer": stringField(), "request": stringField(), "clarify": object{"type": "boolean"}, "coaching": object{"type": "boolean"}, "tool": stringField(), "arguments": stringField()}
	prompt := structuredActivityPrompt(t.definition.Instructions+
		" Return structured data only. Represent a proposed function by tool and JSON arguments as strings, both empty without a proposal. Include briefing and repeat requests in answer. Set coaching only for help, review or questions, including after completion. Never assess or answer here.", data, fields)
	reply.continueModel = func(result object) {
		answer, a := result["answer"].(string)
		request, b := result["request"].(string)
		clarify, c := result["clarify"].(bool)
		coaching, d := result["coaching"].(bool)
		call, ok := x.proposal(result, t.definition)
		if !a || !b || !c || !d || !ok || len(result) != 6 {
			s.failActivityReply(reply)
			return
		}
		x.coaching = coaching || stage == training.Complete
		x.request = request
		ask := s.resolveTraining(t, trainingSplit{answer: answer, request: request, clarify: clarify, call: call}, func(text string) {
			x.answer = text
			if call != nil {
				x.independent = x.resume
			}
		})
		if ask {
			s.speakActivityReply(reply, "Please separate your lesson answer from your Memory request.", "instructor")
			return
		}
		if call == nil {
			if strings.TrimSpace(request) != "" {
				x.announcement = "Memory is unavailable."
			}
			x.respond(s)
		}
	}
	s.activityModelRequest(reply, prompt)
}

func (x *trainingExchange) respond(s *voiceService) {
	r := x.reply
	if !s.currentRequest(r.generation) || r.request.activityReply != r {
		return
	}
	if x.answer == "" {
		s.speakActivityReply(r, x.announcement, "instructor")
		return
	}
	r.request.activityReply = nil
	if !s.respondTraining(r.generation, x.answer, x.coaching) && s.currentRequest(r.generation) {
		// A lookup worker can finish during registry replacement. If the
		// required input check failed before submission, keep only this
		// admission until the existing lesson binding is confirmed.
		if r.ctx.Err() == nil && r.guidance.Load().pending() {
			r.request.activityReply = r
			if !s.acceptActivityResult(r, func() { x.respond(s) }) {
				return
			}
		}
		s.failActivityReply(r)
	}
}

// Drain releases the output slot before the next reservation on this request.
func (s *voiceService) resumeActivityOutput(p *voiceAttachment) {
	d := p.delivery
	if d == nil || !d.activityPlayed || d.activityOutput == nil {
		return
	}
	r := d.activityOutput.local
	if r == nil || r.afterPlayback == nil || !s.ownsAdmission(r.request, p) || s.generation != nil {
		return
	}
	next := r.afterPlayback
	r.afterPlayback = nil
	next()
}
