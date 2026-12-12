package voice

import (
	"errors"
	"io"
	"net"
	"slices"
	"time"
)

const correctionTimeout = time.Second
const maxHistoryEdits = 64
const maxRetiredPlayback = 64
const maxRejectedHealthRequests = 8

// The service owns these records. Only dispatch arbitration is shared with the
// provider writer. A healthy socket, a settled generation and a fenced device
// writer each supply different evidence.
type interruptionState struct {
	current         *outputCorrection
	waiting         *waitingUtterance
	writes          map[providerActionID]*providerDispatch
	history         map[historyEdit]*outputCorrection
	retiredHistory  map[historyEdit]struct{}
	retiredPlayback []int // Published output IDs for the operation's current attachment.
	needsHealth     bool
	probe           *providerDispatch
	probingRequest  *waitingUtterance
	lastWrite       providerActionID
}

type outputCorrection struct {
	dcsRetirement      *dcsOutputRetirement
	origin             *voiceAttachment
	epoch              *deliveryEpoch
	delivery           *deliveryState
	output             int
	report             stopReport
	part               assistantPart
	previousPlayed     int
	publisherStopLimit int

	fenced, resolved, consumed                                bool
	confirmed, lateConfirmed                                  bool
	editSettled, editWritten, editReceived, editCausalReceipt bool
	editUnavailable                                           bool
	edit                                                      providerAction
	cutoff                                                    inputCutoff
	timer                                                     <-chan time.Time
	stopTimer                                                 func()
}

type pendingPlaybackPublication struct {
	operation *voiceOperation
	delivery  *deliveryState
	output    int
}

func (p *pendingPlaybackPublication) written() bool {
	p.delivery.frames.Lock()
	defer p.delivery.frames.Unlock()
	return p.delivery.sent > 0
}

// A claimed frame may already be visible to the peer even though the
// writer has not yet recorded the result. This is not publication evidence.
func (p *pendingPlaybackPublication) claimedOrWritten() bool {
	p.delivery.frames.Lock()
	defer p.delivery.frames.Unlock()
	return p.delivery.sent > 0 || p.delivery.inFlightEnd > 0
}

type stopReport struct {
	output  int
	samples int
	delete  bool
}

type waitingUtterance struct {
	origin            *voiceAttachment
	epoch             *deliveryEpoch
	command           command
	correction        *outputCorrection
	dcsStart          *coreContext
	sharedFlightStart *relayAdmission
}

func (s *voiceService) waitingInput(p *voiceAttachment, c command, correction *outputCorrection) *waitingUtterance {
	w := &waitingUtterance{origin: p, epoch: p.epoch, command: c, correction: correction}
	if current := s.operation.dcsCurrent; current != nil && current.Usable() {
		w.dcsStart = current
	}
	if p.shared {
		w.sharedFlightStart = s.selectedFlightBinding()
	}
	return w
}

type interruptionWriteResult struct {
	op     *voiceOperation
	action providerAction
	err    error
}

type correctionObservation struct {
	output                           int
	fenced, confirmed, confirmedLate bool
	resolved                         bool
}

