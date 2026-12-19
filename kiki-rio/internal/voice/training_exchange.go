package voice

import (
	"slices"
	"strings"

	"github.com/ryumiel/kiki/kiki-rio/internal/training"
)

// One finalized utterance owns the split and any Memory continuations.
// Only the first result can supply lesson input.
type trainingExchange struct {
	*activityMemory
	answer   string
	decision object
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
	stage, ok := l.router.job.Scene(l.router.lesson)
	if !ok {
		s.failActivityReply(reply)
		return
	}
	in, err := l.input()
	if err != nil {
		if err == errInstructionRead {
			s.withdrawLesson(l, err)
		}
		if s.currentRequest(g) {
			s.failActivityReply(reply)
		}
		return
	}
	data := object{"stage": trainingStages[stage], "utterance": t.final, "tools": t.definition.Tools}
	direction, choices := lessonDirection(stage, l.router.uncertain)
	l.router.addReview(data)
	direction += "\n" + lessonCoaching + "\n" + lessonAssessment
	choices = append(choices, "coach", "replay", "memory", "separate")
	fields := object{
		"action":  object{"type": "string", "enum": choices, "description": "Use separate if unsure whether to save or repeat. Use replay to hear a whole instruction again. Use coach for help, review, explanations or individual values. Use radio actions only for actual attempts."},
		"line":    object{"type": "string", "description": "Speak a concise line for every lesson action, including replay, coach and retries. Empty only for memory or separate.", "maxLength": 1600},
		"answer":  object{"type": "string", "description": "Verbatim lesson excerpt only for mixed lesson and Memory tasks. Otherwise empty."},
		"request": object{"type": "string", "description": "Explicit Memory task only. Empty for lesson help, review and replay."},
		"tool":    stringField(), "arguments": stringField(),
	}
	prompt := trainingPrompt(in, t.definition.Instructions+"\n"+direction, data, fields)
	// Omit assessment on non-attempts. The proposal envelope and its
	// required fields remain independent of the optional advisory.
	if items := assessmentItems(stage); len(items) > 0 {
		assessmentFields := object{
			"status": object{"type": "string", "enum": []string{"correct", "needs_practice", "unclear"}},
			"items":  object{"type": "array", "items": object{"type": "string", "enum": items}},
		}
		if stage == training.Readback {
			assessmentFields["brevity"] = object{"type": "boolean"}
		}
		fields["assessment"] = object{"type": "object", "additionalProperties": false, "required": []string{"status"}, "properties": assessmentFields}
	}
	reply.continueModel = func(result object) {
		assessment, _ := result["assessment"].(object)
		delete(result, "assessment")
		action, a := result["action"].(string)
		line, b := result["line"].(string)
		answer, c := result["answer"].(string)
		request, d := result["request"].(string)
		if !a || !b || !c || !d || len(result) != 6 || !slices.Contains(choices, action) {
			s.failActivityReply(reply)
			return
		}
		// A single task must account for the entire utterance. Do not
		// expand a partial lesson quote or dispatch a partial Memory request.
		answer, request = strings.TrimSpace(answer), strings.TrimSpace(request)
		final := strings.TrimSpace(t.final)
		memoryOnly := action == "memory"
		incomplete := memoryOnly && (answer != "" || request == "" || request != final) ||
			!memoryOnly && request != "" && answer == "" ||
			request == "" && answer != "" && answer != final
		if action == "separate" || incomplete {
			s.speakActivityReply(reply, "Please separate your lesson answer from your Memory request.", "instructor")
			return
		}
		if request == "" {
			answer = t.final
		}
		call, ok := x.proposal(result, t.definition)
		if !ok {
			s.failActivityReply(reply)
			return
		}
		x.decision = object{"action": action, "line": line, "assessment": assessment}
		x.request = request
		ask := s.resolveTraining(t, trainingSplit{answer: answer, request: request, call: call}, func(text string) {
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
	if !s.respondTraining(r.generation, x.answer, x.decision) && s.currentRequest(r.generation) {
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
