package voice

import (
	"bufio"
	"net"
	"testing"
	"time"
)

func TestScopedRelayObservationOrder(t *testing.T) {
	for _, source := range []string{"fixture-blue", "fixture-green"} {
		t.Run(source, func(t *testing.T) {
			relay := &attachedCoreRelay{state: newCoreRelayState("provider", nil), available: true, scope: "A", transition: 1}
			relay.state.publish(source, 0)
			s := &voiceService{}
			stamp := func(revision, token, other string) object {
				return object{"provider_id": "provider", "publication_id": "00000000000000000000000000000001", "context_scope_id": "A", "observation_revision": revision, "observation_validity": object{"first": token, "other": other}}
			}
			a := stamp("1", "old", "x")
			b := stamp("2", "old", "y")
			p, ok := decodeRelayProof(object{"context_scope_id": "A", "dependencies": object{"first": "old"}})
			if !ok || !s.observeRelay(relay, b) || !s.observeRelay(relay, a) || relay.observation != 2 || relay.validity["other"] != "y" || !p.matches(*relay.admission(), relay.validity) {
				t.Fatal("late read reverted a newer unrelated token")
			}
			if !s.observeRelay(relay, b) || s.observeRelay(relay, stamp("2", "conflict", "y")) {
				t.Fatal("duplicate/conflict handling")
			}
			if !s.observeRelay(relay, stamp("3", "recovered", "y")) || !s.observeRelay(relay, a) || p.matches(*relay.admission(), relay.validity) {
				t.Fatal("retired dependency revived")
			}
			original := *relay.admission()
			replacement := *relay
			if original == *replacement.admission() {
				t.Fatal("another owner inherited admission")
			}
			relay.state.publish(source, 1)
			if s.observeRelay(relay, stamp("4", "bad", "x")) || relay.observation != 3 {
				t.Fatal("retired result mutated current publication")
			}
		})
	}
	for _, bad := range []any{nil, object{}, object{"context_scope_id": "one", "dependencies": object{}}} {
		if _, valid := decodeRelayProof(bad); valid {
			t.Fatal("missing proof accepted")
		}
	}
}

func TestScopedRelayLateReadSettlesWithoutRewinding(t *testing.T) {
	for _, changed := range []bool{false, true} {
		relay := &attachedCoreRelay{state: newCoreRelayState("provider", nil), available: true, scope: "one", calls: map[coreRelayCallRef]relayCompletion{}}
		relay.state.publish("fixture", 0)
		s := &voiceService{}
		s.shared.id = "conversation"
		call := relay.state.queue(s.shared.id, 1)
		call.readOnly = true
		if !call.beginWrite() {
			t.Fatal("dispatch")
		}
		count := 0
		relay.calls[call.ref] = relayCompletion{timer: time.NewTimer(time.Hour), finish: func(result string, output object) {
			count++
			proof, ok := decodeRelayProof(output["observation"])
			if result != "executed" || !ok || proof.matches(*relay.admission(), relay.validity) == changed {
				t.Fatal("incorrect settlement or dependency comparison")
			}
		}}
		token := "v1"
		if changed {
			token = "v2"
		}
		validity := object{"provider_id": "provider", "publication_id": "00000000000000000000000000000001", "context_scope_id": "one", "observation_revision": "2", "observation_validity": object{"sensor": token, "other": "new"}}
		p := &voiceAttachment{coreRelay: relay}
		if err := s.handleCoreRelay(p, command{kind: coreRelayObservationValidity, data: validity}); err != nil {
			t.Fatal(err)
		}
		result := object{"provider_id": "provider", "publication_id": validity["publication_id"], "conversation_id": s.shared.id, "call_id": "1", "result": "executed", "context_scope_id": "one", "observation_revision": "1", "observation_validity": object{"sensor": "v1", "other": "old"}, "output": object{"observation": object{"context_scope_id": "one", "dependencies": object{"sensor": "v1"}}, "data": object{}}}
		for range 2 {
			if err := s.handleCoreRelay(p, command{kind: coreRelayResult, data: result}); err != nil {
				t.Fatal(err)
			}
		}
		if count != 1 || relay.observation != 2 || relay.validity["other"] != "new" {
			t.Fatal("late read changed validity or settled twice")
		}
	}
}

func TestObsoleteScopedPeersRequireUpgrade(t *testing.T) {
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener { return &capabilityFixtureListener{Listener: ln} }, nil, func(c *serviceConfig) {})
	for _, feature := range []string{"dcs-core-relay/2", "activity-selection/1"} {
		conn, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { conn.Close() })
		if err := conn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
			t.Fatal(err)
		}
		p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
		p.send(object{"type": "hello", "request_id": 1, "version": 3, "optional_features": []string{feature}})
		reply := p.read("hello_reply")
		if reply["result"] != "invalid" || reply["reason"] != "upgrade_required" {
			t.Fatal(reply)
		}
	}
}