func (s *voiceService) handleInterruption(p *voiceAttachment, c command) (bool, error) {
	op := s.operation
	if op == nil || op.writes == nil {
		return false, nil
	}
	state := &op.interrupt
	start := c.kind == "utterance_start"
	if start && p.retireAfterBusy == op {
		// The final busy is already queued. Admit no other voice request
		// while its write settles, but let End and provider loss run normally.
		return true, nil
	}
	if !start && c.data["state"] != "aborted" {
		output := c.num("output_id")
		if slices.Contains(state.retiredPlayback, output) {
			return true, nil
		}
		for epoch, peer := range s.fences {
			pending := epoch.retiredPlayback
			if peer == p && pending != nil && pending.operation == op && pending.output == output {
				if pending.delivery.activityOutput != nil {
					return pending.claimedOrWritten(), nil
				}
				return pending.written(), nil
			}
		}
		return false, nil
	}
	m := c.data["interruption"].(map[string]any)
	if start && m["kind"] == "none" && !state.blocksInput() {
		g := s.generation
		candidate := (g != nil && g.activityOutput != nil && p.output == 0 && g.origin == p) ||
			(p.output != 0 && p.delivery != nil && p.delivery.activityOutput != nil)
		if candidate {
			if !p.ready || p.input != 0 || s.input != nil || c.data["context"] != nil {
				return true, p.reply(c, "not_ready", "media_not_ready")
			}
			id := c.num("utterance_id")
			if id < s.state.nextInput {
				return true, p.reply(c, "stale", "utterance_stale")
			}
			if id == maxID {
				return true, p.reply(c, "capacity", "utterance_capacity")
			}
			if p.output != 0 {
				d := p.delivery
				d.frames.Lock()
				if d.sent > 0 {
					d.frames.Unlock()
					return false, nil
				}
				p.epoch.revoked.Store(true)
				claimed := d.inFlightEnd > 0
				if claimed {
					p.epoch.retiredPlayback = &pendingPlaybackPublication{operation: op, delivery: d, output: p.output}
				}
				s.stopActivityPlaybackTimer(op)
				d.frames.Unlock()
				if audio := d.activityOutput.modelAudio; audio != nil {
					audio.finish(0)
					s.reportClientActivityInterruption(d, p.output, 0)
				}
				if claimed {
					abort := object{"type": "output_abort", "operation_id": p.id(), "output_id": p.output, "reason": "interrupted"}
					if err := p.enqueue(deliveryItem{message: abort, abort: d}); err != nil {
						return true, err
					}
				}
				p.retirePlayback()
			}
			if err := s.revokeDelivery(p); err != nil {
				return true, err
			}
			state.waiting = s.waitingInput(p, c, nil)
			return true, nil
		}
		return false, nil
	}
	if !p.ready {
		return true, nil
	}
	if start {
		if _, rejected := p.rejectedHealthRequests[c.num("request_id")]; rejected {
			return true, nil
		}
		if w := state.waiting; w != nil && w.origin == p && c.num("request_id") == w.command.num("request_id") {
			// The waiting request owns its single reply until it settles.
			return true, nil
		}
		if routing, _ := c.data["context"].(map[string]any); routing != nil {
			if routing["recipient_class"] != nil && (p.dcs != nil || p.mode == "general") {
				return true, p.reply(c, "busy", "media_active")
			}
			if p.dcs == nil && (p.mode != "general" || m["kind"] == "none" || !directTX4Context(routing)) {
				return true, p.reply(c, "not_ready", "unsupported_turn")
			}
		}
		id := c.num("utterance_id")
		if id < s.state.nextInput {
			return true, p.reply(c, "stale", "utterance_stale")
		}
		if id == maxID {
			return true, p.reply(c, "capacity", "utterance_capacity")
		}
	}
	reply := func(result, reason string) (bool, error) {
		if start {
			return true, p.reply(c, result, reason)
		}
		return true, nil
	}
	if p.input != 0 || s.input != nil || len(s.retiring) != 0 {
		return reply("busy", "media_active")
	}
	prior := state.current
	// When the publisher closed, the receiver no longer has an output to
	// name. Join the pending correction exactly like a repeated stop report.
	if start && m["kind"] == "none" && prior != nil && !prior.consumed && prior.origin == p && prior.delivery.character != nil && state.waiting == nil {
		state.waiting = s.waitingInput(p, c, prior)
		return true, nil
	}
	if start && m["kind"] == "none" {
		if state.waiting != nil || p.output != 0 || s.generation != nil ||
			len(s.fences) != 0 || (prior != nil && !prior.consumed) {
			return reply("busy", "media_active")
		}
		state.waiting = s.waitingInput(p, c, nil)
		return true, nil
	}
	report := stopReport{output: int(m["output_id"].(float64)), delete: m["kind"] == "position_unavailable"}
	if !report.delete {
		report.samples = int(m["played_samples"].(float64))
	}
	if prior != nil && report.output == prior.output {
		// The publisher can fail after the owner samples its cursor but
		// before PTT reaches Rio. Admit that first press without revising
		// the correction already committed at the last reported position.
		if start && prior.origin == p && !prior.consumed && state.waiting == nil &&
			prior.publisherStopLimit > 0 && !report.delete && report.samples >= prior.previousPlayed &&
			report.samples <= prior.publisherStopLimit {
			state.waiting = s.waitingInput(p, c, prior)
			return true, nil
		}
		if prior.report != report {
			return reply("invalid", "interruption_conflict")
		}
		if !start {
			return true, nil
		}
		if prior.consumed || prior.origin != p {
			return reply("stale", "output_stale")
		}
		if state.waiting != nil {
			return reply("busy", "media_active")
		}
		state.waiting = s.waitingInput(p, c, prior)
		return true, nil
	}
	if p.output != report.output || p.delivery == nil {
		return reply("stale", "output_stale")
	}
	if g := s.generation; (g != nil && g.token != p.delivery.token) ||
		state.waiting != nil || len(s.fences) != 0 || (prior != nil && !prior.consumed) {
		return reply("busy", "media_active")
	}
	delivery := p.delivery
	published, inFlight, valid := delivery.interruptAt(p.epoch, p.played, report)
	if !valid {
		return reply("invalid", "invalid_playback_position")
	}
	if delivery.activityOutput != nil {
		s.stopActivityPlaybackTimer(op)
	}
	if published {
		state.rememberRetiredPlayback(p.output)
	} else if inFlight {
		// Keep only a candidate until the writer records a successful frame.
		// Readiness changes can discard the correction before this fence.
		p.epoch.retiredPlayback = &pendingPlaybackPublication{operation: op, delivery: delivery, output: p.output}
	}
	correction := &outputCorrection{
		origin: p, epoch: p.epoch, delivery: delivery, output: p.output,
		report: report, previousPlayed: p.played,
	}
	if !start && delivery.character != nil && p.epoch.character == nil {
		delivery.frames.Lock()
		correction.publisherStopLimit = max(delivery.sent, delivery.inFlightEnd)
		delivery.frames.Unlock()
	}
	if delivery.itemVerified && delivery.activityOutput == nil {
		correction.part = delivery.part
	}
	if output := delivery.activityOutput; output != nil && output.modelAudio != nil {
		output.modelAudio.awaitsFence = true
		output.modelAudio.stop()
	} else {
		s.reportClientActivityInterruption(delivery, report.output, report.samples)
	}
	state.current = correction
	s.observeCorrection(correction)
	s.prepareDCSExplicitCorrection(correction)
	// Retire this output's writer while preserving the authorized V2 peer.
	var keep *characterSession
	if session := p.epoch.character; session != nil && session.persistent {
		keep, p.epoch.character = session, nil
		if delivery.character == keep {
			keep.retired.Store(int64(p.output))
			keep.phase = "cancelling"
			keep.submit(object{"type": "cancel", "operation_id": p.id(), "output_id": p.output})
		}
	}
	p.retirePlayback()
	s.retirePilot()
	if err := s.revokeDelivery(p); err != nil {
		if keep != nil {
			keep.cancel()
		}
		return true, err
	}
	p.epoch.character = keep
	if start {
		state.waiting = s.waitingInput(p, c, correction)
	}
	return true, nil
}

