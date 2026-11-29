package lifecycle

import (
	"bufio"
	"context"

	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
)

type Invitation struct {
	Type     string `json:"type"`
	Version  int    `json:"version"`
	Instance string `json:"instance"`
	Address  string `json:"address"`
	Code     string `json:"code"`
}

func (s *service) withPairing(run func() string) string {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.state != "ready" || s.host == nil {
		return "unavailable"
	}
	return run()
}

func (s *service) issueCode(instance string) (Invitation, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.state != "ready" || s.instance != instance || s.host == nil {
		return Invitation{}, pairing.ErrUnavailable
	}
	code, err := s.host.IssueCode()
	if err != nil {
		return Invitation{}, err
	}
	return Invitation{Type: "paircode", Version: wireVersion, Instance: instance, Address: s.address, Code: code}, nil
}

func PairCode(ctx context.Context) (Invitation, error) {
	n, err := newNative()
	if err != nil {
		return Invitation{}, err
	}
	conn, _, err := n.dial(ctx, false)
	if err != nil {
		return Invitation{}, err
	}
	defer conn.Close()
	if conn.SetDeadline(controlDeadline(ctx, messageTimeout)) != nil {
		return Invitation{}, pairing.ErrUnavailable
	}
	reader := bufio.NewReaderSize(conn, maxFrame)
	status, err := query(conn, reader)
	if err != nil || status.State != "ready" || status.PairingProfile == "" {
		return Invitation{}, pairing.ErrUnavailable
	}
	if conn.SetDeadline(controlDeadline(ctx, messageTimeout)) != nil || writeFrame(conn, request{Type: "paircode", Version: wireVersion, Instance: status.Instance}) != nil {
		return Invitation{}, pairing.ErrUnavailable
	}
	var invite Invitation
	fields, err := readFrame(reader, &invite)
	if err != nil || len(fields) != 5 || invite.Type != "paircode" || invite.Version != wireVersion ||
		invite.Instance != status.Instance || invite.Address != status.Address || !validTextLength(invite.Code, 128) {
		return Invitation{}, pairing.ErrUnavailable
	}
	return invite, nil
}
