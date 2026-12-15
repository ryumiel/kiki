package voice

import (
	"bufio"
	"encoding/json"
	"net"
	"os"
	"slices"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

func TestWorldModelNativeReplay(t *testing.T) {
	binary := os.Getenv("KIKI_TEST_CORE_REPLAY_BINARY")
	if binary == "" {
		t.Skip("set KIKI_TEST_CORE_REPLAY_BINARY to runtime tests")
	}
	core := openRustReplay(t, binary, "protected_rio_transport::verified_core_relay::tests::replay_integration_condition_alert")
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(c *serviceConfig) {
		c.mode = "general"
		c.clientPolicy = true
		c.coreRelayGrant = func(e capabilityEnrollment) (coreRelayGrant, bool) {
			return coreRelayGrant{coreRef: fixtureCoreRef, name: "Fixture Integration"}, e.device == ([16]byte{1})
		}
	})
	conn, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if err := conn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	client := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	features := []string{activityFeature, coreRelayFeature, capabilityFeature, voiceHandoffFeature, clientActivityFeature,
		coreActivityFeature, coreRelayNoticeFeature}
	features = append(features, coreRelayRecordsFeature, worldFeature)
	client.send(object{"type": "hello", "request_id": 1, "version": 3, "optional_features": features})
	hello := client.read("hello_reply")
	if features := hello["optional_features"].([]any); !slices.Contains(features, worldFeature) || !slices.Contains(features, coreRelayRecordsFeature) {
		t.Fatal(hello)
	}
	initial := fixtureReadUntil(client, "conversation_snapshot", nil)
	fixtureReadUntil(client, "conversation_ready", nil)
	core.send(object{"world": true, "conversation_id": initial["conversation_id"], "optional_features": hello["optional_features"]})
	decodeFrame := func(kind string) command {
		raw, err := json.Marshal(core.read(kind))
		if err != nil {
			t.Fatal(err)
		}
		c, err := decodeShared(raw, true)
		if err != nil || c.invalidCapabilityBody {
			t.Fatalf("decode %s: %v %s", kind, err, raw)
		}
		return c
	}
	pub := decodeFrame(coreRelayPublish)
	key := worldmodel.Key{Field: "flight.altitude"}
	if pub.world == nil || pub.world.Hz != 10 || pub.world.Fields[key.Field].Unit != "ft" {
		t.Fatal(pub.world)
	}
	client.send(pub.data)
	reply := fixtureReadUntil(client, "core_relay_publish_reply", nil)
	if reply["result"] != "ok" {
		t.Fatal(reply)
	}
	provider := reply["provider_id"].(string)
	publication := reply["publication_id"].(string)
	state := newCoreRelayState(provider, nil)
	state.publish(pub.data["source_instance_id"].(string), 0)
	if relayPublicationID(publication) != state.current.id {
		t.Fatal(reply)
	}
	def, _ := decodeDefinition(pub.data["activity_definition"].(object), 8192)
	r := &attachedCoreRelay{world: worldmodel.New(worldmodel.Scope{Provider: provider, Publication: state.current.id, Revision: def.revision}, pub.world), state: state, definition: def, available: true}
	p := &voiceAttachment{coreRelay: r, attachment: &attachment{activityFeatures: []string{worldFeature}}}
	s := &voiceService{}
	if _, ok := r.world.Read(0); ok {
		t.Fatal("negotiation supplied data")
	}
	core.send(reply)
	apply := func(kind, want string) worldmodel.Sample {
		c := decodeFrame(kind)
		client.send(c.data)
		if err := s.handleCoreRelay(p, c); err != nil {
			t.Fatal(err)
		}
		v, ok := r.world.Read(0)
		row := v.Rows[key]
		raw := c.data["rows"].([]any)[0].([]any)
		if !ok || v.Scope.Provider != provider || v.Definition.Fields[key.Field].Unit != "ft" || row.Value != want || row.Proof != raw[4] || float64(row.AtMS) != raw[3] || s.operation != nil || len(state.pending) != 0 {
			t.Fatalf("unexpected sample or side effect %+v", v)
		}
		return row
	}
	first := apply(worldSnapshot, "1200")
	lost := apply(worldDelta, "null")
	if lost.Broken == 0 || lost.Proof == first.Proof {
		t.Fatal(lost)
	}
	client.send(object{"type": worldDelta, "base": 3, "version": 4, "provider_id": provider, "publication_id": publication, "definition_revision": def.revision, "rows": []any{}, "deleted": []any{}})
	request := fixtureReadUntil(client, "world_resync", nil)
	if request["definition_revision"] != def.revision || request["publication_id"] != publication {
		t.Fatal(request)
	}
	core.send(request)
	apply(worldSnapshot, "0")
}

func TestWorldModelForeignFrames(t *testing.T) {
	provider := newConversationID()
	state := newCoreRelayState(provider, nil)
	state.publish("current", 0)
	d := &worldmodel.Definition{Fields: map[string]worldmodel.Field{"altitude": {Kind: "number"}}}
	r := &attachedCoreRelay{state: state, world: worldmodel.New(worldmodel.Scope{Provider: provider, Publication: 1}, d), available: true, definition: activityDefinition{revision: "current"}}
	p := &voiceAttachment{attachment: &attachment{}}
	m := object{"type": worldSnapshot, "provider_id": provider, "publication_id": "00000000000000000000000000000001", "definition_revision": "current", "complete": true, "rows": []any{[]any{"altitude", nil, 0., 0., "proof", false}}, "version": 1.}
	if r.receiveWorld(p, m) == nil {
		t.Fatal("unnegotiated")
	}
	p.activityFeatures = []string{worldFeature}
	if err := r.receiveWorld(p, m); err != nil {
		t.Fatal(err)
	}
	m["version"] = 2.
	for key, foreign := range map[string]string{"provider_id": newConversationID(), "publication_id": "00000000000000000000000000000002", "definition_revision": "old"} {
		saved := m[key]
		m[key] = foreign
		if err := r.receiveWorld(p, m); err != nil {
			t.Fatal(err)
		}
		if v, ok := r.world.Read(0); !ok || v.Version != 1 {
			t.Fatal("foreign scope replaced baseline", key)
		}
		m[key] = saved
	}
}
