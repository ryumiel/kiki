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

// Only adapter workers may wait. The service loop installs the replacement
// binding or cancels the lesson when the original grant cannot be retained.
func (a *activityInstructions) awaitGrant(ctx context.Context) bool {
	for ctx.Err() == nil {
		b := a.current.Load()
		if b.valid() {
			return ctx.Err() == nil
		}
		if b.retired.Load() || !b.pending() && b == a.current.Load() {
			return false
		}
		select {
		case <-b.changed:
		case <-ctx.Done():
			return false
		}
	}
	return false
}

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

// Only the service loop settles a current result. Its caller checks the
// admission before interpreting a failed binding check.
func (s *voiceService) acceptActivityResult(r *activityReply, resume func()) bool {
	if r.ctx.Err() != nil {
		return false
	}
	set := r.guidance.Load()
	if set.valid() {
		return true
	}
	if err := set.requiredFailure(r.ctx); err == errInstructionPermission {
		r.guidance.held = append(r.guidance.held, resume)
	} else if l := s.lessonMaterials; l != nil && &l.guidance == r.guidance {
		s.withdrawLesson(l, err)
	}
	return false
}

// An in-process Activity consumes the same model, synthesis and measured
// playback events as a driven owner. Only the service loop calls the callbacks.
type activityReply struct {
	ctx           context.Context
	guidance      *activityInstructions
	memory        *memoryScope
	request       *voiceRequest
	generation    *generation
	continueModel func(object)
	decision      *primaryDecision
}

func (r *activityReply) admitted() bool {
	return r.ctx.Err() == nil && (r.request == nil || r.request.Live())
}

func (r *activityReply) live() bool {
	return r.admitted() && r.guidance.Load().valid()
}

// A local replacement keeps the Activity revision and connection. Retire
// only the outgoing reply, including playback after its generation ended.
func (s *voiceService) retireActivityReply(previous *activityInstructions) {
	r, p := s.activeRequest, s.current
	if p == nil || !s.ownsAdmission(r, p) || r.activityReply == nil || r.activityReply.guidance != previous {
		return
	}
	g := s.generation
	if g != nil && !s.currentRequest(g) {
		return
	}
	s.cancelRequest()
	if g != nil {
		s.rejectRetiredResponse(g, "media_not_ready")
	} else if p.output != 0 && p.delivery != nil && p.delivery.owner == r.Request {
		s.withdrawDCSOutput(p)
	}
}

type activityPrompt struct {
	decide              func(context.Context) (*primaryDecision, error)
	instructions, input string
	schema              object
}

func (s *voiceService) activityModelRequest(r *activityReply, prompt activityPrompt) {
	g := r.generation
	job := clientActivityJob{local: r, memory: r.memory, turn: g.token, media: clientActivityMedia{peer: g.origin, epoch: g.epoch, op: s.operation, ctx: r.ctx}}
	s.leaseActivityModel(&job, r.ctx, g.token)
	if s.activities.localModels == nil {
		s.activities.localModels = make(map[*clientActivityModelLease]*activityInstructions)
	}
	s.activities.localModels[job.modelLease] = r.guidance
	g.cancelActivitySpeech = job.modelLease.cancel
	job.decide = prompt.decide
	s.launchActivityModel(job, prompt.instructions, prompt.input, prompt.schema)
}

func (s *voiceService) retireActivityModels(binding *activityInstructions) {
	for lease, owner := range s.activities.localModels {
		if owner == binding {
			lease.cancel()
			delete(s.activities.localModels, lease)
		}
	}
}

func (s *voiceService) finishActivityReply(job clientActivityJob) {
	r := job.local
	delete(s.activities.localModels, job.modelLease)
	resume := func() { s.finishActivityReply(job) }
	if lease := job.modelLease; lease != nil {
		current := lease.owner.Live() && lease.owner.Conversation() == s.shared.ID() && lease.ctx.Err() == nil
		if !current || !r.admitted() || job.media.epoch.revoked.Load() {
			lease.cancel()
			if s.currentRequest(r.generation) {
				s.failActivityReply(r)
			}
			return
		}
		if !s.currentRequest(r.generation) {
			lease.cancel()
			return
		}
		if !s.acceptActivityResult(r, resume) {
			return
		}
		lease.cancel()
		raw, err := json.Marshal(job.result)
		if job.err != nil || err != nil || len(raw) > maxActivityResultBytes {
			job.result = nil
		}
		if next := r.continueModel; next != nil {
			r.continueModel = nil
			if job.decision != nil {
				r.decision = job.decision
			}
			next(job.result)
			return
		}
		s.failActivityReply(r)
		return
	}
	if !s.currentRequest(job.audioGen) {
		return
	}
	if s.activityPlaybackTimedOut() {
		s.loseReason(s.operation.activityPlaybackFailureReason())
		return
	}
	if !s.acceptActivityResult(r, resume) {
		return
	}
	if job.err != nil || !validClientActivityOutput(job) {
		s.failActivityReply(r)
		return
	}
	s.deliverActivitySpeech(job)
}

func (s *voiceService) speakActivityReply(r *activityReply, text, role, voice string) {
	g := r.generation
	job := clientActivityJob{local: r, memory: r.memory, turn: g.token, role: role, voice: voice, text: text, media: clientActivityMedia{peer: g.origin, epoch: g.epoch, op: s.operation, ctx: r.ctx}}
	s.finishGeneration()
	if !s.reserveClientActivitySpeech(&job, 0) {
		s.failActivityReply(r)
		return
	}
	if r.decision != nil && !r.decision.accept(job.audioGen, text) {
		s.failActivityReply(r)
		return
	}
	s.launchClientActivitySpeech(job, text, false)
}

func (s *voiceService) failActivityReply(r *activityReply) {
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

// The transport verified the full receipt while this admission was live.
// A later capture can cancel the request, but cannot undo that playback.
func (s *voiceService) settleActivityReply(r *activityReply) {
	if !s.ownsAdmission(r.request, r.request.origin) {
		return
	}
	// A receipt can reveal a withdrawn source even after synthesis.
	s.acceptActivityResult(r, func() {})
}
