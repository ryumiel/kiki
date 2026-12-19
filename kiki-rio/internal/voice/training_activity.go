package voice

import (
	"slices"
	"strings"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/training"
)

// The bundled lesson card supplies the two verbatim progression lines.
// Fail closed on missing or ambiguous model exchanges.
func fallonSnapshot(revision, card string) training.Snapshot {
	line := func(label string) string {
		marker := "**" + label + ":** “"
		if strings.Count(card, marker) != 1 {
			return ""
		}
		_, rest, _ := strings.Cut(card, marker)
		text, _, ok := strings.Cut(rest, "”")
		if !ok || strings.Contains(text, "\n\n") {
			return ""
		}
		return strings.Join(strings.Fields(text), " ")
	}
	return training.Snapshot{Revision: revision, Clearance: line("Tower clearance"), Completion: line("Coach")}
}

func (s *voiceService) beginFallonActivity() bool {
	return s.bindFallonActivity(s.lessonMaterials)
}

func (s *voiceService) bindFallonActivity(l *trainingMaterials) bool {
	if l == nil || l.ctx.Err() != nil || l.router != nil || s.activities.selection.ID != LegacyTrainingActivity || s.activities.client != nil {
		return false
	}
	j := new(training.Job)
	id, ok := j.Start(training.Scope{Conversation: s.shared.ID(), Generation: s.activities.selection.Revision}, l.snapshot)
	if !ok {
		return false
	}
	l.router = &trainingRouter{job: j, lesson: id}
	return true
}

func trainingPrompt(in trainingInput, role string, data object, properties object) activityPrompt {
	return structuredActivityPrompt(strings.Join([]string{role, in.instructions, in.curriculum, in.material}, "\n"), data, properties)
}

var trainingStages = [...]string{"briefing", "initial_call", "readback", "complete"}

func assessmentItems(stage training.Stage) []string {
	switch stage {
	case training.InitialCall:
		return []string{"callsign", "runway", "recipient", "holding_short", "readiness"}
	case training.Readback:
		return []string{"callsign", "runway", "clearance", "heading", "frequency"}
	}
	return nil
}

// Only a status and a bounded set of stage labels can enter review. Neither
// malformed details nor evaluator prose can replace an otherwise valid status.
func trainingFinding(stage training.Stage, result object) string {
	status, _ := result["status"].(string)
	switch status {
	case "correct":
		return status
	case "unclear":
		return "not_evaluated"
	case "needs_practice":
		allowed := assessmentItems(stage)
		items, _ := result["items"].([]any)
		feedback := []string{status}
		for _, value := range items {
			item, ok := value.(string)
			if ok && slices.Contains(allowed, item) && !slices.Contains(feedback, item) {
				feedback = append(feedback, item)
			}
		}
		return strings.Join(feedback, " ")
	}
	return "unavailable"
}

func lessonDirection(stage training.Stage, uncertain bool) (string, []string) {
	instruction := lessonNumbers + " Apply these radio actions only to a submitted call or readback. Use clarify for uncertain content within that attempt and correct_error for a clear mistake. For either retry action, put a nonempty spoken correction and request for a complete retry in line. For a correct initial call clear with the exact Tower clearance. For a correct readback finish with the exact Coach line."
	choices := []string{"clarify", "correct_error"}
	if stage == training.InitialCall {
		choices = append(choices, "clear")
	} else {
		choices = append(choices, "finish")
	}
	if uncertain {
		// Only heard uncertainty belongs to the next decision. The
		// Director distinguishes continued uncertainty from a clear error.
		choices = append(choices, "repeat_slowly")
		instruction += " The learner heard a clarification at this stage. If still uncertain, use repeat_slowly to repeat the current brief or clearance. Use correct_error for a clear error."
	}
	if stage == training.Briefing {
		instruction = "Only for an unambiguous request to start or hear the briefing, choose brief and put the spoken briefing in line. Use coach for questions about the lesson. Speak concisely, without action labels."
		choices = []string{"brief"}
	}
	if stage == training.Complete {
		instruction = "Use coach for requested review or explanations."
		choices = nil
	}
	return instruction, choices
}

const lessonNumbers = "Compare spoken meaning. Equivalent digits, number words, and standard runway abbreviations are interchangeable. A changed value or side is not equivalent."

const lessonCoaching = lessonNumbers + " Speak directly to the learner. Give the requested explanation or repeat the requested lesson detail, never describe how to respond. For not_evaluated explain that the attempt was unclear. Distinguish this from a pending or unavailable assessment. Keep feedback brief and conversational, with no lists or formatting. For review use only the latest attempt and its feedback. For needs_practice explain each listed improvement supported by the answer and lesson, giving the correct value. If needs_practice has no supported details, recommend practice without naming an error. Confirm correct responses without assigning a fault. Do not invent a verdict or read out internal labels."

func (router *trainingRouter) addReview(data object) {
	if a, exists := router.job.Review(router.lesson); exists {
		data["attempt_stage"] = trainingStages[a.Stage]
		data["answer"] = a.Answer
		data["feedback"] = a.Assessment
		if a.Assessment == "" {
			data["feedback"] = "pending"
		}
	}
}

