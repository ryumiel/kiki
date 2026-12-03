package lifecycle

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
)

type Invitation struct {
	Type     string `json:"type"`
	Version  int    `json:"version"`
	Instance string `json:"instance"`
	Address  string `json:"address"`
	Code     string `json:"code"`
}

type PairingList struct {
	Type          string                  `json:"type"`
	Version       int                     `json:"version"`
	Instance      string                  `json:"instance"`
	Result        string                  `json:"result"`
	Installations *[]pairing.Installation `json:"installations,omitempty"`
}

type PairingRevocation struct {
	Type     string `json:"type"`
	Version  int    `json:"version"`
	Instance string `json:"instance"`
	ID       string `json:"id"`
	Result   string `json:"result"`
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
	var invite Invitation
	status, fields, err := pairingRequest(ctx, "paircode", "", &invite)
	if err != nil {
		return Invitation{}, err
	}
	if len(fields) != 5 || invite.Type != "paircode" || invite.Version != wireVersion ||
		invite.Instance != status.Instance || invite.Address != status.Address || !validTextLength(invite.Code, 128) {
		return Invitation{}, pairing.ErrUnavailable
	}
	return invite, nil
}

func (s *service) managePairings(c stream, req request, fieldCount int) {
	deadline := time.Now().Add(messageTimeout)
	if c.SetDeadline(deadline) != nil {
		return
	}
	switch req.Type {
	case "pairlist":
		if fieldCount != 3 {
			return
		}
		reply := PairingList{Type: req.Type, Version: wireVersion, Instance: req.Instance, Result: "unavailable"}
		s.mu.Lock()
		if s.state == "ready" && s.instance == req.Instance && s.host != nil {
			if list, err := s.host.Installations(); err == nil {
				reply.Result, reply.Installations = "listed", &list
			}
		}
		s.mu.Unlock()
		if errors.Is(writeFrame(c, reply), errFrameTooLarge) {
			reply.Result, reply.Installations = "unavailable", nil
			_ = writeFrame(c, reply)
		}
	case "pairrevoke", "coregrant", "corerevoke":
		if fieldCount != 4 || !pairing.ValidInstallationID(req.ID) {
			return
		}
		var retirements []<-chan struct{}
		result := s.withPairing(func() string {
			if s.instance != req.Instance {
				return "unavailable"
			}
			var err error
			success := "revoked"
			if req.Type == "pairrevoke" {
				retirements, err = s.host.Revoke(req.ID)
			} else {
				enabled := req.Type == "coregrant"
				retirements, err = s.host.SetCoreRelay(req.ID, enabled)
				if enabled {
					success = "granted"
				}
			}
			switch {
			case err == nil:
				return success
			case errors.Is(err, pairing.ErrInstallationNotFound):
				return "not-found"
			default:
				return "unavailable"
			}
		})
		if len(retirements) != 0 {
			timer := time.NewTimer(time.Until(deadline))
			defer timer.Stop()
			for _, retired := range retirements {
				select {
				case <-retired:
				case <-timer.C:
					// The commit may have succeeded, but retirement is unconfirmed.
					return
				}
			}
		}
		_ = writeFrame(c, PairingRevocation{Type: req.Type, Version: wireVersion, Instance: req.Instance, ID: req.ID, Result: result})
	}
}

func PairList(ctx context.Context) (PairingList, error) {
	var list PairingList
	status, fields, err := pairingRequest(ctx, "pairlist", "", &list)
	if err != nil {
		return PairingList{}, err
	}
	if len(fields) != 5 || list.Type != "pairlist" || list.Version != wireVersion ||
		list.Instance != status.Instance || list.Result != "listed" || list.Installations == nil {
		return PairingList{}, pairing.ErrUnavailable
	}
	var records []json.RawMessage
	if json.Unmarshal(fields["installations"], &records) != nil {
		return PairingList{}, pairing.ErrUnavailable
	}
	previous := ""
	for _, raw := range records {
		var record pairing.Installation
		recordFields, err := decodeFields(raw, &record)
		if err != nil || len(recordFields) != 3 || !pairing.ValidInstallationID(record.ID) || record.ID <= previous ||
			!validTextLength(record.Device, 128) || !validTextLength(record.App, 128) {
			return PairingList{}, pairing.ErrUnavailable
		}
		previous = record.ID
	}
	return list, nil
}

func PairRevoke(ctx context.Context, id string) (PairingRevocation, error) {
	return changePairing(ctx, "pairrevoke", id, "revoked")
}

func PairCoreRelay(ctx context.Context, id string, enabled bool) (PairingRevocation, error) {
	if enabled {
		return changePairing(ctx, "coregrant", id, "granted")
	}
	return changePairing(ctx, "corerevoke", id, "revoked")
}

func changePairing(ctx context.Context, operation, id, success string) (PairingRevocation, error) {
	if !pairing.ValidInstallationID(id) {
		return PairingRevocation{}, errors.New("invalid pairing installation ID")
	}
	var reply PairingRevocation
	status, fields, err := pairingRequest(ctx, operation, id, &reply)
	if err != nil {
		return PairingRevocation{}, err
	}
	if len(fields) != 5 || reply.Type != operation || reply.Version != wireVersion ||
		reply.Instance != status.Instance || reply.ID != id {
		return PairingRevocation{}, pairing.ErrUnavailable
	}
	switch reply.Result {
	case success:
		return reply, nil
	case "not-found":
		return PairingRevocation{}, pairing.ErrInstallationNotFound
	default:
		return PairingRevocation{}, pairing.ErrUnavailable
	}
}

func pairingRequest(ctx context.Context, operation, id string, reply any) (Status, map[string]json.RawMessage, error) {
	return protectedControlRequest(ctx, request{Type: operation, ID: id}, reply)
}

func protectedControlRequest(ctx context.Context, req request, reply any) (Status, map[string]json.RawMessage, error) {
	n, err := newNative()
	if err != nil {
		return Status{}, nil, err
	}
	conn, _, err := n.dial(ctx, false)
	if err != nil {
		return Status{}, nil, err
	}
	defer conn.Close()
	if conn.SetDeadline(controlDeadline(ctx, messageTimeout)) != nil {
		return Status{}, nil, pairing.ErrUnavailable
	}
	reader := bufio.NewReaderSize(conn, maxFrame)
	status, err := query(conn, reader)
	if err != nil || status.State != "ready" || status.PairingProfile == "" {
		return Status{}, nil, pairing.ErrUnavailable
	}
	req.Version, req.Instance = wireVersion, status.Instance
	if conn.SetDeadline(controlDeadline(ctx, messageTimeout)) != nil || writeFrame(conn, req) != nil {
		return Status{}, nil, pairing.ErrUnavailable
	}
	fields, err := readFrame(reader, reply)
	if err != nil {
		return Status{}, nil, pairing.ErrUnavailable
	}
	return status, fields, nil
}
