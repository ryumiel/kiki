package voice

import "slices"

// responseProgress joins provider terminal and audio part events. The loop may
// release it as soon as completion is queued, while delivery awaits the peer.
type responseProgress struct {
	part, donePart, terminalPart assistantPart
	finalTranscript              string
	terminal, completionSent     bool
}

func (r *responseProgress) acceptPCM(part assistantPart) bool {
	if r.terminal || r.donePart.item != "" || r.part.item != "" && r.part != part {
		return false
	}
	r.part = part
	return true
}

func (r *responseProgress) finishPart(part assistantPart) bool {
	if r.part.item == "" || r.part != part {
		return false
	}
	r.donePart = part
	return true
}

func (r *responseProgress) finish(part assistantPart, transcript string) {
	r.terminal, r.terminalPart, r.finalTranscript = true, part, transcript
}

func (r *responseProgress) complete() bool {
	return r.terminal && r.donePart == r.terminalPart
}

func (r *responseProgress) takeCompletion() bool {
	if r.completionSent || !r.complete() {
		return false
	}
	r.completionSent = true
	return true
}

func (d *deliveryState) validDrain(samples int) bool {
	if d == nil || d.programReadBack == nil && d.activityOutput == nil {
		return true
	}
	d.frames.Lock()
	defer d.frames.Unlock()
	return samples <= max(d.sent, d.inFlightEnd)
}

func (d *deliveryState) deferDrain() bool {
	if d == nil || d.complete.Load() {
		return false
	}
	d.drainPending = true
	return true
}

func (d *deliveryState) validFinal(samples int) bool {
	if d.programReadBack == nil && d.activityOutput == nil {
		return true
	}
	d.frames.Lock()
	defer d.frames.Unlock()
	return samples == d.sent
}

// A later device read has a separate lifetime from the observations
// already present in the turn. Either publisher can retire the speech.
func (g *generation) observationSpeech() coreRelayReadSpeech {
	if g.dcs != nil && g.dcs.catalog != nil && g.dcs.catalog.observations {
		c := g.dcs.catalog
		return coreRelayReadSpeech{relay: c.core, publication: c.publication}
	}
	return coreRelayReadSpeech{}
}

func (g *generation) readSpeechMatches(p *voiceAttachment, key coreRelayReadSpeech) bool {
	return g != nil && !g.retired && g.origin == p && g.epoch == p.epoch && (g.coreRelaySpeech == key || g.observationSpeech() == key)
}

func (d *deliveryState) readSpeechMatches(key coreRelayReadSpeech) bool {
	return d != nil && (d.coreRelaySpeech == key || d.observationSpeech == key)
}

func (p *voiceAttachment) playingDelivery() *deliveryState {
	if d := p.delivery; d != nil && p.output != 0 && d.mediaEpoch == p.epoch {
		return d
	}
	return nil
}

// Arbitrate a device stop with the writer's frame claim. Once revoked, no
// subsequent frame can start, but the current one may still finish.
func (d *deliveryState) interruptAt(epoch *deliveryEpoch, previous int, report stopReport) (published, inFlight, valid bool) {
	d.frames.Lock()
	defer d.frames.Unlock()
	if !report.delete && (report.samples < previous || report.samples > max(d.sent, d.inFlightEnd)) {
		return false, false, false
	}
	epoch.revoked.Store(true)
	return d.sent > 0, d.inFlightEnd > 0, true
}

func (p *voiceAttachment) retirePlayback() {
	p.output, p.outputSamples, p.played, p.delivery = 0, 0, 0, nil
}

// The explicit edit can transfer to retirement if disconnect wins before the
// provider writer claims it. The writer fence has settled the sent samples.
func (r *dcsOutputRetirement) takeRecoveredStop() (stopReport, bool) {
	part := r.correction.delivery.part
	if !r.recoverAudio || r.history.part != part || !slices.Contains(r.history.items, part.item) {
		return stopReport{}, false
	}
	r.recoverAudio = false
	report := r.correction.report
	report.samples = r.delivery.confirmedPlayback(report.samples)
	return report, true
}
