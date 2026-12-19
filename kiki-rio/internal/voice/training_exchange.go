package voice

import (
	"encoding/json"
	"strconv"
	"strings"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"github.com/ryumiel/kiki/kiki-rio/internal/training"
)

// One finalized utterance owns the split and any Memory continuations.
// Only the first result can supply lesson input.
type trainingExchange struct {
	reply                         *activityReply
	registry                      *calls.Registry
	answer, request, announcement string
	coaching                      bool
}

func (s *voiceService) trainingActive() bool {
	return s.activities.selection.ID == LegacyTrainingActivity && s.lessonMaterials != nil && s.lessonMaterials.router != nil
}

func (s *voiceService) routeTraining(g *generation, final string) {
	if !s.liveTraining(g) || !s.currentRequest(g) || g.training != nil {
		return
	}
	l := s.lessonMaterials
	reply := &activityReply{ctx: l.ctx, guidance: &l.guidance, generation: g, request: s.activeRequest}
	t := s.beginTrainingTurn(l.router, boundedActivityTranscript(final))
	if t == nil {
		s.failActivityReply(reply)
		return
	}
	x := &trainingExchange{reply: reply, registry: calls.NewRegistry(s.operation.state.id, 8)}
	g.training = x
	s.activeRequest.activityReply = reply
	stage, _ := l.router.job.Scene(l.router.lesson)
	data := object{"stage": trainingStages[stage], "utterance": final, "tools": t.definition.Tools}
	fields := object{"answer": stringField(), "request": stringField(), "clarify": object{"type": "boolean"}, "coaching": object{"type": "boolean"}, "tool": stringField(), "arguments": stringField()}
	prompt := trainingPrompt(trainingInput{}, t.definition.Instructions+
		" Return structured data only. Represent a proposed function by tool and JSON arguments as strings, both empty without a proposal. Include briefing and repeat requests in answer. Set coaching only for help, review or questions, including after completion. Never assess or answer here.", data, fields)
	reply.continueModel = func(result object) {
		answer, a := result["answer"].(string)
		request, b := result["request"].(string)
		clarify, c := result["clarify"].(bool)
		coaching, d := result["coaching"].(bool)
		call, ok := x.proposal(s, result, t.definition)
		if !a || !b || !c || !d || !ok || len(result) != 6 {
			s.failActivityReply(reply)
			return
		}
		x.coaching = coaching || stage == training.Complete
		x.request = request
		ask := s.resolveTraining(t, trainingSplit{answer: answer, request: request, clarify: clarify, call: call}, func(text string) { x.answer = text })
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

func stringField() object { return object{"type": "string"} }

func (x *trainingExchange) proposal(s *voiceService, result object, def interaction.Definition) (*calls.Call, bool) {
	name, n := result["tool"].(string)
	raw, a := result["arguments"].(string)
	if !n || !a {
		return nil, false
	}
	if name == "" {
		return nil, raw == ""
	}
	g := x.reply.generation
	var args object
	if _, ok := def.LocalProposals[name]; !ok || !memoryName(name) || g.memory == nil || json.Unmarshal([]byte(raw), &args) != nil || args == nil {
		return nil, false
	}
	id := "activity-" + strconv.FormatUint(g.token, 10) + "-" + strconv.Itoa(int(g.memory.calls))
	call := &calls.Call{Name: name, Arguments: raw, ItemID: id, CallID: id}
	g.response = id
	return call, x.registry.Register(g.token, id, call, false)
}

func (x *trainingExchange) memoryResult(s *voiceService, e memoryCompletion) {
	g, m := e.generation, e.turn
	r := x.reply
	if e.call.Name == "memory_change" {
		status, _ := e.result["status"].(string)
		x.announcement = "Memory change: " + status
		if sync, ok := e.result["sync_status"].(string); ok {
			x.announcement += ", sync: " + sync
		}
		x.respond(s)
		return
	}
	var def interaction.Definition
	m.memoryOffers(&def, true, e.call.Name != "memory_sync" && m.lookup.Available() && m.calls < 8, false, m.editTarget != "")
	prompt := trainingPrompt(trainingInput{}, def.Instructions+" Respond only to this Memory request. Return tool and JSON arguments as strings or leave both empty and provide a concise spoken line. Never grade the lesson.", object{"request": x.request, "result": e.result, "tools": def.Tools}, object{"tool": stringField(), "arguments": stringField(), "line": stringField()})
	r.continueModel = func(result object) {
		call, ok := x.proposal(s, result, def)
		line, valid := result["line"].(string)
		if !valid || !ok || len(result) != 3 || !m.scope.valid() {
			s.failActivityReply(r)
			return
		}
		if call != nil {
			if line != "" || !m.canCall(call.Name) || !g.tools.Accepts(call, g.response) {
				s.failActivityReply(r)
				return
			}
			s.startMemory(g, call)
			return
		}
		if strings.TrimSpace(line) == "" || utf8.RuneCountInString(line) > 1600 {
			s.failActivityReply(r)
			return
		}
		x.announcement = line
		x.respond(s)
	}
	s.activityModelRequest(r, prompt)
}

func (x *trainingExchange) respond(s *voiceService) {
	r := x.reply
	if !s.currentRequest(r.generation) {
		return
	}
	if x.answer == "" {
		s.speakActivityReply(r, x.announcement, "instructor")
		return
	}
	r.request.activityReply = nil
	if !s.respondTraining(r.generation, x.answer, x.coaching) && s.currentRequest(r.generation) {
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
