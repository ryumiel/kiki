package voice

import "slices"

const (
	confirmationFeature = "command-confirmation-default/1"
	confirmationGet     = "command_confirmation_default_get"
	confirmationSet     = "command_confirmation_default_set"
	confirmationReply   = "command_confirmation_default_reply"
)

type confirmationSettings interface {
	CommandConfirmationDefault(value *bool) (bool, error)
}

type confirmationWriteClaim interface {
	ClaimCommandConfirmationDefault(expected bool, claim func() bool) bool
}

func (p *voiceAttachment) negotiateConfirmationDefault(c command) {
	features, _ := c.data["optional_features"].([]any)
	p.confirmationNegotiated = p.commandConfirmation != nil && slices.Contains(features, any(confirmationFeature))
}

func (p *voiceAttachment) handleConfirmationDefault(c command) error {
	if !p.hello || !p.confirmationNegotiated {
		return errWire
	}
	var value *bool
	if c.kind == confirmationSet {
		requested := c.data["value"].(bool)
		value = &requested
	}
	reply := object{"type": confirmationReply, "request_id": c.data["request_id"], "result": "unavailable"}
	if current, err := p.commandConfirmation.CommandConfirmationDefault(value); err == nil {
		reply["result"], reply["value"] = "ok", current
	}
	return p.send(reply)
}
