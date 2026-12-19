package voice

import (
	"slices"
	"strconv"
	"strings"
)

func (s *voiceService) reportClientActivityInterruption(delivery *deliveryState, outputID, samples int) {
	output := delivery.activityOutput
	if output != nil && output.local != nil {
		delivery.activityInterrupted = true
		output.local.settle(false)
		return
	}
	if output == nil || output.activity == nil || output.activity != s.activities.client || delivery.activityPlayed || delivery.activityInterrupted ||
		!slices.Contains(output.activity.definition.publication.peer.activityFeatures, clientActivityOutputFeature) {
		return
	}
	delivery.activityInterrupted = true
	// Preserve the fact's position before the next media event. Its sample
	// count must come from the same settlement as the provider history.
	var pending *clientActivityModelAudio
	if audio := output.modelAudio; audio != nil && audio.awaitsFence {
		select {
		case <-audio.settled:
			samples = audio.samples
		default:
			pending = audio
		}
	}
	peer, err := s.enqueueOwnerFact(output.activity, object{
		"event": "interrupted", "media_epoch": strconv.FormatUint(output.media.id, 10),
		"operation_id": output.media.op.state.id, "turn": strconv.FormatUint(output.turn, 10),
		"request_id": output.request, "output_id": outputID, "samples": samples,
	}, pending)
	if err != nil {
		// Retirement can call this while the event loop is replacing an
		// epoch. Let the connection's read/write completion own detachment.
		s.closeConnection(peer.conn)
	}
}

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
	if a.publicModel != job.publicModel || !s.currentModelLease(job) ||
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
	if s.activityPlaybackTimedOut() || job.err != nil || !validClientActivityPCM(job.audio) {
		if preview.final != nil {
			final := *preview.final
			final.err = errTrainingVoice
			s.finishClientActivityJob(final)
		} else {
			s.retireClientActivityOwner(job.activity.definition.publication.peer, true)
		}
		return
	}
	part := clientActivityPart
	s.onProvider(providerFact{kind: factCreated, token: g.token, response: part.item})
	s.admitClientActivitySpeech(job)
	s.onProvider(providerFact{kind: factPCM, token: g.token, response: part.item, part: part, pcm: job.audio})
	if s.generation == g {
		preview.ready = true
		if preview.final != nil {
			s.launchClientActivityTail(*preview.final, preview)
		}
	} else if preview.final != nil {
		s.finishClientActivityJob(*preview.final)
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
