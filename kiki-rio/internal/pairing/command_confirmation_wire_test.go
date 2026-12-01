package pairing

import (
	"context"
	"crypto/ed25519"
	"net"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

func TestSharedCommandConfirmationRequiresMutualFeature(t *testing.T) {
	host, credential, _ := managementFixture(t)
	cert, pin, err := hostCertificate(make([]byte, ed25519.SeedSize))
	if err != nil {
		t.Fatal(err)
	}
	host.tls, host.pin = hostTLSConfig(cert), pin
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	service, _ := serveConversationFixture(t, ctx, host, voice.Lifecycle{})
	for _, trial := range []struct {
		name       string
		advertised []string
		negotiated bool
	}{
		{name: "omitted"},
		{name: "empty", advertised: []string{}},
		{name: "unknown", advertised: []string{"future-feature/7"}},
		{name: "mutual", advertised: []string{"command-confirmation-default/1", "future-feature/7"}, negotiated: true},
	} {
		t.Run(trial.name, func(t *testing.T) {
			p, protocol, err := connectConversationFixture(t, ctx, service.local, pin, credential, conversationProtocol)
			if err != nil || protocol != conversationProtocol {
				t.Fatalf("connect shared peer: %s, %v", protocol, err)
			}
			defer p.conn.Close()
			if err := p.conn.SetDeadline(time.Now().Add(2 * time.Second)); err != nil {
				t.Fatal(err)
			}
			hello := map[string]any{"type": "hello", "request_id": 1, "version": 3}
			if trial.advertised != nil {
				hello["optional_features"] = trial.advertised
			}
			p.send(hello)
			reply := p.read("hello_reply")
			if got := reply["optional_features"]; len(trial.advertised) == 0 && got != nil {
				t.Fatalf("featureless peer got advertisements: %v", got)
			}
			p.read("status")
			p.read("conversation_snapshot")
			p.read("conversation_ready")
			p.heartbeat()
			p.send(map[string]any{"type": "command_confirmation_default_set", "request_id": 2, "value": false})
			if trial.negotiated {
				reply := p.read("command_confirmation_default_reply")
				if reply["result"] != "ok" || reply["value"] != false || reply["request_id"] != float64(2) {
					t.Fatalf("negotiated setter did not acknowledge false: %v", reply)
				}
				p.heartbeat()
			} else {
				assertConfirmationStreamClosed(t, p)
			}
			if value, err := host.CommandConfirmationDefault(nil); err != nil || value == trial.negotiated {
				t.Fatalf("local value after %s request: %t, %v", trial.name, value, err)
			}
		})
	}
}

func TestIncompatibleSharedHelloRepliesBeforeJoin(t *testing.T) {
	host, credential, _ := managementFixture(t)
	cert, pin, err := hostCertificate(make([]byte, ed25519.SeedSize))
	if err != nil {
		t.Fatal(err)
	}
	host.tls, host.pin = hostTLSConfig(cert), pin
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	admissions := make(chan struct{}, 1)
	admit := func(write func() error) error {
		admissions <- struct{}{}
		return write()
	}
	service, _ := serveConversationFixture(t, ctx, host, voice.Lifecycle{Admit: admit, Observe: admit})
	for _, version := range []int{2, 4} {
		p, _, err := connectConversationFixture(t, ctx, service.local, pin, credential, conversationProtocol)
		if err != nil {
			t.Fatal(err)
		}
		if err := p.conn.SetDeadline(time.Now().Add(2 * time.Second)); err != nil {
			t.Fatal(err)
		}
		p.send(map[string]any{"type": "hello", "request_id": 1, "version": version})
		reply := p.read("hello_reply")
		if len(reply) != 5 || reply["version"] != float64(3) || reply["result"] != "invalid" ||
			reply["reason"] != "unsupported_version" || reply["request_id"] != float64(1) {
			t.Fatalf("incompatible version %d returned %v", version, reply)
		}
		assertConfirmationStreamClosed(t, p)
	}
	select {
	case <-admissions:
		t.Fatal("an incompatible client joined")
	default:
	}
}

func assertConfirmationStreamClosed(t *testing.T, p protectedConversationPeer) {
	t.Helper()
	if line, err := p.reader.ReadBytes('\n'); err == nil {
		t.Fatalf("unauthorized or incompatible peer received %s", line)
	} else if timeout, ok := err.(net.Error); ok && timeout.Timeout() {
		t.Fatal("unauthorized or incompatible peer remained connected")
	}
}