func (state *interruptionState) rememberRetiredPlayback(output int) {
	ids := state.retiredPlayback
	if len(ids) > 0 && ids[len(ids)-1] == output {
		return
	}
	// An evicted ID has no retained publication evidence and follows normal
	// playback validation, just like an unrecognized ID.
	if len(ids) == maxRetiredPlayback {
		copy(ids, ids[1:])
		ids = ids[:len(ids)-1]
	}
	state.retiredPlayback = append(ids, output)
}

func (s *voiceService) settlePlaybackPublication(peer *voiceAttachment, epoch *deliveryEpoch) {
	pending := epoch.retiredPlayback
	epoch.retiredPlayback = nil
	if pending != nil && peer != nil && peer == s.current && pending.operation == s.operation && pending.written() {
		pending.operation.interrupt.rememberRetiredPlayback(pending.output)
	}
}

func (state *interruptionState) blocksInput() bool {
	return state.waiting != nil || state.needsHealth || len(state.writes) != 0 ||
		(state.current != nil && !state.current.consumed)
}

func (s *voiceService) dropInterruption(p *voiceAttachment, reason string) {
	if s.operation == nil {
		return
	}
	state := &s.operation.interrupt
	if w := state.waiting; w != nil && w.origin == p {
		state.waiting = nil
		if state.probingRequest == w {
			state.probe.cancel()
		}
		if reason != "" && p.reply(w.command, "not_ready", reason) != nil {
			s.detach(p)
		}
	}
	if c := state.current; c != nil && c.origin == p {
		retirement := c.dcsRetirement
		if retirement != nil && !c.resolved && (c.edit.dispatch == nil || c.edit.dispatch.cancel()) {
			// The last client cannot finish an unclaimed edit. Transfer only
			// that edit, never one that may already have reached the provider.
			retirement.recoverAudio = true
		}
		c.consumed = true
		s.expireCorrection(c)
		state.current = nil
		if output := c.delivery.activityOutput; output != nil && output.modelAudio != nil {
			samples := c.confirmedActivityHistoryPosition()
			output.modelAudio.finish(samples)
			s.reportClientActivityInterruption(c.delivery, c.output, samples)
		}
		if retirement != nil {
			s.correctRetiredDCSHistory(retirement)
		}
	}
}

