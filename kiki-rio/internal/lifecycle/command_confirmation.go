package lifecycle

import (
	"context"
	"encoding/json"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
)

const (
	confirmationGet   = "command_confirmation_default_get"
	confirmationSet   = "command_confirmation_default_set"
	confirmationReply = "command_confirmation_default_reply"
)

type commandConfirmationReply struct {
	Type     string `json:"type"`
	Version  int    `json:"version"`
	Instance string `json:"instance"`
	Result   string `json:"result"`
	Value    *bool  `json:"value,omitempty"`
}

func (s *service) manageCommandConfirmation(c stream, req request, fields map[string]json.RawMessage) {
	expectedFields := 3
	if req.Type == confirmationSet {
		expectedFields++
		if req.Value == nil {
			return
		}
	}
	if len(fields) != expectedFields || c.SetDeadline(time.Now().Add(messageTimeout)) != nil {
		return
	}
	reply := commandConfirmationReply{
		Type: confirmationReply, Version: wireVersion, Instance: req.Instance, Result: "unavailable",
	}
	s.mu.Lock()
	if s.state == "ready" && s.instance == req.Instance && s.host != nil {
		if current, err := s.host.CommandConfirmationDefault(req.Value); err == nil {
			reply.Result, reply.Value = "ok", &current
		}
	}
	s.mu.Unlock()
	_ = writeFrame(c, reply)
}

func CommandConfirmationDefault(ctx context.Context, value *bool) (bool, error) {
	operation := confirmationGet
	if value != nil {
		operation = confirmationSet
	}
	var reply commandConfirmationReply
	status, fields, err := protectedControlRequest(ctx, request{Type: operation, Value: value}, &reply)
	if err != nil {
		return false, err
	}
	if len(fields) != 5 || reply.Type != confirmationReply || reply.Version != wireVersion ||
		reply.Instance != status.Instance || reply.Result != "ok" || reply.Value == nil ||
		(value != nil && *value != *reply.Value) {
		return false, pairing.ErrUnavailable
	}
	return *reply.Value, nil
}
