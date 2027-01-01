package voice

import (
	"bytes"
	"context"
	"encoding/json"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/runloop"
)

const (
	clientActivityOwnerFeature      = "client-activity-owner/1"
	clientActivityObserverFeature   = "client-activity-observer/1"
	clientActivityOutputFeature     = "client-activity-output/1"
	clientActivityModelAudioFeature = "client-activity-model-audio/1"
)

// The service event loop owns this binding. Jobs receive only an immutable
// media identity and post their outcome back to the loop.
type clientActivityMedia struct {
	op    *voiceOperation
	peer  *voiceAttachment
	epoch *deliveryEpoch
	id    uint64
	ctx   context.Context
	stop  context.CancelFunc
}

// Primary and advisory requests can run concurrently with speech. Neither
// replaces the active audio admission or the other lane.
type clientActivityModelLease struct {
	ctx      context.Context
	stop     context.CancelFunc
	owner    *runloop.Request
	dispatch providerDispatch
}

func (m *clientActivityModelLease) cancel() {
	m.owner.Cancel()
	m.stop()
}

func (a *clientActivity) retireModels() {
	for i, m := range a.modelJobs {
		if m != nil {
			m.cancel()
			a.modelJobs[i] = nil
		}
	}
	a.publicModel, a.publicModelComplete = 0, false
}

func (s *voiceService) currentModelLease(job clientActivityJob) bool {
	m := job.modelLease
	return m != nil && job.activity.modelJobs[job.modelLane] == m && m.owner.Conversation() == s.shared.ID() && m.owner.Live()
}

type clientActivityJob struct {
	decide      func(context.Context) (*primaryDecision, error)
	decision    *primaryDecision
	memory      *memoryScope
	local       *activityReply
	activity    *clientActivity
	media       clientActivityMedia
	turn        uint64
	reply       object
	result      object
	audio       []byte
	text        string
	audioGen    *generation
	modelLane   int
	modelLease  *clientActivityModelLease
	publicModel int
	role        string
	voice       string
	modelAudio  *clientActivityModelAudio
	err         error
}

type clientActivityOutput struct {
	local      *activityReply
	activity   *clientActivity
	media      clientActivityMedia
	turn       uint64
	request    int
	role       string
	modelAudio *clientActivityModelAudio
	transcript object
}

// The writer can lose a required binding after the service has queued
// its final frame. Report only that observation, never an ordinary stop.
type activityOutputLost struct {
	state   *deliveryState
	binding *activityBinding
}

func (*activityOutputLost) Error() string { return errInstructionRead.Error() }

func (d *deliveryState) authorizeActivityWrite() (bool, *activityOutputLost) {
	o := d.activityOutput
	if o == nil {
		return true, nil
	}
	r := o.local
	if r == nil {
		return o.activity.ownerAuthorized(), nil
	}
	if !r.admitted() {
		return false, nil
	}
	b := r.guidance.current.Load()
	if b.valid() {
		return true, nil
	}
	if b.requiredFailure(r.ctx) == errInstructionRead {
		return false, &activityOutputLost{d, b}
	}
	return false, nil
}

func (s *voiceService) allowActivityCompletion(d *deliveryState) bool {
	ok, lost := d.authorizeActivityWrite()
	if lost != nil {
		s.post(s.ctx, lost)
	}
	return ok
}

func (s *voiceService) retireLostActivityOutput(lost *activityOutputLost) {
	d := lost.state
	o := d.activityOutput
	p, r := o.media.peer, o.local
	if s.current != p || p.delivery != d || p.output == 0 || p.epoch != d.mediaEpoch ||
		d.activityInterrupted || d.activityPlayed || !s.ownsAdmission(r.request, p) ||
		r.guidance.current.Load() != lost.binding {
		return
	}
	if l := s.lessonMaterials; l != nil && &l.guidance == r.guidance {
		s.withdrawLesson(l, errInstructionRead)
	}
}

func (a *clientActivity) ownerAuthorized() bool {
	owner := a.definition.publication.peer
	return a.ctx.Err() == nil && owner.capabilityEnrollment.active() && !pairingRevoked(owner.conn)
}

type clientActivityModel func(context.Context, int, string, string, object, func(string) bool) (object, error)
type clientActivitySpeech func(context.Context, string, bool) ([]byte, error)

