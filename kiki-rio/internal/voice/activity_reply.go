package voice

import (
	"context"
	"encoding/json"
)

// An in-process Activity consumes the same model, synthesis and measured
// playback events as a driven owner. Only the service loop calls the callbacks.
type activityReply struct {
	ctx        context.Context
	guidance   *instructionSet
	request    *voiceRequest // advisory work has no public output
	generation *generation
	model      func(object) (string, string, bool)
	playback   func(bool)
}

func (r *activityReply) live() bool {
	return r.ctx.Err() == nil && r.guidance.valid() && (r.request == nil || r.request.Live())
}

func (r *activityReply) settle(played bool) {
	if notify := r.playback; notify != nil {
		r.playback = nil
		notify(played)
	}
}

type activityPrompt struct {
	instructions, input string
	schema              object
}

func (s *voiceService) activityModelRequest(r *activityReply, prompt activityPrompt) {
	g := r.generation
	job := clientActivityJob{local: r, turn: g.token, media: clientActivityMedia{peer: g.origin, epoch: g.epoch, op: s.operation, ctx: r.ctx}}
	if r.request == nil {
		job.modelLane = 1
	}
	s.leaseActivityModel(&job, r.ctx, g.token)
	if r.request != nil {
		g.cancelActivitySpeech = job.modelLease.cancel
	}
	s.launchActivityModel(job, prompt.instructions, prompt.input, prompt.schema)
}

func (s *voiceService) finishActivityReply(job clientActivityJob) {
	r := job.local
	if lease := job.modelLease; lease != nil {
		current := lease.owner.Live() && lease.owner.Conversation() == s.shared.ID() && lease.ctx.Err() == nil
		lease.cancel()
		if !current || !r.live() {
			if s.currentRequest(r.generation) && r.request != nil {
				s.failActivityReply(r)
			}
			return
		}
		raw, err := json.Marshal(job.result)
		if job.err != nil || err != nil || len(raw) > maxActivityResultBytes || job.media.epoch.revoked.Load() {
			job.result = nil
		}
		if r.request == nil {
			r.model(job.result)
			return
		}
		if !s.currentRequest(r.generation) {
			return
		}
		text, role, ok := r.model(job.result)
		if !ok {
			s.failActivityReply(r)
			return
		}
		s.speakActivityReply(r, text, role)
		return
	}
	if !s.currentRequest(job.audioGen) {
		return
	}
	if s.activityPlaybackTimedOut() {
		s.loseReason(s.operation.activityPlaybackFailureReason())
		return
	}
	if !r.live() || job.err != nil || !validClientActivityOutput(job) {
		s.failActivityReply(r)
		return
	}
	s.deliverActivitySpeech(job)
}

func (s *voiceService) speakActivityReply(r *activityReply, text, role string) {
	g := r.generation
	job := clientActivityJob{local: r, turn: g.token, role: role, text: text, media: clientActivityMedia{peer: g.origin, epoch: g.epoch, op: s.operation, ctx: r.ctx}}
	s.finishGeneration()
	if !s.reserveClientActivitySpeech(&job, 0) {
		s.failActivityReply(r)
		return
	}
	s.launchClientActivitySpeech(job, text, false)
}

func (s *voiceService) failActivityReply(r *activityReply) {
	r.settle(false)
	if s.activeRequest != r.request {
		return
	}
	s.stopActivityPlaybackTimer(s.operation)
	s.finishGeneration()
	s.cancelRequest()
	if p := s.current; p != nil && p.status("activity_playback_unavailable") != nil {
		s.detach(p)
	}
}
