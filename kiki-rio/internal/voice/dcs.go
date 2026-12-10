package voice

import (
	"context"
	"crypto/rand"
	"encoding/json"
	"fmt"
	"time"

	"github.com/coder/websocket"
	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
)

type coreAttachmentContextKey struct{}

type coreBinding coremodule.Binding

func (b coreBinding) matches(current coreBinding) bool {
	return b.Instance != "" && b.Instance == current.Instance && b.Mission != nil && current.Mission != nil &&
		*b.Mission != "" && *b.Mission == *current.Mission && b.Revision == current.Revision && b.Sequence == current.Sequence
}

type coreContext struct {
	PilotAlertObservation   *pilotAlertObservation `json:"pilot_alert_observation"`
	MissionTimerCompletions []string               `json:"mission_timer_completions"`
	Observation             string                 `json:"observation_id"`
	ObservationValidity     map[string]string      `json:"observation_validity"`
	ReferenceRevision       uint64                 `json:"reference_revision"`
	Binding                 coreBinding            `json:"binding"`
	Aircraft                *struct {
		ID      string `json:"id"`
		Profile string `json:"profile_revision"`
	} `json:"aircraft"`
	Lifecycle struct {
		Status string `json:"status"`
	} `json:"lifecycle"`
	Sources []struct {
		ID        string `json:"source_id"`
		Connected bool   `json:"connected"`
		Stale     bool   `json:"stale"`
	} `json:"sources"`
}

func (c coreContext) fresh(source string) bool {
	for _, candidate := range c.Sources {
		if candidate.ID == source {
			return candidate.Connected && !candidate.Stale
		}
	}
	return false
}

func coreStatus(route coreRoute) string {
	stamp := route.coreReadyAt().Load()
	if stamp != 0 && time.Since(time.Unix(0, stamp)) < providerIOTimeout {
		return "ready"
	}
	return "unavailable"
}

func probeCoreControl(ctx context.Context, route coreRoute, attachment *integrationDCSConn) {
	control, err := route.connect(ctx, attachment)
	if err != nil {
		route.coreReadyAt().Store(0)
		return
	}
	control.CloseNow()
	route.coreReadyAt().Store(time.Now().UnixNano())
}

func probeCore(ctx context.Context, route coreRoute, attachment *integrationDCSConn) {
	gate := route.coreControlGate()
	select {
	case gate <- struct{}{}:
		defer func() { <-gate }()
	default:
		// An action already owns the only control peer.
		return
	}
	ctx, cancel := context.WithTimeout(ctx, time.Second)
	defer cancel()
	if state, err := readCoreContext(ctx, route); err == nil && state.usable() {
		probeCoreControl(ctx, route, attachment)
	} else {
		route.coreReadyAt().Store(0)
	}
}

func dcsOutcome(outcome, reason string) object {
	return object{"outcome": outcome, "reason": reason}
}

func coreTrace() (string, error) {
	var id [16]byte
	if _, err := rand.Read(id[:]); err != nil {
		return "", err
	}
	id[6] = id[6]&0x0f | 0x40
	id[8] = id[8]&0x3f | 0x80
	return fmt.Sprintf("%x-%x-%x-%x-%x", id[:4], id[4:6], id[6:8], id[8:10], id[10:]), nil
}

func writeJSONMessage(ctx context.Context, conn *websocket.Conn, message object) error {
	raw, err := json.Marshal(message)
	if err != nil {
		return err
	}
	return conn.Write(ctx, websocket.MessageText, raw)
}
