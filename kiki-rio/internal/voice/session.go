package voice

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
)

// Responder consumes a committed utterance synchronously. Returned PCM stays valid
// until the next call. The session owns input storage, including across frame reads.
type Responder func(context.Context, []byte) ([]byte, error)

func DeterministicReply(context.Context, []byte) ([]byte, error) {
	pcm := make([]byte, 2*(maxFrame+1))
	for offset := 0; offset < len(pcm)-2; offset += 2 {
		pcm[offset], pcm[offset+1] = 0x34, 0x12
	}
	pcm[len(pcm)-2], pcm[len(pcm)-1] = 0xfe, 0xff
	return pcm, nil
}

type conversation struct {
	id         string
	prompts    object
	nextInput  int
	lastOutput int
}
type attachment struct {
	session *conversation
	mode    string

	start                         func(command, conversation) error
	end                           func()
	statusHeld                    func() bool
	busy                          func() bool
	completing                    func() bool
	deferDrain                    func() bool
	validateDrain                 func(int) bool
	onDrain                       func()
	afterDrain                    func()
	revoke                        func(bool) error
	submit                        func(command, []byte) error
	admit                         func(command) bool
	admissionFailure              string
	dcs                           coreRoute
	dcsActions                    bool
	coreStatus                    func() string
	reportedCore                  string
	outcomes                      func(command) object
	stage                         func([]byte)
	discard                       func()
	interrupt                     func(command) (bool, error)
	retiredInput                  int
	inputSamples                  int
	send                          func(object) error
	hello, ready, shared          bool
	settingsAdvertised            bool
	capabilitiesAdvertised        bool
	savedPrograms                 bool
	savedShortcuts                bool
	savedCatalogRefresh           bool
	characterFeature              string
	voiceHandoff                  bool
	activityFeatures              []string
	input                         int
	samples                       []byte
	output, outputSamples, played int
}

func (a *attachment) id() any {
	if a.session.id == "" {
		return nil
	}
	return a.session.id
}
func (a *attachment) reply(c command, result, reason string) error {
	return a.send(a.replyMessage(c, result, reason))
}
func (a *attachment) replyMessage(c command, result, reason string) object {
	return object{"type": "reply", "request_id": c.data["request_id"], "operation_id": a.id(), "result": result, "reason": reason}
}
func (a *attachment) status(reason string) error {
	if a.statusHeld != nil && a.statusHeld() {
		return nil
	}
	return a.sendStatus(reason)
}

