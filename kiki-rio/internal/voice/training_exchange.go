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
	coaching bool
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
	instructor := stage == training.Briefing || stage == training.Complete
	role := "director"
	if instructor {
		role = "instructor"
	}
	in, err := l.input(role)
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
	var spoken string
	if instructor {
		l.router.addReview(data)
		spoken = "Required spoken response for every lesson action. Leave empty only for memory or separate."
		direction += " When using coach, respond in line. " + lessonCoaching
	} else {
		direction += " Delegate requests to review a prior attempt or repeat a prompt to the Instructor with coach and empty line, even when you cannot see that attempt. Never treat the request itself as a new attempt."
		spoken = "Required spoken response for every radio action including retries. Leave empty only for memory, separate or coach."
	}
	choices = append(choices, "coach", "memory", "separate")
	fields := object{
		"action":  object{"type": "string", "enum": choices, "description": "Use separate if unsure whether to save or repeat. Use coach for help, review, or asking to hear something again without submitting an answer. Use radio actions only for actual attempts."},
		"line":    object{"type": "string", "description": spoken, "maxLength": 1600},
		"answer":  object{"type": "string", "description": "Verbatim lesson excerpt only for mixed lesson and Memory tasks. Otherwise empty."},
		"request": object{"type": "string", "description": "Explicit Memory task only. Empty for lesson help, review, replay and Instructor handoff."},
		"tool":    stringField(), "arguments": stringField(),
	}
	prompt := trainingPrompt(in, direction+"\n"+t.definition.Instructions, data, fields)
	reply.continueModel = func(result object) {
		action, a := result["action"].(string)
		line, b := result["line"].(string)
		answer, c := result["answer"].(string)
		request, d := result["request"].(string)
		if !a || !b || !c || !d || len(result) != 6 || !slices.Contains(choices, action) {
			s.failActivityReply(reply)
			return
		}
		memoryOnly := action == "memory"
		if action == "separate" || memoryOnly && (answer != "" || request == "") || !memoryOnly && request != "" && answer == "" {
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
		x.coaching = action == "coach"
		if !x.coaching || instructor {
			x.decision = object{"action": action, "line": line}
		}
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
	if !s.respondTraining(r.generation, x.answer, x.coaching, x.decision) && s.currentRequest(r.generation) {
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