func (s *voiceService) supportsClientActivityOwner() bool {
	return s.config.activityModel != nil && s.config.activitySpeech != nil && !s.config.respondsOnCommit &&
		(s.config.immediate == nil || s.config.activityFixtureTranscript != nil)
}

func (s *voiceService) ownerFact(a *clientActivity, fact object) {
	if p, err := s.enqueueOwnerFact(a, fact, nil); err != nil {
		s.detach(p)
	}
}

func (s *voiceService) enqueueOwnerFact(a *clientActivity, fact object, position *clientActivityModelAudio) (*voiceAttachment, error) {
	p := a.definition.publication.peer
	if _, attached := s.peers[p]; !attached || p.publication != a.definition.publication || !p.clientActivityAccess() {
		return p, nil
	}
	fact["type"] = "client_activity_fact"
	fact["conversation_id"] = s.shared.ID()
	fact["incarnation"] = a.incarnation
	if position != nil {
		return p, p.enqueue(deliveryItem{message: fact, activityPosition: position})
	}
	return p, p.send(fact)
}

func (s *voiceService) drivenActivity() *clientActivity {
	a := s.activities.client
	if a != nil && a.definition.driven && a.incarnation != "" {
		return a
	}
	return nil
}

func (s *voiceService) syncClientActivityMedia() {
	a := s.drivenActivity()
	if a == nil {
		return
	}
	var next clientActivityMedia
	if p, op := s.current, s.operation; p != nil && op != nil && op.activityOwner == a && p.ready &&
		p.mediaOwner && !p.epoch.revoked.Load() && op.provider != nil {
		next.op, next.peer, next.epoch = op, p, p.epoch
	}
	m := a.media
	if m.op == next.op && m.peer == next.peer && m.epoch == next.epoch {
		return
	}
	if m.stop != nil {
		m.stop()
	}
	next.id = m.id + 1
	if next.op != nil {
		next.ctx, next.stop = context.WithCancel(a.ctx)
	}
	a.media, a.ownerTurn, a.ownerCapture = next, 0, false
	a.retireModels()
	fact := object{"event": "media", "media_epoch": strconv.FormatUint(next.id, 10)}
	if next.op != nil {
		fact["operation_id"] = next.op.state.id
	}
	s.ownerFact(a, fact)
}

func (s *voiceService) fenceClientActivityCapture(p *voiceAttachment) {
	a := s.activities.client
	if a == nil || !a.definition.driven || a.media.peer != p || a.media.epoch != p.epoch {
		return
	}
	a.ownerCapture = true
	a.publicModel, a.publicModelComplete = 0, false
	if primary := a.modelJobs[0]; primary != nil {
		primary.cancel()
		a.modelJobs[0] = nil
	}
}

func (s *voiceService) ownerTurnFinal(g *generation, text string) bool {
	if g == nil || g.clientTurn == nil || !g.clientTurn.activity.definition.driven {
		return false
	}
	a := g.clientTurn.activity
	if s.activities.client != a || a.media.op != s.operation || a.media.epoch != g.epoch ||
		a.media.peer != g.origin || g.epoch.revoked.Load() {
		s.finishGeneration()
		return true
	}
	a.ownerTurn, a.ownerCapture = g.token, false
	s.finishGeneration()
	s.ownerFact(a, object{
		"event": "turn", "media_epoch": strconv.FormatUint(a.media.id, 10),
		"operation_id": a.media.op.state.id, "turn": strconv.FormatUint(g.token, 10), "text": boundedActivityTranscript(text),
	})
	return true
}

// The wire limit covers Unicode, including JSON escaping in the enclosing frame.
func boundedActivityTranscript(text string) string {
	if len(text) <= 6000 {
		return text
	}
	return "" // Do not grade a truncated transmission.
}