func (c *outputCorrection) confirmedActivityHistoryPosition() int {
	if c.report.delete {
		return 0
	}
	if samples := c.delivery.confirmedPlayback(c.report.samples); samples == c.report.samples {
		return samples
	}
	return c.delivery.confirmedPlayback(c.previousPlayed)
}

func (s *voiceService) interruptionFenced(epoch *deliveryEpoch) {
	if s.operation == nil {
		return
	}
	c := s.operation.interrupt.current
	if c == nil || c.epoch != epoch || c.origin != s.current {
		return
	}
	// The actual writer completed the fence. A failed tentative frame instead
	// ends the attachment without producing this event.
	c.delivery.frames.Lock()
	sent := c.delivery.sent
	c.delivery.frames.Unlock()
	if !c.report.delete && c.report.samples > sent {
		s.detach(c.origin)
		return
	}
	now := s.config.correctionNow
	if now == nil {
		now = time.Now
	}
	c.fenced = true
	if c.delivery.activityOutput != nil {
		if audio := c.delivery.activityOutput.modelAudio; audio != nil {
			audio.finish(c.report.samples)
			s.reportClientActivityInterruption(c.delivery, c.output, c.report.samples)
		}
		s.resolveCorrection(c, true)
		if c.origin.status("playback_progress") != nil {
			s.detach(c.origin)
		}
		return
	}
	c.cutoff = inputCutoff{at: now().Add(correctionTimeout), now: now}
	if factory := s.config.correctionTimer; factory != nil {
		c.timer, c.stopTimer = factory(correctionTimeout)
	} else {
		timer := time.NewTimer(correctionTimeout)
		c.timer, c.stopTimer = timer.C, func() { timer.Stop() }
	}
	s.observeCorrection(c)
	if c.origin.status("playback_progress") != nil {
		s.detach(c.origin)
	}
}

func (s *voiceService) observeCorrection(c *outputCorrection) {
	if observe := s.config.observeCorrection; observe != nil {
		observe(correctionObservation{c.output, c.fenced, c.confirmed, c.lateConfirmed, c.resolved})
	}
}

func (s *voiceService) resolveCorrection(c *outputCorrection, confirmed bool) {
	if c.resolved {
		return
	}
	if c.stopTimer != nil {
		c.stopTimer()
		c.stopTimer = nil
	}
	c.timer = nil
	c.resolved, c.confirmed = true, confirmed
	s.observeCorrection(c)
}

func (s *voiceService) expireCorrection(c *outputCorrection) {
	if c.edit.dispatch != nil {
		c.edit.dispatch.cancel()
	}
	s.resolveCorrection(c, false)
	s.settleHistoryReceipt(c)
}

func (s *voiceService) cancelRetiredGeneration(g *generation) {
	if s.operation == nil || s.operation.writes == nil || !g.retired || g.response == "" || g.cancelWrite != nil {
		return
	}
	if c := s.operation.interrupt.current; c != nil && c.delivery.token == g.token && !c.fenced {
		return
	}
	dispatch := &providerDispatch{}
	action := providerAction{providerActionID: providerActionID{kind: providerCancel, turn: g.token}, response: g.response, dispatch: dispatch}
	if s.queueInterruptionWrite(action) {
		g.cancelWrite = dispatch
	}
}

func (s *voiceService) completeRetiredHistory(g *generation, part assistantPart) {
	c := s.operation.interrupt.current
	if c != nil && c.delivery.token == g.token && c.delivery.part == part {
		c.part = part
	}
}

func (s *voiceService) verifyAssistantItem(f providerFact) {
	if c := s.operation.interrupt.current; c != nil && c.delivery.token == f.token &&
		c.delivery.response == f.response && c.delivery.part.item == f.item {
		c.part = c.delivery.part
	}
	g := s.generation
	if g == nil || g.token != f.token || g.response != f.response || g.retired {
		return
	}
	s.rememberMemoryItem(g, f.item)
	if g.assistantItems == nil {
		g.assistantItems = make(map[string]struct{})
	}
	if len(g.assistantItems) < 8 {
		g.assistantItems[f.item] = struct{}{}
	}
	if d := g.origin.delivery; d != nil && d.token == g.token && d.part.item == f.item {
		d.itemVerified = true
	}
}

