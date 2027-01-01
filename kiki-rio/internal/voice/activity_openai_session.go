package voice

import (
	"context"
	"encoding/json"
	"time"
	"unicode/utf8"

	"github.com/coder/websocket"
)

func (s personalSetup) openActivityText(ctx context.Context, access string, config object) (*websocket.Conn, error) {
	ctx, cancel := context.WithTimeout(ctx, realtimeSetupTimeout)
	defer cancel()
	credential, err := s.mint(ctx, access)
	if err != nil || setupExpiredAt(ctx, time.Now()) || !credential.eligible(s.now()) {
		return nil, errPersonalSetup
	}
	protocols := []string{"realtime", "openai-insecure-api-key." + credential.Value}
	conn, resp, err := websocket.Dial(ctx, personalRealtimeURL, &websocket.DialOptions{HTTPClient: s.client, Subprotocols: protocols, CompressionMode: websocket.CompressionDisabled})
	if err != nil {
		return nil, errPersonalSetup
	}
	selected := resp.Header.Values("Sec-WebSocket-Protocol")
	if len(selected) != 1 || (selected[0] != protocols[0] && selected[0] != protocols[1]) || configureActivitySession(ctx, conn, config) != nil {
		conn.CloseNow()
		return nil, errPersonalSetup
	}
	return conn, nil
}

func configureActivitySession(ctx context.Context, conn *websocket.Conn, expected object) error {
	conn.SetReadLimit(maxLine)
	update, err := json.Marshal(object{"type": "session.update", "session": expected})
	r, _ := ctx.Value(activitySourceKey{}).(*activityReply)
	if err != nil || r != nil && (!r.guidance.awaitGrant(ctx) || !r.admitted() || !r.memory.valid()) ||
		setupExpiredAt(ctx, time.Now()) || conn.Write(ctx, websocket.MessageText, update) != nil {
		return errPersonalSetup
	}
	for !setupExpiredAt(ctx, time.Now()) {
		typ, raw, e := conn.Read(ctx)
		if e != nil || typ != websocket.MessageText || !utf8.Valid(raw) {
			return errPersonalSetup
		}
		var event struct {
			Type    string          `json:"type"`
			Session json.RawMessage `json:"session"`
		}
		if json.Unmarshal(raw, &event) != nil {
			return errPersonalSetup
		}
		if event.Type == "session.created" {
			continue
		}
		var actual, want object
		encoded, _ := json.Marshal(expected)
		if event.Type == "session.updated" && json.Unmarshal(event.Session, &actual) == nil && json.Unmarshal(encoded, &want) == nil && matchesActivitySessionFields(actual, want) && !setupExpiredAt(ctx, time.Now()) {
			return nil
		}
		return errPersonalSetup
	}
	return errPersonalSetup
}

func matchesActivitySessionFields(actual, want object) bool {
	if want["type"] == "transcription" && actual["type"] == "transcription" {
		transcription := func(session object) object {
			audio, _ := session["audio"].(object)
			input, _ := audio["input"].(object)
			fields, _ := input["transcription"].(object)
			return fields
		}
		if _, echoed := transcription(actual)["delay"]; !echoed {
			// The transcription ACK can omit the requested delay. Keep the
			// comparison strict when it is present, including a null value.
			delete(transcription(want), "delay")
		}
	}
	return matchesSessionFields(actual, want)
}