func (a *attachment) sendStatus(reason string) error {
	mode := a.mode
	if mode == "" {
		mode = "general"
	}
	m := object{"type": "status", "mode": mode, "core": "not_applicable", "provider": "unavailable", "operation_id": a.id(), "input_active": a.input != 0, "output_active": a.output != 0, "reason": reason}
	if a.dcs != nil {
		a.reportedCore = a.coreStatus()
		m["core"] = a.reportedCore
	}
	if a.session.id != "" {
		m["provider"] = "ready"
		m["next_utterance_id"] = a.session.nextInput
	}
	return a.send(m)
}
func (a *attachment) replyAndStatus(c command, result, reason string) error {
	if err := a.reply(c, result, reason); err != nil {
		return err
	}
	return a.status(reason)
}
func (a *attachment) resetInput() {
	a.input, a.inputSamples = 0, 0
	a.samples = nil
}
func (a *attachment) inputSampleCount() int {
	if a.stage != nil {
		return a.inputSamples
	}
	return len(a.samples) / 2
}
func (a *attachment) discardInput() {
	if a.discard != nil {
		a.discard()
	}
	a.resetInput()
}
func (a *attachment) resetMedia() { a.resetInput(); a.output = 0; a.outputSamples = 0; a.played = 0 }
func (a *attachment) handle(c command) error {
	m := c.data
	if !a.hello {
		if c.kind != "hello" {
			return errWire
		}
		a.hello = true
		mode := a.mode
		if mode == "" {
			mode = "general"
		}
		reply := object{"type": "hello_reply", "request_id": m["request_id"], "version": m["version"], "result": "ok", "mode": mode, "reason": "version_accepted"}
		var supported []string
		if features, _ := m["optional_features"].([]any); a.settingsAdvertised && len(features) != 0 {
			supported = append(supported, confirmationFeature)
		}
		if a.capabilitiesAdvertised {
			supported = append(supported, capabilityFeature)
		}
		if a.savedPrograms {
			supported = append(supported, savedProgramsFeature)
		}
		if a.savedCatalogRefresh {
			supported = append(supported, savedCatalogRefreshFeature)
		}
		if a.savedShortcuts {
			supported = append(supported, savedShortcutsFeature)
		}
		if a.voiceHandoff {
			supported = append(supported, voiceHandoffFeature)
		}
		if a.characterFeature != "" {
			supported = append(supported, a.characterFeature)
		}
		supported = append(supported, a.activityFeatures...)
		if len(supported) != 0 {
			reply["optional_features"] = supported
		}
		if err := a.send(reply); err != nil {
			return err
		}
		if a.shared {
			// The current visible state can be idle during provider setup.
			// The negotiated recovery always follows this initial status.
			return a.sendStatus("connected")
		}
		return a.status("connected")
	}
	if c.kind == "hello" {
		return errWire
	}
	// The decoder permits a null operation ID only for End before Start is acknowledged.
	if id := m["operation_id"]; id != nil && id != a.session.id && !(a.outcomes != nil && c.kind == "outcomes") {
		if _, req := m["request_id"]; req {
			return a.reply(c, "stale", "operation_stale")
		}
		if a.interrupt != nil && c.kind == "playback" && m["state"] == "aborted" {
			return nil
		}
		return errWire
	}
	switch c.kind {
	case "heartbeat":
		return a.send(object{"type": "heartbeat"})
	case "media_ready":
		a.ready = m["ready"].(bool)
		if !a.ready {
			if a.revoke != nil {
				if err := a.revoke(false); err != nil {
					return err
				}
			}
			a.resetMedia()
		}
		return a.replyAndStatus(c, "ok", "media_updated")
	case "start":
		if a.session.id != "" {
			return a.reply(c, "busy", "operation_active")
		}
		if !a.ready {
			return a.reply(c, "not_ready", "media_not_ready")
		}
		var id [16]byte
		if _, err := rand.Read(id[:]); err != nil {
			return err
		}
		a.retiredInput = 0
		prefs, _ := m["prompts"].(map[string]any)
		state := conversation{id: hex.EncodeToString(id[:]), nextInput: 1, prompts: prefs}
		if a.start != nil {
			return a.start(c, state)
		}
		*a.session = state
		return a.replyAndStatus(c, "ok", "operation_started")
	case "end":
		var revokeErr error
		if a.revoke != nil {
			revokeErr = a.revoke(true)
		}
		if a.end != nil {
			a.end()
		} else {
			*a.session = conversation{}
		}
		a.resetMedia()
		if revokeErr != nil {
			return revokeErr
		}
		return a.replyAndStatus(c, "ok", "operation_ended")
	case "utterance_start":
		if !a.ready {
			return a.reply(c, "not_ready", "media_not_ready")
		}
		if a.interrupt != nil {
			if handled, err := a.interrupt(c); handled {
				return err
			}
		}
		if a.input != 0 || a.output != 0 || (a.busy != nil && a.busy()) {
			return a.reply(c, "busy", "media_active")
		}
		if m["interruption"].(map[string]any)["kind"] != "none" || !a.acceptsTurnContext(m["context"]) {
			return a.reply(c, "not_ready", "unsupported_turn")
		}
		n := c.num("utterance_id")
		if n < a.session.nextInput {
			return a.reply(c, "stale", "utterance_stale")
		}
		if n == maxID {
			return a.reply(c, "capacity", "utterance_capacity")
		}
		return a.grantInput(c)
	case "input_audio":
		if a.input != c.num("utterance_id") {
			if a.retiredInput == c.num("utterance_id") {
				return nil
			}
			return errWire
		}
		count := a.inputSampleCount()
		if c.num("start_sample") != count || count+len(c.pcm)/2 > maxUtterance {
			id := a.input
			a.discardInput()
			if err := a.send(object{"type": "input_aborted", "operation_id": a.id(), "utterance_id": id, "reason": "invalid_input"}); err != nil {
				return err
			}
			return a.status("invalid_input")
		}
		if a.stage != nil {
			a.inputSamples += len(c.pcm) / 2
			a.stage(c.pcm)
		} else {
			a.samples = append(a.samples, c.pcm...)
		}
		return nil
	case "input_abort":
		if a.input != c.num("utterance_id") {
			return a.reply(c, "stale", "utterance_stale")
		}
		a.discardInput()
		return a.replyAndStatus(c, "ok", "input_discarded")
	case "utterance_end":
		return a.finish(c)
	case "playback":
		if a.interrupt != nil {
			if handled, err := a.interrupt(c); handled {
				return err
			}
		}
		if m["state"] == "aborted" {
			return errors.New("playback interruption requires a qualified provider")
		}
		n := c.num("played_samples")
		if a.output == 0 || c.num("output_id") != a.output || n < a.played || n > a.outputSamples {
			return errWire
		}
		a.played = n
		if m["state"] == "complete" {
			if n != a.outputSamples || (a.completing != nil && a.completing()) {
				return errWire
			}
			if a.validateDrain != nil && !a.validateDrain(n) {
				return errWire
			}
			if a.deferDrain != nil && a.deferDrain() {
				return nil
			}
			return a.completePlayback()
		}
		return a.status("playback_progress")
	case "outcomes":
		if a.outcomes != nil {
			return a.send(a.outcomes(c))
		}
		return a.send(object{"type": "outcomes_snapshot", "request_id": m["request_id"], "operation_id": a.id(), "retention": "not_retained", "records": []object{}})
	}
	return errWire
}
func (a *attachment) completePlayback() error {
	if a.onDrain != nil {
		a.onDrain()
	}
	a.output = 0
	a.outputSamples = 0
	a.played = 0
	if err := a.status("playback_progress"); err != nil {
		return err
	}
	if a.afterDrain != nil {
		a.afterDrain()
	}
	return nil
}