func validActivityOwnerTask(m object, started string) bool {
	base := started + " operation_id media_epoch turn"
	if !operation(m["incarnation"]) || !operation(m["operation_id"]) || relayWireID(m["media_epoch"]) == 0 ||
		strconv.FormatUint(relayWireID(m["media_epoch"]), 10) != m["media_epoch"] ||
		strconv.FormatUint(relayWireID(m["turn"]), 10) != m["turn"] {
		return false
	}
	switch m["op"] {
	case "model_audio":
		return fields(m, base+" output_profile_id instructions input", "") &&
			isCapabilityID(m["output_profile_id"]) && activityTaskText(m["instructions"], 8000) && activityTaskText(m["input"], 16000)
	case "model":
		tool, ok := m["schema"].(object)
		_, public := m["public_output"]
		return fields(m, base+" lane instructions input schema", "public_output") &&
			(!public || m["public_output"] == true && m["lane"] == "primary") &&
			(m["lane"] == "primary" || m["lane"] == "advisory") && activityTaskText(m["instructions"], 8000) && activityTaskText(m["input"], 16000) &&
			ok && validActivityTaskSchema(tool)
	case "fault":
		return fields(m, base, "")
	case "speak":
		_, slow := m["slow"].(bool)
		return fields(m, base+" text slow", "output_profile_id") && validOptionalActivityOutputProfile(m) && slow && activityTaskText(m["text"], 6400)
	case "preview":
		_, slow := m["slow"].(bool)
		return fields(m, base+" text slow model_request_id", "output_profile_id") && validOptionalActivityOutputProfile(m) && slow && activityTaskText(m["text"], 6400) &&
			integer(m["model_request_id"], 1, maxID)
	case "finalize":
		return fields(m, base+" text preview_request_id", "") && activityTaskText(m["text"], 6400) &&
			integer(m["preview_request_id"], 1, maxID)
	}
	return false
}

func validActivityTaskSchema(tool object) bool {
	properties, ok := tool["properties"].(object)
	return tool["type"] == "object" && ok && len(properties) <= 16
}

func activityTaskText(raw any, limit int) bool {
	text, ok := raw.(string)
	return ok && len(text) <= limit && strings.TrimSpace(text) != ""
}

func (s *voiceService) beginClientActivityJob(a *clientActivity, m, reply object) string {
	media := a.media
	turn := relayWireID(m["turn"])
	if !a.definition.driven || media.op == nil || m["operation_id"] != media.op.state.id ||
		relayWireID(m["media_epoch"]) != media.id || a.ownerCapture || a.ownerTurn != turn ||
		media.peer != s.current || media.epoch != s.current.epoch || media.epoch.revoked.Load() {
		return "stale"
	}
	// Request IDs are monotonic on each attachment. A repeat never creates
	// another effect, including after a new activity Start.
	owner := a.definition.publication.peer
	if (m["public_output"] == true || m["op"] == "preview" || m["op"] == "finalize") &&
		!slices.Contains(owner.activityFeatures, clientActivityOutputFeature) {
		return "unavailable"
	}
	request := int(m["request_id"].(float64))
	if request <= owner.lastOwnerTask {
		return "stale"
	}
	owner.lastOwnerTask = request
	if m["op"] == "fault" {
		s.retireClientActivityOwner(owner, true)
		return "ok"
	}
	job := clientActivityJob{activity: a, media: media, turn: turn, reply: reply}
	profileID, hasProfile := m["output_profile_id"].(string)
	profile := a.definition.profiles[profileID]
	if hasProfile {
		expected := "role_voice"
		if m["op"] == "model_audio" {
			expected = "model_audio"
		}
		if !slices.Contains(owner.activityFeatures, clientActivityModelAudioFeature) || profile.kind != expected {
			return "unavailable"
		}
		job.role = profile.role
	} else if len(a.definition.profiles) != 0 && (m["op"] == "speak" || m["op"] == "preview") {
		return "unavailable"
	}
	switch m["op"] {
	case "model_audio":
		return s.beginClientActivityModelAudio(job, request, profileID, m["instructions"].(string), m["input"].(string))
	case "model":
		if m["lane"] == "advisory" {
			job.modelLane = 1
		}
		if turn == 0 || a.modelJobs[job.modelLane] != nil {
			return "unavailable"
		}
		s.leaseActivityModel(&job, media.ctx, uint64(request))
		a.modelJobs[job.modelLane] = job.modelLease
		if m["public_output"] == true {
			job.publicModel = request
			a.publicModel, a.publicModelComplete = request, false
		}
		input, instructions, schema := m["input"].(string), m["instructions"].(string), m["schema"].(object)
		s.launchActivityModel(job, instructions, input, schema)
	case "speak", "preview":
		if m["op"] == "preview" && a.publicModel != int(m["model_request_id"].(float64)) {
			return "stale"
		}
		if !s.reserveClientActivitySpeech(&job, request) {
			return "unavailable"
		}
		job.text = m["text"].(string)
		slow := m["slow"].(bool)
		if m["op"] == "preview" {
			job.audioGen.activityPreview = &clientActivityPreview{model: a.publicModel, prefix: job.text, slow: slow}
			job.reply = nil
			s.launchClientActivitySpeech(job, job.text, slow)
			return "ok"
		}
		s.admitClientActivitySpeech(job)
		s.launchClientActivitySpeech(job, job.text, slow)
	case "finalize":
		return s.finalizeClientActivityPreview(job, int(m["preview_request_id"].(float64)), m["text"].(string))
	}
	return "pending"
}

