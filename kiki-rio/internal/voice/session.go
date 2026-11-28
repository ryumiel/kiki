package voice

import (
	"context"
	"crypto/rand"
	"encoding/base64"
	"encoding/hex"
	"errors"
	"fmt"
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
	session                       *conversation
	respond                       Responder
	send                          func(object) error
	hello, ready                  bool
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
	return a.send(object{"type": "reply", "request_id": c.data["request_id"], "operation_id": a.id(), "result": result, "reason": reason})
}
func (a *attachment) status(reason string) error {
	m := object{"type": "status", "mode": "general", "core": "not_applicable", "provider": "unavailable", "operation_id": a.id(), "input_active": a.input != 0, "output_active": a.output != 0, "reason": reason}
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
func (a *attachment) resetInput() { a.input = 0; a.samples = nil }
func (a *attachment) resetMedia() { a.resetInput(); a.output = 0; a.outputSamples = 0; a.played = 0 }
func (a *attachment) handle(ctx context.Context, c command) error {
	m := c.data
	if !a.hello {
		if c.kind != "hello" {
			return errWire
		}
		a.hello = true
		if err := a.send(object{"type": "hello_reply", "request_id": m["request_id"], "version": wireVersion, "result": "ok", "mode": "general", "reason": "version_accepted"}); err != nil {
			return err
		}
		return a.status("connected")
	}
	if c.kind == "hello" {
		return errWire
	}
	// The decoder permits a null operation ID only for End before Start is acknowledged.
	if id := m["operation_id"]; id != nil && id != a.session.id {
		if _, req := m["request_id"]; req {
			return a.reply(c, "stale", "operation_stale")
		}
		return errWire
	}
	switch c.kind {
	case "heartbeat":
		return a.send(object{"type": "heartbeat"})
	case "media_ready":
		a.ready = m["ready"].(bool)
		if !a.ready {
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
		prefs, _ := m["prompts"].(map[string]any)
		*a.session = conversation{id: hex.EncodeToString(id[:]), nextInput: 1, prompts: prefs}
		return a.replyAndStatus(c, "ok", "operation_started")
	case "end":
		*a.session = conversation{}
		a.resetMedia()
		return a.replyAndStatus(c, "ok", "operation_ended")
	case "utterance_start":
		if !a.ready {
			return a.reply(c, "not_ready", "media_not_ready")
		}
		if a.input != 0 || a.output != 0 {
			return a.reply(c, "busy", "media_active")
		}
		if m["interruption"].(map[string]any)["kind"] != "none" || m["context"] != nil {
			return a.reply(c, "not_ready", "unsupported_turn")
		}
		n := c.num("utterance_id")
		if n < a.session.nextInput {
			return a.reply(c, "stale", "utterance_stale")
		}
		if n == maxID {
			return a.reply(c, "capacity", "utterance_capacity")
		}
		a.input = n
		a.session.nextInput = n + 1
		return a.replyAndStatus(c, "ok", "input_admitted")
	case "input_audio":
		if a.input != c.num("utterance_id") {
			return errWire
		}
		if c.num("start_sample") != len(a.samples)/2 || len(a.samples)+len(c.pcm) > 2*maxUtterance {
			id := a.input
			a.resetInput()
			if err := a.send(object{"type": "input_aborted", "operation_id": a.id(), "utterance_id": id, "reason": "invalid_input"}); err != nil {
				return err
			}
			return a.status("invalid_input")
		}
		a.samples = append(a.samples, c.pcm...)
		return nil
	case "input_abort":
		if a.input != c.num("utterance_id") {
			return a.reply(c, "stale", "utterance_stale")
		}
		a.resetInput()
		return a.replyAndStatus(c, "ok", "input_discarded")
	case "utterance_end":
		return a.finish(ctx, c)
	case "playback":
		if m["state"] == "aborted" {
			return errors.New("playback interruption requires a qualified provider")
		}
		n := c.num("played_samples")
		if a.output == 0 || c.num("output_id") != a.output || n < a.played || n > a.outputSamples {
			return errWire
		}
		a.played = n
		if m["state"] == "complete" {
			if n != a.outputSamples {
				return errWire
			}
			a.output = 0
			a.outputSamples = 0
			a.played = 0
		}
		return a.status("playback_progress")
	case "outcomes":
		return a.send(object{"type": "outcomes_snapshot", "request_id": m["request_id"], "operation_id": a.id(), "retention": "not_retained", "records": []object{}})
	}
	return errWire
}
func (a *attachment) finish(ctx context.Context, c command) error {
	if c.num("utterance_id") != a.input {
		return a.reply(c, "stale", "utterance_stale")
	}
	input := a.samples
	a.resetInput()
	if len(input) == 0 || len(input)/2 != c.num("final_samples") {
		return a.replyAndStatus(c, "invalid", "sample_count_mismatch")
	}
	pcm, err := a.respond(ctx, input)
	if err != nil {
		return fmt.Errorf("generate reply: %w", err)
	}
	if len(pcm) == 0 || len(pcm)%2 != 0 || len(pcm)/2 > maxID {
		return errors.New("invalid provider PCM")
	}
	if a.session.lastOutput == maxID {
		return a.replyAndStatus(c, "capacity", "output_capacity")
	}
	a.session.lastOutput++
	a.output = a.session.lastOutput
	a.outputSamples = len(pcm) / 2
	a.played = 0
	if err := a.replyAndStatus(c, "ok", "output_active"); err != nil {
		return err
	}
	for offset := 0; offset < len(pcm); offset += maxFrame * 2 {
		frame := pcm[offset:min(offset+maxFrame*2, len(pcm))]
		if err := a.send(object{"type": "output_audio", "operation_id": a.id(), "output_id": a.output, "start_sample": offset / 2, "pcm_base64": base64.StdEncoding.EncodeToString(frame)}); err != nil {
			return err
		}
	}
	return a.send(object{"type": "output_done", "operation_id": a.id(), "output_id": a.output, "final_samples": a.outputSamples})
}
