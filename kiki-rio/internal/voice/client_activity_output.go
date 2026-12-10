package voice

import (
	"strconv"
	"strings"
)

type clientActivityModelDelta struct {
	job  clientActivityJob
	text string
}

// A preview can queue PCM, but only owner confirmation after a successful
// terminal can close the output and make a playback receipt eligible.
type clientActivityPreview struct {
	model  int
	prefix string
	slow   bool
	ready  bool
	final  *clientActivityJob
}

func (s *voiceService) publishClientActivityModelDelta(delta clientActivityModelDelta) {
	job := delta.job
	a := job.activity
	if a.publicModel != job.publicModel || a.modelJobs[0] != job.modelLease ||
		!s.currentClientActivityJob(a, job.media, job.turn, true) {
		return
	}
	s.ownerFact(a, object{
		"event": "model_delta", "media_epoch": strconv.FormatUint(job.media.id, 10),
		"operation_id": job.media.op.state.id, "turn": strconv.FormatUint(job.turn, 10),
		"request_id": job.publicModel, "delta": delta.text,
	})
}

func (s *voiceService) finalizeClientActivityPreview(job clientActivityJob, previewID int, text string) string {
	g := s.generation
	if g == nil || g.activityPreview == nil || g.activityOutput.request != previewID {
		return "stale"
	}
	out, preview := g.activityOutput, g.activityPreview
	if out.activity != job.activity || out.media.id != job.media.id || out.turn != job.turn ||
		job.activity.publicModel != preview.model || !job.activity.publicModelComplete || preview.final != nil {
		return "stale"
	}
	if !strings.HasPrefix(text, preview.prefix) {
		s.retireClientActivityOwner(job.activity.definition.publication.peer, true)
		return "unavailable"
	}
	job.audioGen, job.text = g, text
	preview.final = &job
	s.admitClientActivitySpeech(job)
	if preview.ready {
		s.launchClientActivityTail(job, preview)
	}
	return "pending"
}

func (s *voiceService) finishClientActivityPreview(job clientActivityJob) {
	g := job.audioGen
	preview := g.activityPreview
	if s.generation != g || !s.currentClientActivityJob(job.activity, job.media, job.turn, true) {
		if preview.final != nil {
			s.finishClientActivityJob(*preview.final)
		}
		return
	}
	if s.roleTimedOut() {
		s.loseTrainingTimeout()
		return
	}
	if job.err != nil || !validClientActivityPCM(job.audio) {
		s.retireClientActivityOwner(job.activity.definition.publication.peer, true)
		return
	}
	part := clientActivityPart
	s.onProvider(providerFact{kind: factCreated, token: g.token, response: part.item})
	s.onProvider(providerFact{kind: factPCM, token: g.token, response: part.item, part: part, pcm: job.audio})
	if s.generation == g {
		preview.ready = true
		if preview.final != nil {
			s.launchClientActivityTail(*preview.final, preview)
		}
	}
}

func (s *voiceService) launchClientActivityTail(job clientActivityJob, preview *clientActivityPreview) {
	tail := strings.TrimSpace(strings.TrimPrefix(job.text, preview.prefix))
	if tail == "" {
		s.finishClientActivityJob(job)
		return
	}
	s.launchClientActivitySpeech(job, tail, preview.slow)
}

var clientActivityPart = assistantPart{item: "client-activity-output"}
