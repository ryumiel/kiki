package voice

import (
	"errors"
	"slices"
	"strconv"
)

const (
	voiceHandoffFeature = "voice-handoff/1"
	voiceSelect         = "conversation_voice_select"
	voiceSelectReply    = "conversation_voice_select_reply"
	voiceStateType      = "conversation_voice_state"
)

func validVoiceRevision(value any) bool {
	text, ok := value.(string)
	if !ok {
		return false
	}
	n, err := strconv.ParseUint(text, 10, 64)
	return err == nil && len(text) <= 19 && strconv.FormatUint(n, 10) == text
}

func (s *voiceService) negotiateVoiceHandoff(p *voiceAttachment, c command) {
	features, _ := c.data["optional_features"].([]any)
	p.voiceHandoff = slices.Contains(features, any(voiceHandoffFeature))
	s.voiceHandoffUsed = s.voiceHandoffUsed || p.voiceHandoff
}

func (s *voiceService) voiceState(p *voiceAttachment) object {
	role := "observer"
	if s.current == p {
		role = "owner"
	} else if s.current == nil {
		role = "paused"
	}
	return object{
		"type": voiceStateType, "conversation_id": s.shared.id,
		"voice_revision": strconv.FormatUint(s.voiceRevision, 10), "role": role,
	}
}

func (s *voiceService) broadcastVoiceState(except *voiceAttachment) {
	var failed []*voiceAttachment
	for peer := range s.peers {
		if peer != except && peer.hello && peer.voiceHandoff && peer.send(s.voiceState(peer)) != nil {
			failed = append(failed, peer)
		}
	}
	for _, peer := range failed {
		s.detach(peer)
	}
}

func (s *voiceService) voiceSelectionBlock() string {
	p := s.current
	if p != nil && !p.voiceHandoff {
		return "incompatible"
	}
	if p != nil && p.input != 0 {
		return "busy_input"
	}
	if s.input != nil {
		return "busy_input"
	}
	if s.generation != nil || (p != nil && p.output != 0) {
		return "busy_reply"
	}
	if s.admissionBlocked() || (s.operation != nil && s.operation.provider == nil) {
		return "busy_transition"
	}
	return ""
}

func (s *voiceService) selectVoice(p *voiceAttachment, c command) error {
	request := c.num("request_id")
	reply := func(result string) error {
		return p.send(object{
			"type": voiceSelectReply, "request_id": c.data["request_id"], "conversation_id": s.shared.id,
			"voice_revision": strconv.FormatUint(s.voiceRevision, 10), "result": result,
		})
	}
	if request <= p.lastVoiceSelection {
		return reply("stale")
	}
	p.lastVoiceSelection = request
	if c.data["conversation_id"] != s.shared.id || c.data["voice_revision"] != strconv.FormatUint(s.voiceRevision, 10) {
		return reply("stale")
	}
	if s.current == p {
		return reply("ok")
	}
	if blocked := s.voiceSelectionBlock(); blocked != "" {
		return reply(blocked)
	}
	// The owner loop is the only producer. Reserve both frames before
	// committing, so a saturated destination cannot take the voice slot.
	if cap(p.out)-len(p.out) < 2 {
		return errors.New("voice selection delivery queue full")
	}
	if previous := s.current; previous != nil {
		previous.demotedVoice, previous.mediaOwner, previous.ready = true, false, false
		s.retireEpoch(previous.epoch)
		previous.epoch = &deliveryEpoch{}
		previous.resetMedia()
	}
	p.mediaOwner, p.ready = true, false
	p.resetMedia()
	s.current, s.voicePaused = p, false
	s.voiceRevision++
	if err := p.send(s.voiceState(p)); err != nil {
		return err
	}
	if err := reply("ok"); err != nil {
		return err
	}
	s.broadcastVoiceState(p)
	return nil
}
