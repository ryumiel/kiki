package voice

import (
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

func trainingFinding(stage training.Stage, result object) string {
	if len(result) != 2 {
		return "unavailable"
	}
	status, _ := result["status"].(string)
	item, _ := result["item"].(string)
	if status == "unclear" && item == "none" {
		return "not_evaluated"
	}
	if status == "correct" && item == "none" {
		return "correct"
	}
	if status == "needs_practice" {
		switch item {
		case "callsign", "runway":
			return item
		case "recipient", "holding_short", "readiness":
			if stage == training.InitialCall {
				return item
			}
		case "clearance", "heading", "frequency":
			if stage == training.Readback {
				return item
			}
		}
	}
	return "unavailable"
}

// Called only with an already separated answer or a request for coaching.
func (s *voiceService) respondTraining(g *generation, answer string, coaching bool) bool {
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
		if a, exists := j.Review(router.lesson); exists {
			data["attempt_stage"] = trainingStages[a.Stage]
			data["answer"] = a.Answer
			data["feedback"] = a.Assessment
			if a.Assessment == "" {
				data["feedback"] = "pending"
			}
		}
		reply.model = func(result object) (string, string, bool) {
			text, _ := result["line"].(string)
			return text, "instructor", len(result) == 1 && strings.TrimSpace(text) != "" && utf8.ValidString(text) && utf8.RuneCountInString(text) <= 1600
		}
		s.activityModelRequest(reply, trainingPrompt(in, "Explain the current scene or requested feedback. For not_evaluated explain that the attempt was unclear. Distinguish this from a pending or unavailable assessment.", data, object{"line": line}))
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
	instruction := "Direct this stage only. Use clarify for uncertainty and correct_error for a clear mistake. Ask for a complete retry. For a correct initial call clear with the exact Tower clearance. For a correct readback finish with the exact Coach line."
	choices := []string{"brief", "clarify", "correct_error", "clear", "finish"}
	if router.uncertain {
		// Only heard uncertainty belongs to the next decision. The
		// Director distinguishes continued uncertainty from a clear error.
		actions["repeat_slowly"] = training.Clarify
		choices = append(choices, "repeat_slowly")
		instruction += " The learner heard a clarification at this stage. If still uncertain, use repeat_slowly to repeat the current brief or clearance. Use correct_error for a clear error."
	}
	if stage == training.Briefing {
		instruction = "Brief the lesson. Use action brief."
	}
	fields := object{"action": object{"type": "string", "enum": choices}, "line": line}
	s.activityModelRequest(reply, trainingPrompt(in, instruction, data, fields))
	if r.Attempt != 0 {
		// The same validated snapshot supplies both roles. Only the private
		// request receives the rubric. No model prose crosses into review.
		private := &activityReply{ctx: l.ctx, guidance: &l.guidance, generation: g}
		private.model = func(result object) (string, string, bool) {
			j.Assess(r, trainingFinding(r.Stage, result))
			return "", "", false
		}
		evaluator := trainingInput{material: l.material, instructions: l.guidance.Load().compose("evaluator", "")}
		fields := object{"status": object{"type": "string", "enum": []string{"correct", "needs_practice", "unclear"}}, "item": object{"type": "string", "enum": []string{"none", "callsign", "recipient", "holding_short", "runway", "readiness", "clearance", "heading", "frequency"}}}
		s.activityModelRequest(private, trainingPrompt(evaluator, "Assess only this attempt. For ambiguous or conflicting evidence return unclear without assigning learner error. Use none for correct or unclear.", data, fields))
	}
	return true
}