func (r stopReport) historyEdit(part assistantPart, truncateAnyPart bool) (historyEdit, bool) {
	if r.delete {
		return historyEdit{kind: providerDelete, part: assistantPart{item: part.item}}, true
	}
	if part.index != 0 && !truncateAnyPart {
		return historyEdit{}, false
	}
	return historyEdit{kind: providerTruncate, part: part, endMS: r.samples / 24}, true
}

func (s *voiceService) queueHistoryEdit(c *outputCorrection) {
	if c.resolved || c.editUnavailable || c.edit.dispatch != nil || c.part.item == "" {
		return
	}
	edit, supported := c.report.historyEdit(c.part, s.config.truncateAnyPart)
	if !supported {
		c.editUnavailable = true
		return
	}
	state := &s.operation.interrupt
	// Server acknowledgments can repeat the wire key without echoing our
	// action ID. Reserve retired keys for the operation. At most one edit
	// can be handed off per accepted response.
	if _, retired := state.retiredHistory[edit]; retired || state.history[edit] != nil ||
		len(state.history) >= maxHistoryEdits ||
		len(state.history)+len(state.retiredHistory) >= maxRealtimeResponses {
		c.editUnavailable = true
		return
	}
	action := providerAction{
		providerActionID: providerActionID{kind: edit.kind, turn: c.delivery.token},
		dispatch:         &providerDispatch{}, cutoff: c.cutoff, edit: edit,
	}
	if !s.queueInterruptionWrite(action) {
		return
	}
	if state.history == nil {
		state.history = make(map[historyEdit]*outputCorrection)
	}
	state.history[edit] = c
	c.edit = action
}

func (s *voiceService) queueInterruptionWrite(action providerAction) bool {
	op := s.operation
	select {
	case op.writes <- action:
		if op.interrupt.writes == nil {
			op.interrupt.writes = make(map[providerActionID]*providerDispatch)
		}
		op.interrupt.writes[action.providerActionID] = action.dispatch
		return true
	default:
		return false
	}
}

func (s *voiceService) beginInterruptionWrite(action providerAction) bool {
	state := &s.operation.interrupt
	if state.writes[action.providerActionID] != action.dispatch {
		return false
	}
	switch action.kind {
	case providerCancel:
		g := s.generation
		return g != nil && g.retired && g.cancelWrite == action.dispatch && g.response == action.response
	case providerProbe:
		return state.probe == action.dispatch
	default:
		return state.current != nil && state.current.edit.dispatch == action.dispatch &&
			!state.current.resolved && !action.cutoff.expired()
	}
}

func (s *voiceService) interruptionWritten(result interruptionWriteResult) {
	state := &result.op.interrupt
	action := result.action
	if state.writes[action.providerActionID] != action.dispatch {
		return
	}
	delete(state.writes, action.providerActionID)
	if action.kind == providerProbe {
		s.finishHealthProbe(action.dispatch, result.err)
		return
	}
	if action.dispatch.started() {
		state.lastWrite = action.providerActionID
		state.needsHealth = true
	}
	if c := state.history[action.edit]; c != nil && c.edit.dispatch == action.dispatch {
		if !action.dispatch.started() {
			delete(state.history, action.edit)
		}
		c.editWritten = action.dispatch.started() && result.err == nil
		c.editSettled = action.dispatch.started()
		s.settleHistoryReceipt(c)
	}
}

func (s *voiceService) historyReceipt(f providerFact) {
	state := &s.operation.interrupt
	c := state.history[f.edit]
	if c == nil || c.edit.providerActionID != f.action || !c.edit.dispatch.started() {
		return
	}
	rejected := f.kind == factHistoryRejected
	if rejected {
		// Expiry can settle an earlier receipt. Record a conflicting
		// rejection before that path can credit or retire the edit.
		c.editUnavailable = true
	}
	if !c.resolved && c.cutoff.expired() {
		s.expireCorrection(c)
	}
	if rejected {
		return
	}
	c.editReceived = true
	// Only a receipt observed after this exact write returned can prove the
	// transport is usable, and a late receipt changes history alone.
	if f.afterWrite && !c.resolved && state.current == c {
		// The writer result and this receipt can be delivered in either order.
		c.editCausalReceipt = true
	}
	s.settleHistoryReceipt(c)
}

