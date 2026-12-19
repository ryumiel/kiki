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

// Only the service loop settles a current result. Its caller checks the
// admission or advisory lease before interpreting a failed binding check.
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
	slow          bool
	request       *voiceRequest // advisory work has no public output
	generation    *generation
	model         func(object) (string, string, bool)
	continueModel func(object)
	afterPlayback func()
	playback      func(bool)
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
	instructions, input string
	schema              object
}

func (s *voiceService) activityModelRequest(r *activityReply, prompt activityPrompt) {
	g := r.generation
	job := clientActivityJob{local: r, memory: r.memory, turn: g.token, media: clientActivityMedia{peer: g.origin, epoch: g.epoch, op: s.operation, ctx: r.ctx}}
	if r.request == nil {
		job.modelLane = 1
	}
	s.leaseActivityModel(&job, r.ctx, g.token)
	// Several original assessments can outlive their public turns. The
	// service loop retires all outstanding leases on conversation renewal.
	if s.activities.localModels == nil {
		s.activities.localModels = make(map[*clientActivityModelLease]*activityInstructions)
	}
	s.activities.localModels[job.modelLease] = r.guidance
	if r.request != nil {
		g.cancelActivitySpeech = job.modelLease.cancel
	}
	s.launchActivityModel(job, prompt.instructions, prompt.input, prompt.schema)
}

// Advisory work outlives the public turn. Retire its dispatch owner only
// when the originating Activity binding ends, even after a registry refresh.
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
			if r.request == nil && r.ctx.Err() == nil {
				r.model(nil)
			} else if r.request != nil && s.currentRequest(r.generation) {
				s.failActivityReply(r)
			}
			return
		}
		if r.request != nil && !s.currentRequest(r.generation) {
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
		if r.request == nil {
			r.model(job.result)
			return
		}
		if next := r.continueModel; next != nil {
			r.continueModel = nil
			next(job.result)
			return
		}
		s.deliverActivityDecision(r, job.result)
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

func (s *voiceService) deliverActivityDecision(reply *activityReply, decision object) {
	text, role, ok := reply.model(decision)
	if !ok {
		s.failActivityReply(reply)
		return
	}
	s.speakActivityReply(reply, text, role)
}

func (s *voiceService) speakActivityReply(r *activityReply, text, role string) {
	g := r.generation
	job := clientActivityJob{local: r, memory: r.memory, turn: g.token, role: role, text: text, media: clientActivityMedia{peer: g.origin, epoch: g.epoch, op: s.operation, ctx: r.ctx}}
	s.finishGeneration()
	if !s.reserveClientActivitySpeech(&job, 0) {
		s.failActivityReply(r)
		return
	}
	s.launchClientActivitySpeech(job, text, r.slow)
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

// The transport verified the full receipt while this admission was live.
// A later capture can cancel the request, but cannot undo that playback.
func (s *voiceService) settleActivityReply(r *activityReply) {
	if !s.ownsAdmission(r.request, r.request.origin) {
		r.settle(false)
		return
	}
	if notify := r.playback; notify != nil {
		r.playback = nil
		s.applyVerifiedPlayback(r, notify)
	}
}

func (s *voiceService) applyVerifiedPlayback(r *activityReply, notify func(bool)) {
	if s.acceptActivityResult(r, func() { s.applyVerifiedPlayback(r, notify) }) {
		notify(true)
	}
}
