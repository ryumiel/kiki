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
			p, protocol, err := connectConversationFixture(t, ctx, service.local, pin, credential, deviceConversationProtocol)
			if err != nil || protocol != deviceConversationProtocol {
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
	admit := func(_ net.Conn, write func() error) (func(), error) {
		admissions <- struct{}{}
		return nil, write()
	}
	service, _ := serveConversationFixture(t, ctx, host, voice.Lifecycle{Admit: admit})
	for _, version := range []int{2, 4} {
		p, _, err := connectConversationFixture(t, ctx, service.local, pin, credential, deviceConversationProtocol)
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

func TestPendingIncompatibleHelloDoesNotReserveSharedMedia(t *testing.T) {
	host, incompatible, compatible := managementFixture(t)
	cert, pin, err := hostCertificate(make([]byte, ed25519.SeedSize))
	if err != nil {
		t.Fatal(err)
	}
	host.tls, host.pin = hostTLSConfig(cert), pin
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	service, _ := serveConversationFixture(t, ctx, host, voice.Lifecycle{})
	connect := func(credential request) protectedConversationPeer {
		t.Helper()
		p, _, err := connectConversationFixture(t, ctx, service.local, pin, credential, deviceConversationProtocol)
		if err != nil {
			t.Fatal(err)
		}
		if err := p.conn.SetDeadline(time.Now().Add(4 * time.Second)); err != nil {
			t.Fatal(err)
		}
		return p
	}
	bad := connect(incompatible)
	// Prove the first connection has reached the voice reader while its
	// incompatible hello is still pending.
	deadline := time.Now().Add(time.Second)
	for {
		var claimed bool
		host.mu.Lock()
		ref := EnrollmentRef{incompatible.ID, host.store.state.Installations[incompatible.ID].Generation}
		for conn := range host.connections[ref] {
			claimed = claimed || conn.retired != nil
		}
		host.mu.Unlock()
		if claimed {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("first transport never reached the voice reader")
		}
		time.Sleep(time.Millisecond)
	}

	good := connect(compatible)
	good.hello()
	good.read("conversation_snapshot")
	good.read("conversation_ready")
	good.send(map[string]any{"type": "media_ready", "request_id": 2, "ready": true})
	if reply := good.read("reply"); reply["result"] != "ok" {
		t.Fatalf("compatible peer lost the media attachment: %v", reply)
	}
	good.read("status")

	bad.send(map[string]any{"type": "hello", "request_id": 1, "version": 4})
	if reply := bad.read("hello_reply"); reply["reason"] != "unsupported_version" {
		t.Fatalf("invalid version reply: %v", reply)
	}
	assertConfirmationStreamClosed(t, bad)
	good.heartbeat()
}

func assertConfirmationStreamClosed(t *testing.T, p protectedConversationPeer) {
	t.Helper()
	if line, err := p.reader.ReadBytes('\n'); err == nil {
		t.Fatalf("unauthorized or incompatible peer received %s", line)
	} else if timeout, ok := err.(net.Error); ok && timeout.Timeout() {
		t.Fatal("unauthorized or incompatible peer remained connected")
	}
}