// Ordinary product turns already carry the role decision. A coaching
// handoff uses Instructor context only after the Director requests it.
func (s *voiceService) respondTraining(g *generation, answer string, coaching bool, decision object) bool {
	l := s.lessonMaterials
	if l == nil || l.router == nil || !s.liveTraining(g) || !s.currentRequest(g) || s.activeRequest.activityReply != nil ||
		s.config.activityModel == nil || s.config.activitySpeech == nil || strings.TrimSpace(answer) == "" {
		return false
	}
	router := l.router
	j := router.job
	stage, ok := j.Scene(router.lesson)
	if !ok || g.token < router.last || g.token == router.last && g.localMemory == nil || stage == training.Complete && !coaching {
		return false
	}
	role := "director"
	if coaching || stage == training.Briefing {
		role = "instructor"
	}
	in, err := l.input(role)
	if err != nil {
		if err == errInstructionRead {
			s.withdrawLesson(l, err)
		}
		return false
	}
	router.last = g.token
	reply := &activityReply{ctx: l.ctx, guidance: &l.guidance, generation: g, request: s.activeRequest}
	s.activeRequest.activityReply = reply
	if x := g.localMemory; x != nil && x.announcement != "" {
		reply.afterPlayback = func() { s.speakActivityReply(x.reply, x.announcement, "instructor") }
	}
	data := object{"stage": trainingStages[stage], "input": answer}
	line := object{"type": "string", "minLength": 1, "maxLength": 1600}
	if coaching {
		router.addReview(data)
		reply.model = func(result object) (string, string, bool) {
			text, _ := result["line"].(string)
			return text, "instructor", len(result) == 1 && strings.TrimSpace(text) != "" && utf8.ValidString(text) && utf8.RuneCountInString(text) <= 1600
		}
		if decision != nil {
			s.deliverActivityDecision(reply, object{"line": decision["line"]})
		} else {
			s.activityModelRequest(reply, trainingPrompt(in, lessonCoaching, data, object{"line": line}))
		}
		return true
	}
	r, fresh := j.Input(training.Request{Lesson: router.lesson, Turn: g.token, ID: g.token}, answer)
	if !fresh {
		s.activeRequest.activityReply = nil
		return false
	}
	var uncertainty bool
	reply.playback = func(played bool) {
		if played {
			if j.Played(r) {
				router.uncertain = uncertainty
			}
		} else {
			j.Interrupt(r)
		}
	}
	speaker := "tower"
	if stage == training.Briefing || stage == training.Readback {
		speaker = "instructor"
	}
	if d, repeat := j.Repeat(r); repeat {
		if !j.Final(r, d) {
			s.failActivityReply(reply)
			return false
		}
		reply.slow = d.Slow
		s.speakActivityReply(reply, d.Line, speaker)
		return true
	}
	actions := map[string]training.Action{"brief": training.Brief, "clarify": training.Clarify, "correct_error": training.Clarify, "clear": training.Clear, "finish": training.Finish}
	reply.model = func(result object) (string, string, bool) {
		action, _ := result["action"].(string)
		text, _ := result["line"].(string)
		d := training.Decision{Action: actions[action], Line: text}
		if d.Action == training.Clarify {
			speaker = "tower"
			uncertainty = action != "correct_error"
			d.Slow = action == "repeat_slowly"
			reply.slow = d.Slow
		}
		return text, speaker, len(result) == 2 && j.Final(r, d)
	}
	if router.uncertain {
		actions["repeat_slowly"] = training.Clarify
	}
	if decision == nil {
		instruction, choices := lessonDirection(stage, router.uncertain)
		fields := object{"action": object{"type": "string", "enum": choices}, "line": line}
		s.activityModelRequest(reply, trainingPrompt(in, instruction, data, fields))
	}
	if r.Attempt != 0 {
		// The same validated snapshot supplies both roles. Only the private
		// request receives the rubric. No model prose crosses into review.
		private := &activityReply{ctx: l.ctx, guidance: &l.guidance, generation: g}
		private.model = func(result object) (string, string, bool) {
			j.Assess(r, trainingFinding(r.Stage, result))
			return "", "", false
		}
		evaluator := trainingInput{material: l.material, instructions: l.guidance.Load().compose("evaluator", "")}
		instruction := lessonNumbers + " Assess only this attempt at its original stage. Return status correct for a complete correct response, unclear for ambiguous or conflicting evidence, or needs_practice for a clear mistake or omission. Only for needs_practice, list all supported improvements in items. Omit items if none are justified. Do not infer facts from earlier turns."
		fields := object{
			"status": object{"type": "string", "enum": []string{"correct", "needs_practice", "unclear"}},
			"items":  object{"type": "array", "items": object{"type": "string", "enum": assessmentItems(r.Stage)}},
		}
		prompt := trainingPrompt(evaluator, instruction, data, fields)
		prompt.schema["required"] = []string{"status"}
		s.activityModelRequest(private, prompt)
	}
	if decision != nil {
		s.deliverActivityDecision(reply, decision)
	}
	return true
}
