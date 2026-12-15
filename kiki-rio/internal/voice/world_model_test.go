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
	for _, offer := range []string{"world-model/1", "world-model/2"} {
		t.Run(offer, func(t *testing.T) { replayWorld(t, offer) })
	}
}

func replayWorld(t *testing.T, offer string, guided ...*instructionReplay) {
	binary := os.Getenv("KIKI_TEST_CORE_REPLAY_BINARY")
	if binary == "" {
		t.Skip("set KIKI_TEST_CORE_REPLAY_BINARY to runtime tests")
	}
	core := openRustReplay(t, binary, "protected_rio_transport::verified_core_relay::tests::replay_integration_condition_alert")
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(c *serviceConfig) {
		c.mode = "general"
		if len(guided) != 0 {
			c.memoryLoaded = guided[0].loaded
			c.observeSelectedRelay = guided[0].observe
		}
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
	features = append(features, coreRelayRecordsFeature, offer)
	client.send(object{"type": "hello", "request_id": 1, "version": 3, "optional_features": features})
	hello := client.read("hello_reply")
	if features := hello["optional_features"].([]any); slices.Contains(features, any(offer)) != (offer == worldFeature) || !slices.Contains(features, coreRelayRecordsFeature) {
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
	if offer != worldFeature {
		if pub.world != nil || pub.data["world_model"] != nil || pub.data["activity_definition"] == nil {
			t.Fatal(pub.data)
		}
		client.send(pub.data)
		reply := fixtureReadUntil(client, "core_relay_publish_reply", nil)
		if reply["result"] != "ok" {
			t.Fatal(reply)
		}
		core.send(reply)
		return
	}
	if pub.world == nil || pub.world.Hz != 10 || pub.world.Fields[key.Field].Unit != "ft" {
		t.Fatal(pub.world)
	}
	client.send(pub.data)
	reply := fixtureReadUntil(client, "core_relay_publish_reply", nil)
	if reply["result"] != "ok" {
		t.Fatal(reply)
	}
	if len(guided) != 0 {
		guided[0].start(t, client, initial, pub.data)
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
	elapsed := worldmodel.Key{Field: "mission.elapsed_s"}
	before, _ := r.world.Read(0)
	row := before.Rows[elapsed]
	if before.Definition.Fields[elapsed.Field].Source != "DCS model time" || before.Definition.Fields[elapsed.Field].Tolerance != 1 || row.Value != "[3600,2]" {
		t.Fatal(before)
	}
	// Virtual receipt 600ms after capture, at a different monotonic origin.
	origin := time.Unix(12345, 0)
	receipt := origin.Add(600 * time.Millisecond)
	mapping := worldmodel.ClockMapping{Scope: before.Scope, AtMS: row.AtMS, Observed: origin, Uncertainty: 0}
	reader := func() worldmodel.Projection { return r.world.ReadClock(elapsed, receipt, &mapping) }
	// Independent readers on the same store must not advance each other's anchor.
	other := make(chan worldmodel.Projection, 1)
	go func(m worldmodel.ClockMapping) { other <- r.world.ReadClock(elapsed, receipt, &m) }(mapping)
	a, b := reader(), <-other
	if a != b || !a.Usable || a.Measured != 3600 || a.Estimate != 3601.2 || a.ErrorBound != 1 || a.Sample != row {
		t.Fatal(a, b)
	}
	mapping.Uncertainty = 600 * time.Millisecond
	if delayed := reader(); delayed.Usable || !delayed.Bounded || delayed.ErrorBound != 2.2 {
		t.Fatal(delayed)
	}
	if unknown := r.world.ReadClock(elapsed, receipt, nil); !unknown.HasMeasurement || unknown.Bounded || unknown.Usable {
		t.Fatal(unknown)
	}
	local := worldmodel.Key{Field: "mission.local.date"}
	utc := worldmodel.Key{Field: "mission.utc.date"}
	if before.Rows[local].Value != `"2025-01-01"` || before.Rows[utc].Value != `"2024-12-31"` {
		t.Fatal(before)
	}
	lost := apply(worldDelta, "null")
	after, _ := r.world.Read(0)
	if after.Rows[elapsed] != row || after.Rows[local] != before.Rows[local] || after.Rows[utc].Value != "null" {
		t.Fatal(after)
	}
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
	recovered, _ := r.world.Read(0)
	mapping.AtMS = 200
	mapping.Uncertainty = 0
	if got := reader(); !got.HasMeasurement || got.Measured != 3600.4 || got.Usable || got.Sample.AtMS != 200 || recovered.Rows[utc].Value != before.Rows[local].Value {
		t.Fatal(got, recovered)
	}
	if len(guided) != 0 {
		guided[0].check(t, client, f)
	}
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
