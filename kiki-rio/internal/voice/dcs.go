package voice

import (
	"context"
	"encoding/json"

	"github.com/coder/websocket"
)

type coreAttachmentContextKey struct{}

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
