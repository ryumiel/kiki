package voice

import (
	"context"
	"errors"
	"sync"
	"time"
)

type activityOutputProfile struct {
	kind, role string
}

var errActivityAudioRetired = errors.New("activity audio retired before dispatch")

type activityAudioSession interface {
	generate(context.Context, <-chan struct{}, func() bool, string, string, func(providerFact) bool) (providerFact, error)
	settle(context.Context, providerFact, int) error
	close()
}

func decodeActivityOutputProfiles(raw any) map[string]activityOutputProfile {
	entries, ok := raw.([]any)
	if !ok || len(entries) == 0 || len(entries) > 8 {
		return nil
	}
	profiles := make(map[string]activityOutputProfile, len(entries))
	for _, entry := range entries {
		m, ok := entry.(object)
		if !ok || !fields(m, "id kind role", "") || !isCapabilityID(m["id"]) ||
			!isCapabilityID(m["role"]) || (m["kind"] != "role_voice" && m["kind"] != "model_audio") {
			return nil
		}
		id := m["id"].(string)
		if _, duplicate := profiles[id]; duplicate {
			return nil
		}
		profiles[id] = activityOutputProfile{kind: m["kind"].(string), role: m["role"].(string)}
	}
	return profiles
}

func validOptionalActivityOutputProfile(m object) bool {
	id, present := m["output_profile_id"]
	return !present || isCapabilityID(id)
}

// A lane is scoped to the activity incarnation and declaration. Its single
// holder may use the originating provider session through history settlement.
type clientActivityAudioLane struct {
	gate    chan struct{}
	session activityAudioSession
	failed  bool
}

type clientActivityModelAudio struct {
	stopped     chan struct{}
	settled     chan struct{}
	stopOnce    sync.Once
	settleOnce  sync.Once
	samples     int
	awaitsFence bool // Service event loop only.
}

func (a *clientActivityModelAudio) stop() {
	a.stopOnce.Do(func() { close(a.stopped) })
}

func (a *clientActivityModelAudio) finish(samples int) {
	if samples >= 0 {
		a.stop()
	}
	a.settleOnce.Do(func() {
		a.samples = samples
		close(a.settled)
	})
}

type clientActivityAudioEvent struct {
	job      clientActivityJob
	fact     providerFact
	terminal bool
	err      error
}

func (s *voiceService) beginClientActivityModelAudio(job clientActivityJob, request int, profile, instructions, input string) string {
	if s.config.activityAudio == nil {
		return "unavailable"
	}
	job.modelAudio = &clientActivityModelAudio{stopped: make(chan struct{}), settled: make(chan struct{})}
	if !s.reserveClientActivitySpeech(&job, request) {
		return "busy"
	}
	g := job.audioGen
	g.cancelActivitySpeech = func() {
		if !g.progress.terminal {
			job.modelAudio.stop()
			if !job.modelAudio.awaitsFence {
				job.modelAudio.finish(0)
			}
		}
	}
	a := job.activity
	if a.audioSessions == nil {
		a.audioSessions = make(map[string]*clientActivityAudioLane)
	}
	lane := a.audioSessions[profile]
	if lane == nil {
		lane = &clientActivityAudioLane{gate: make(chan struct{}, 1)}
		a.audioSessions[profile] = lane
	}
	s.admitClientActivitySpeech(job)
	s.launch(func() { s.runClientActivityAudio(lane, job, instructions, input) })
	return "pending"
}

func (s *voiceService) runClientActivityAudio(lane *clientActivityAudioLane, job clientActivityJob, instructions, input string) {
	result := clientActivityAudioEvent{job: job, terminal: true}
	terminalPosted := false
	defer func() {
		if !terminalPosted {
			s.post(s.ctx, result)
		}
	}()
	ctx, cancel := context.WithTimeout(job.activity.ctx, 30*time.Second)
	defer cancel()
	select {
	case lane.gate <- struct{}{}:
		defer func() { <-lane.gate }()
	case <-job.modelAudio.stopped:
		return
	case <-job.media.ctx.Done():
		return
	case <-ctx.Done():
		result.err = ctx.Err()
		return
	}
	select {
	case <-job.modelAudio.stopped:
		return
	default:
	}
	if lane.failed {
		result.err = errRealtime
		return
	}
	if lane.session == nil {
		session, err := s.config.activityAudio(job.activity.ctx)
		if err != nil {
			lane.failed, result.err = true, err
			return
		}
		lane.session = session
		context.AfterFunc(job.activity.ctx, session.close)
	}
	// A General renewal can retire this request while the Activity and
	// its provider session remain usable. Claim only the initial create.
	claim := func() bool {
		select {
		case <-job.modelAudio.stopped:
			return false
		default:
		}
		return ctx.Err() == nil && s.claimClientActivityJob(job.media.ctx, job)
	}
	fact, err := lane.session.generate(ctx, job.modelAudio.stopped, claim, instructions, input, func(fact providerFact) bool {
		return s.post(ctx, clientActivityAudioEvent{job: job, fact: fact})
	})
	if err == errActivityAudioRetired {
		return
	}
	if err != nil {
		lane.failed, result.err = true, err
		lane.session.close()
		return
	}
	result.fact = fact
	terminalPosted = s.post(s.ctx, result)
	if !terminalPosted {
		return
	}
	// The terminal and PCM may arrive before playback. Only the output owner
	// can decide whether to retain, truncate or delete the provider item.
	select {
	case <-job.modelAudio.settled:
	case <-job.activity.ctx.Done():
		return
	}
	if lane.session.settle(job.activity.ctx, fact, job.modelAudio.samples) != nil {
		lane.failed = true
		lane.session.close()
	}
}

func (s *voiceService) receiveClientActivityAudio(e clientActivityAudioEvent) {
	job, g := e.job, e.job.audioGen
	current := s.generation == g && s.currentClientActivityJob(job.activity, job.media, job.turn, true)
	if !e.terminal {
		if current {
			e.fact.token = g.token
			s.onProvider(e.fact)
		}
		return
	}
	p := job.activity.definition.publication.peer
	if _, attached := s.peers[p]; !attached || job.reply["conversation_id"] != s.shared.ID() {
		if !job.modelAudio.awaitsFence {
			job.modelAudio.finish(0)
		}
		return
	}
	job.reply["activity_revision"] = s.activitySnapshot()["activity_revision"]
	job.reply["result"] = "stale"
	failed := false
	if current {
		job.reply["result"] = "unavailable"
		if e.err == nil && e.fact.kind == factTerminal && !e.fact.cancelled && e.fact.response == g.response &&
			g.progress.part.item != "" && e.fact.part == g.progress.part && g.progress.donePart == g.progress.part &&
			!s.activityPlaybackTimedOut() {
			e.fact.token = g.token
			job.reply["output"] = object{"output_id": job.media.peer.output, "transcript": e.fact.text}
			job.reply["result"] = "executed"
			s.onProvider(e.fact)
		} else {
			failed = true
		}
	}
	if job.reply["result"] != "executed" && !job.modelAudio.awaitsFence {
		job.modelAudio.finish(0)
	}
	if err := p.send(job.reply); err != nil {
		s.detach(p)
	} else if failed {
		s.retireClientActivityOwner(p, true)
	}
}