func (a *attachment) acceptsTurnContext(value any) bool {
	if value == nil || a.dcs != nil {
		return true
	}
	if a.mode != "general" {
		return false
	}
	routing, _ := value.(object)
	return routing["recipient_class"] != nil || directTX4Context(routing)
}

func directTX4Context(routing object) bool {
	ptt, _ := routing["ptt_channel"].(object)
	return ptt["channel"] == "TX4" && ptt["recipient_type"] == "SystemAgent"
}

func (a *attachment) grantInput(c command) error {
	a.admissionFailure = "definition_required"
	if a.admit != nil && !a.admit(c) {
		if a.admissionFailure == "operation_ended" {
			return a.replyAndStatus(c, "not_ready", a.admissionFailure)
		}
		return a.reply(c, "not_ready", a.admissionFailure)
	}
	id := c.num("utterance_id")
	a.input = id
	a.session.nextInput = id + 1
	return a.replyAndStatus(c, "ok", "input_admitted")
}

func (a *attachment) finish(c command) error {
	if c.num("utterance_id") != a.input {
		return a.reply(c, "stale", "utterance_stale")
	}
	input, count := a.samples, a.inputSampleCount()
	if count == 0 || count != c.num("final_samples") {
		a.discardInput()
		return a.replyAndStatus(c, "invalid", "sample_count_mismatch")
	}
	a.resetInput()
	if err := a.submit(c, input); err != nil {
		return errors.New("provider response failed")
	}
	return nil
}
