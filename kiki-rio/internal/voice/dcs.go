package voice

import (
	"context"
	"encoding/json"
	"time"

	"github.com/coder/websocket"
	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
)

type coreAttachmentContextKey struct{}

type coreBinding = coremodule.Binding
type coreContext = coremodule.Snapshot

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
	if state, err := readCoreContext(ctx, route); err == nil && state.Usable() {
		probeCoreControl(ctx, route, attachment)
	} else {
		route.coreReadyAt().Store(0)
	}
}

func dcsOutcome(outcome, reason string) object {
	return object{"outcome": outcome, "reason": reason}
}

func writeJSONMessage(ctx context.Context, conn *websocket.Conn, message object) error {
	raw, err := json.Marshal(message)
	if err != nil {
		return err
	}
	return conn.Write(ctx, websocket.MessageText, raw)
}
