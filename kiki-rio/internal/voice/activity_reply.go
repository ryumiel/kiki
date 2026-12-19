package voice

import (
	"context"
	"encoding/json"
	"sync/atomic"
)

// The loader can confirm the same pin against a replacement registry.
// Writers read the current immutable set. Only the actor holds completed
// facts while the loader is deciding whether this binding survives.
type activityInstructions struct {
	current atomic.Pointer[activityBinding]
	held    []func()
}

type activityBinding struct {
	*instructionSet
	changed chan struct{}
}

func (a *activityInstructions) Load() *instructionSet { return a.current.Load().instructionSet }

func (a *activityInstructions) Store(set *instructionSet) {
	if old := a.current.Swap(&activityBinding{set, make(chan struct{})}); old != nil {
		close(old.changed)
	}
}

func (a *activityInstructions) rebind(set *instructionSet) {
	a.Store(set)
	held := a.held
	a.held = nil
	for _, resume := range held {
		resume()
	}
}

func (b *activityBinding) pending() bool {
	for _, pin := range b.pins {
		if !pin.Current() {
			return true
		}
	}
	return false
}

func (r *activityReply) holdUntilRebound(resume func()) bool {
	if r.ctx.Err() != nil || !r.guidance.current.Load().pending() {
		return false
	}
	r.guidance.held = append(r.guidance.held, resume)
	return true
}

// An in-process Activity consumes the same model, synthesis and measured
// playback events as a driven owner. Only the service loop calls the callbacks.
type activityReply struct {
	ctx        context.Context
	guidance   *activityInstructions
	request    *voiceRequest // advisory work has no public output
	generation *generation
	model      func(object) (string, string, bool)
	playback   func(bool)
}

func (r *activityReply) admitted() bool {
	return r.ctx.Err() == nil && (r.request == nil || r.request.Live())
}

func (r *activityReply) live() bool {
	return r.admitted() && r.guidance.Load().valid()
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
	// Several original assessments can outlive their public turns. The
	// service loop retires all outstanding leases on conversation renewal.
	if s.activities.localModels == nil {
		s.activities.localModels = make(map[*clientActivityModelLease]struct{})
	}
	s.activities.localModels[job.modelLease] = struct{}{}
	if r.request != nil {
		g.cancelActivitySpeech = job.modelLease.cancel
	}
	s.launchActivityModel(job, prompt.instructions, prompt.input, prompt.schema)
}

func (s *voiceService) finishActivityReply(job clientActivityJob) {
	r := job.local
	delete(s.activities.localModels, job.modelLease)
	if r.holdUntilRebound(func() { s.finishActivityReply(job) }) {
		return
	}
	if lease := job.modelLease; lease != nil {
		current := lease.owner.Live() && lease.owner.Conversation() == s.shared.ID() && lease.ctx.Err() == nil
		lease.cancel()
		if !current || !r.live() {
			if r.request == nil && r.ctx.Err() == nil {
				r.model(nil)
			} else if r.request != nil && s.currentRequest(r.generation) {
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

// The transport has already consumed this receipt and stopped its timer.
// Recheck the original admission before applying a deferred outcome.
func (s *voiceService) settleActivityReply(r *activityReply) {
	if r.holdUntilRebound(func() { s.settleActivityReply(r) }) {
		return
	}
	r.settle(r.live() && s.ownsAdmission(r.request, r.request.origin))
}