func (s *voiceService) settleHistoryReceipt(c *outputCorrection) {
	if !c.editReceived || !c.editSettled || c.editUnavailable {
		return
	}
	state := &s.operation.interrupt
	if !c.resolved && !c.cutoff.expired() && c.editWritten {
		if c.editCausalReceipt && state.lastWrite == c.edit.providerActionID {
			state.needsHealth = false
		}
		s.resolveCorrection(c, true)
	} else if (c.resolved || c.cutoff.expired()) && !c.confirmed && !c.lateConfirmed {
		s.resolveCorrection(c, false)
		c.lateConfirmed = true
		s.observeCorrection(c)
	}
	if (c.confirmed || c.lateConfirmed) && state.history[c.edit.edit] == c {
		key := c.edit.edit
		if state.retiredHistory == nil {
			state.retiredHistory = make(map[historyEdit]struct{})
		}
		state.retiredHistory[key] = struct{}{}
		delete(state.history, key)
		if adapter, ok := s.operation.provider.(historyEditRetirer); ok {
			adapter.retireHistoryEdit(key, c.edit.providerActionID)
		}
	}
}

func (s *voiceService) finishHealthProbe(dispatch *providerDispatch, err error) {
	op := s.operation
	state := &op.interrupt
	if state.probe != dispatch {
		return
	}
	w := state.probingRequest
	state.probe = nil
	state.probingRequest = nil
	switch {
	case w != nil && state.waiting == w && err == nil && dispatch.started():
		state.needsHealth = false
	case errors.Is(err, net.ErrClosed), errors.Is(err, io.EOF), errors.Is(err, io.ErrUnexpectedEOF):
		s.lose()
	case w != nil && state.waiting == w:
		state.waiting = nil
		if w.correction != nil {
			w.correction.consumed = true
		}
		p := w.origin
		p.retiredInput = w.command.num("utterance_id")
		// A reconnect has its own request IDs. Within this attachment,
		// retain only completed probes for the current unadmitted turn.
		if p.rejectedHealthRequests == nil {
			p.rejectedHealthRequests = make(map[int]struct{})
		}
		p.rejectedHealthRequests[w.command.num("request_id")] = struct{}{}
		item := deliveryItem{message: p.replyMessage(w.command, "busy", "media_active")}
		if len(p.rejectedHealthRequests) == maxRejectedHealthRequests {
			p.retireAfterBusy = op
			item.retireAfterBusy = op
		}
		if p.enqueue(item) != nil {
			s.detach(p)
		}
	}
}

func (s *voiceService) advanceInterruption() {
	if s.operation == nil || s.operation.writes == nil {
		return
	}
	state := &s.operation.interrupt
	if g := s.generation; g != nil && g.retired {
		s.cancelRetiredGeneration(g)
	}
	if c := state.current; c != nil && c.fenced && !c.resolved {
		if c.cutoff.expired() {
			s.expireCorrection(c)
		} else {
			s.queueHistoryEdit(c)
		}
	}
	w := state.waiting
	if w == nil {
		return
	}
	if s.config.dcs != nil && s.current == w.origin && w.origin.ready && w.origin.epoch != w.epoch {
		// Settle the original correction before retiring its waiting input.
		// A probe already in flight cannot reply for that retired request.
		if c := w.correction; c != nil && !c.resolved {
			return
		}
		state.waiting = nil
		if w.correction != nil {
			w.correction.consumed = true
		}
		if state.probingRequest == w {
			state.probe.cancel()
		}
		if err := w.origin.reply(w.command, "not_ready", "context_changed"); err != nil {
			s.detach(w.origin)
		}
		return
	}
	if len(state.writes) != 0 || s.admissionBlocked() {
		return
	}
	if s.current != w.origin || w.origin.epoch != w.epoch || !w.origin.ready {
		state.waiting = nil
		return
	}
	if c := w.correction; c != nil && !c.resolved {
		return
	}
	if state.needsHealth {
		s.nextToken++
		action := providerAction{
			providerActionID: providerActionID{kind: providerProbe, turn: s.nextToken},
			dispatch:         &providerDispatch{}, probeDeadline: s.config.probeDeadline, probeUntil: time.Now().Add(providerIOTimeout), probeNow: s.config.probeNow,
		}
		if s.queueInterruptionWrite(action) {
			state.probe = action.dispatch
			state.probingRequest = w
		}
		return
	}
	if w.correction != nil {
		w.correction.consumed = true
	}
	if reason := s.voiceDefinitionBlock(w.origin); reason != "" {
		state.waiting = nil
		if w.origin.reply(w.command, "not_ready", reason) != nil {
			s.detach(w.origin)
		}
		return
	}
	// Admission reads the Core binding captured by the waiting request.
	err := w.origin.grantInput(w.command)
	state.waiting = nil
	if err != nil {
		s.detach(w.origin)
	}
}
