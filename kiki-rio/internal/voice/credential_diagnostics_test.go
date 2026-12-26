package voice

import (
	"context"
	"testing"
)

func TestCredentialDiagnosisOnlyReachesOriginalStart(t *testing.T) {
	for _, tc := range []struct {
		name, reason string
		cause        error
		replacement  bool
		expired      bool
		managed      bool
	}{
		{"definite OpenAI", "openai_auth_required", errOpenAIAuthRequired, false, false, false},
		{"definite Grok", "grok_key_required", errGrokKeyRequired, false, false, false},
		{"generic provider failure", "provider_unavailable", errPersonalSetup, false, false, false},
		{"expired setup", "provider_unavailable", errOpenAIAuthRequired, false, true, false},
		{"managed listener", "provider_unavailable", errGrokKeyRequired, false, false, true},
		{"replacement client", "provider_unavailable", errOpenAIAuthRequired, true, false, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			s := &voiceService{config: serviceConfig{credentialDiagnostics: true}}
			if tc.managed {
				s.config.lifecycle = &Lifecycle{}
			}
			var received []object
			newPeer := func() *voiceAttachment {
				return &voiceAttachment{attachment: &attachment{hello: true, session: &s.state, send: func(message object) error {
					received = append(received, message)
					return nil
				}}}
			}
			origin := newPeer()
			origin.conn = &supervisedRelayConn{}
			s.current = origin
			if tc.replacement {
				s.current = newPeer()
			}
			op := &voiceOperation{origin: origin, start: command{data: object{"request_id": 7}}, setupCtx: ctx, cancel: cancel}
			s.operation = op
			if tc.expired {
				cancel()
			}
			s.setupFinished(setupResult{operation: op, err: tc.cause})
			if s.operation != nil || len(received) == 0 {
				t.Fatal("failed Start did not settle")
			}
			if tc.replacement {
				if len(received) != 1 || received[0]["type"] != "status" || received[0]["reason"] != tc.reason {
					t.Fatalf("replacement received %#v", received)
				}
				return
			}
			reply := received[0]
			if reply["type"] != "reply" || reply["request_id"] != 7 || reply["reason"] != tc.reason || reply["result"] != "not_ready" || reply["operation_id"] != nil {
				t.Fatalf("Start reply: %#v", reply)
			}
			if tc.reason != "provider_unavailable" && len(received) != 1 {
				t.Fatalf("credential diagnosis escaped the matching reply: %#v", received)
			}
		})
	}
}