func (s *voiceService) reserveClientActivitySpeech(job *clientActivityJob, request int) bool {
	a, media, turn := job.activity, job.media, job.turn
	p := media.peer
	if s.operation != nil && s.operation.awaitingReceipt() || a != nil && a.spokenTurn == turn && a.spokenMedia == media.id ||
		s.generation != nil || p.output != 0 || p.input != 0 || s.input != nil || s.admissionBlocked() {
		return false
	}
	s.nextToken++
	var g *generation
	if job.local != nil {
		if !s.ownsAdmission(job.local.request, p) || !job.local.live() {
			return false
		}
		g = s.newGeneration(job.local.request, s.nextToken)
		// Local synthesis creates no item in the realtime provider.
		g.outsideConversation = true
		// An isolated reply may have no lookup dependencies, even when
		// the Realtime conversation retains an earlier General result.
		g.memoryContext = job.memory
	} else {
		a.spokenTurn, a.spokenMedia = turn, media.id
		g = s.reserveGeneration(s.nextToken, p)
	}
	job.audioGen = g
	g.clientTurn = s.clientActivityTurn(p)
	g.createDispatch = g.newDispatch()
	g.stop()
	g.deadline, g.stop = s.deadline(32 * time.Second)
	g.activityOutput = &clientActivityOutput{local: job.local, activity: a, media: media, turn: turn, request: request, role: job.role, modelAudio: job.modelAudio}
	s.startActivityPlaybackDeadline(media.op)
	return true
}

func (s *voiceService) admitClientActivitySpeech(job clientActivityJob) {
	s.ownerFact(job.activity, object{"event": "speech_admitted", "media_epoch": strconv.FormatUint(job.media.id, 10),
		"operation_id": job.media.op.state.id, "turn": strconv.FormatUint(job.turn, 10), "request_id": job.audioGen.activityOutput.request})
}

// Keep the original source checks available to the adapter after setup
// or a synthesis queue wait. Only local Activity jobs carry this binding.
type activitySourceKey struct{}

func (job clientActivityJob) sourceContext(ctx context.Context) context.Context {
	if job.local == nil {
		return ctx
	}
	return context.WithValue(ctx, activitySourceKey{}, job.local)
}
func activitySourcesValid(ctx context.Context) bool {
	r, _ := ctx.Value(activitySourceKey{}).(*activityReply)
	return r == nil || r.live() && r.memory.valid()
}

func (s *voiceService) launchClientActivitySpeech(job clientActivityJob, text string, slow bool) {
	ctx, cancel := context.WithTimeout(job.media.ctx, 30*time.Second)
	// A preview and its tail are distinct synthesis calls.
	if job.audioGen.createDispatch.started() {
		job.audioGen.createDispatch = job.audioGen.newDispatch()
	}
	job.audioGen.cancelActivitySpeech = cancel
	s.launch(func() {
		defer cancel()
		if s.claimClientActivityJob(ctx, job) {
			speechCtx := job.sourceContext(ctx)
			if job.local != nil && job.voice == "instructor" {
				speechCtx = context.WithValue(speechCtx, instructorVoiceKey{}, true)
			}
			job.audio, job.err = s.config.activitySpeech(speechCtx, text, slow)
		}
		s.post(s.ctx, job)
	})
}

