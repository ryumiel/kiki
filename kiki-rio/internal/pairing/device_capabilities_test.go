package pairing

import (
	"context"
	"crypto/ed25519"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

func TestDeviceCapabilitiesRequireDevicePairingAndFollowEnrollment(t *testing.T) {
	host, first, second := managementFixture(t)
	cert, pin, err := hostCertificate(make([]byte, ed25519.SeedSize))
	requireError(t, err, nil)
	host.tls, host.pin = hostTLSConfig(cert), pin
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	listeners, _ := serveConversationFixture(t, ctx, host, voice.Lifecycle{})
	connect := func(credential request, offer bool) protectedConversationPeer {
		t.Helper()
		p, chosen, err := connectConversationFixture(t, ctx, listeners.local, pin, credential, deviceConversationProtocol)
		requireError(t, err, nil)
		if chosen != deviceConversationProtocol {
			t.Fatalf("negotiated %q, want %q", chosen, deviceConversationProtocol)
		}
		requireError(t, p.conn.SetDeadline(time.Now().Add(4*time.Second)), nil)
		message := map[string]any{"type": "hello", "request_id": 1, "version": 3}
		if offer {
			message["optional_features"] = []string{"device-capabilities/2"}
		}
		p.send(message)
		hello := p.read("hello_reply")
		hasDevice := false
		if list, ok := hello["optional_features"].([]any); ok {
			for _, id := range list {
				hasDevice = hasDevice || id == "device-capabilities/2"
			}
		}
		if hasDevice != offer {
			t.Fatalf("wrong advertisement: %v", hello)
		}
		p.read("status")
		p.read("conversation_snapshot")
		p.read("conversation_ready")
		return p
	}
	count := func(p protectedConversationPeer, want int) {
		t.Helper()
		view := p.read("capability_availability")
		if got := len(view["providers"].([]any)); got != want {
			t.Fatalf("provider count %d, want %d: %v", got, want, view)
		}
	}
	publish := func(p protectedConversationPeer, readOnly any, want string) {
		t.Helper()
		p.send(map[string]any{"type": "capability_publish_v2", "context": map[string]any{}, "request_id": 2,
			"capabilities": []map[string]any{{"id": "clock", "readOnly": readOnly,
				"tool": map[string]any{"type": "function", "name": "clock", "description": "Read clock",
					"parameters": map[string]any{"type": "object", "properties": map[string]any{},
						"required": []string{}, "additionalProperties": false}}}}})
		if reply := p.read("capability_publish_reply"); reply["result"] != want {
			t.Fatalf("publication result %v, want %s", reply, want)
		}
	}

	base := connect(first, false)
	base.heartbeat()
	requireError(t, base.conn.Close(), nil)
	local := connect(first, true)
	count(local, 0)
	publish(local, true, "ok")
	count(local, 1)
	module := connect(second, true)
	count(module, 1)
	publish(module, true, "ok")
	count(module, 2)
	count(local, 2)

	publish(module, 1, "invalid")
	publish(local, 1, "invalid")
	replacement := connect(second, true)
	count(replacement, 1)
	count(module, 1)
	count(local, 1)
	publish(module, true, "unavailable")
	publish(replacement, true, "ok")
	count(replacement, 2)
	count(module, 2)
	count(local, 2)

	retired, err := host.Revoke(host.revocationHandle(second.ID, host.store.state.Installations[second.ID].Generation))
	requireError(t, err, nil)
	if len(retired) != 2 {
		t.Fatalf("expected both attachments to retire, got %d", len(retired))
	}
	for _, done := range retired {
		select {
		case <-done:
		case <-ctx.Done():
			t.Fatal("revoked attachment did not retire")
		}
	}
	count(local, 1)
	local.heartbeat()
}