// Claim the adapter dispatch against both owner retirement and media revocation.
// The adapter uses the canceled job context if retirement follows the claim.
func (s *voiceService) claimClientActivityJob(ctx context.Context, job clientActivityJob) bool {
	if before := s.config.beforeActivityDispatch; before != nil {
		before()
	}
	for {
		// A local model or speech job can wait behind another request or
		// a lesson reload. Recheck its source immediately before dispatch.
		if !job.memory.valid() {
			return false
		}
		claimed, changed := job.tryClaim(ctx)
		if changed == nil {
			return claimed
		}
		// Only this worker waits. Drop all claim locks and keep the
		// original job's deadline and cancellation while the loader runs.
		select {
		case <-ctx.Done():
			return false
		case <-changed:
		}
	}
}

func (job clientActivityJob) tryClaim(ctx context.Context) (bool, <-chan struct{}) {
	a := job.activity
	if a != nil {
		a.mu.Lock()
		defer a.mu.Unlock()
	}
	e := &job.media.epoch.revoked
	e.claimMu.Lock()
	defer e.claimMu.Unlock()
	if ctx.Err() != nil || e.Load() || a != nil && !a.ownerAuthorized() {
		return false, nil
	}
	if r := job.local; r != nil {
		b := r.guidance.current.Load()
		if !b.valid() {
			if b.pending() || b != r.guidance.current.Load() {
				return false, b.changed
			}
			return false, nil
		}
		if ctx.Err() != nil || !r.admitted() {
			return false, nil
		}
	}
	if job.modelLease != nil {
		if r := job.local; r != nil && r.request != nil {
			// The lease has its own owner. Order only the short transition
			// against cancellation of the original public admission too.
			return r.request.Claim(job.modelLease.dispatch.start), nil
		}
		return job.modelLease.dispatch.start(), nil
	}
	return job.audioGen != nil && job.audioGen.createDispatch.start(), nil
}

func (s *voiceService) currentClientActivityJob(a *clientActivity, m clientActivityMedia, turn uint64, exactTurn bool) bool {
	return s.activities.client == a && m.op != nil && m.op == s.operation &&
		m.peer == s.current && m.epoch == m.peer.epoch && !m.epoch.revoked.Load() &&
		a.media.id == m.id && (!exactTurn || (!a.ownerCapture && a.ownerTurn == turn)) &&
		a.ownerAuthorized()
}

func (s *voiceService) finishClientActivityJob(job clientActivityJob) {
	if job.local != nil {
		s.finishActivityReply(job)
		return
	}
	if job.reply == nil {
		s.finishClientActivityPreview(job)
		return
	}
	a := job.activity
	modelCurrent := job.modelLease == nil || s.currentModelLease(job)
	if job.modelLease != nil && modelCurrent {
		a.modelJobs[job.modelLane] = nil
		job.modelLease.cancel()
	}
	p := a.definition.publication.peer
	if _, attached := s.peers[p]; !attached || !p.clientActivityAccess() {
		return
	}
	reply := job.reply
	reply["activity_revision"] = s.activitySnapshot()["activity_revision"]
	reply["result"] = "stale"
	failedSpeech := false
	if reply["conversation_id"] != s.shared.ID() {
		return
	}
	if modelCurrent && s.currentClientActivityJob(a, job.media, job.turn, job.audioGen != nil || job.publicModel != 0) {
		reply["result"] = "unavailable"
		if job.audioGen == nil {
			raw, err := json.Marshal(job.result)
			if job.err == nil && job.result != nil && err == nil && len(raw) <= maxActivityResultBytes {
				reply["result"], reply["output"] = "executed", job.result
			}
			if job.publicModel != 0 && a.publicModel == job.publicModel {
				a.publicModelComplete = reply["result"] == "executed"
				if !a.publicModelComplete {
					a.publicModel = 0
					failedSpeech = s.generation != nil && s.generation.activityPreview != nil &&
						s.generation.activityPreview.model == job.publicModel
				}
			}
		} else if s.generation == job.audioGen {
			if s.activityPlaybackTimedOut() {
				s.loseReason(s.operation.activityPlaybackFailureReason())
			} else if job.err == nil && validClientActivityOutput(job) {
				s.deliverActivitySpeech(job)
			} else {
				s.finishGeneration()
				failedSpeech = true
			}
		}
	}
	if err := p.send(reply); err != nil {
		s.detach(p)
	} else if failedSpeech {
		s.retireClientActivityOwner(p, true)
	}
}

func validClientActivityPCM(pcm []byte) bool {
	return len(pcm) > 0 && len(pcm) <= maxRolePCM && len(pcm)%2 == 0 && len(bytes.Trim(pcm, "\x00")) != 0
}

func validClientActivityOutput(job clientActivityJob) bool {
	if preview := job.audioGen.activityPreview; preview != nil {
		if strings.TrimSpace(strings.TrimPrefix(job.text, preview.prefix)) == "" {
			return preview.ready && len(job.audio) == 0
		}
		return preview.ready && validClientActivityPCM(job.audio) &&
			len(job.audio) <= maxRolePCM-2*job.media.peer.outputSamples
	}
	return validClientActivityPCM(job.audio)
}

func (s *voiceService) clientActivityDrained(p *voiceAttachment) {
	d := p.delivery
	if d == nil || d.activityOutput == nil || d.activityPlayed || !d.complete.Load() || !d.itemVerified || p.output == 0 {
		return
	}
	o := d.activityOutput
	if o.local != nil {
		if !s.ownsAdmission(o.local.request, p) || d.activityInterrupted {
			return
		}
	} else if !s.currentClientActivityJob(o.activity, o.media, o.turn, true) {
		return
	}
	d.frames.Lock()
	sent := d.sent
	d.frames.Unlock()
	if sent <= 0 || sent != p.played || sent != p.outputSamples {
		return
	}
	d.activityPlayed = true
	if o.modelAudio != nil {
		o.modelAudio.finish(-1)
	}
	s.stopActivityPlaybackTimer(o.media.op)
	p.rememberEndedPlayback()
	o.media.op.interrupt.rememberRetiredPlayback(p.output)
	if o.local != nil {
		s.settleActivityReply(o.local)
		return
	}
	s.ownerFact(o.activity, object{
		"event": "played", "media_epoch": strconv.FormatUint(o.media.id, 10),
		"operation_id": o.media.op.state.id, "turn": strconv.FormatUint(o.turn, 10),
		"request_id": o.request, "output_id": p.output, "samples": sent,
	})
	if o.transcript != nil {
		// Playback confirms delivery, not permission to reuse a live briefing.
		s.publishMemoryRecord(o.transcript, o.media.op.memoryContext)
	}
}

func (s *voiceService) leaseActivityModel(job *clientActivityJob, parent context.Context, request uint64) {
	leaseCtx, cancel := context.WithCancel(parent)
	job.modelLease = &clientActivityModelLease{ctx: leaseCtx, stop: cancel, owner: runloop.Start(s.scopeFor(request, job.media.peer))}
	job.modelLease.dispatch.delivery.Bind(job.modelLease.owner)

}

func (s *voiceService) launchActivityModel(job clientActivityJob, instructions, input string, schema object) {
	s.launch(func() {
		ctx, cancel := context.WithTimeout(job.modelLease.ctx, 30*time.Second)
		defer cancel()
		if s.claimClientActivityJob(ctx, job) {
			var publish func(string) bool
			if job.publicModel != 0 {
				// Keep the callback independent of the mutable result fields.
				identity := job
				publish = func(delta string) bool {
					return ctx.Err() == nil && s.post(ctx, clientActivityModelDelta{identity, delta})
				}
			}
			if job.decide != nil {
				job.decision, job.err = job.decide(job.sourceContext(ctx))
				if job.decision != nil {
					job.result = job.decision.result
				}
			} else {
				job.result, job.err = s.config.activityModel(job.sourceContext(ctx), job.modelLane, instructions, input, schema, publish)
			}
		}
		if job.local != nil && ctx.Err() != nil {
			job.err = ctx.Err()
		}
		s.post(s.ctx, job)
	})
}

func (s *voiceService) deliverActivitySpeech(job clientActivityJob) {
	g := job.audioGen
	part := clientActivityPart
	if g.activityPreview == nil {
		s.onProvider(providerFact{kind: factCreated, token: g.token, response: part.item})
	}
	if len(job.audio) != 0 {
		s.onProvider(providerFact{kind: factPCM, token: g.token, response: part.item, part: part, pcm: job.audio})
	}
	if s.generation == g {
		output := job.media.peer.output
		s.onProvider(providerFact{kind: factPartDone, token: g.token, response: part.item, part: part})
		s.onProvider(providerFact{kind: factTerminal, token: g.token, response: part.item, part: part, text: job.text})
		if job.reply != nil {
			job.reply["result"], job.reply["output"] = "executed", object{"output_id": output}
		}
	}
}
