package voice

import (
	"bufio"
	"encoding/json"
	"net"
	"os"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

func TestWorldModelNativeReplay(t *testing.T) {
	for _, offer := range []string{"world-model/1", "world-model/2"} {
		t.Run(offer, func(t *testing.T) { replayWorld(t, offer, nil) })
	}
}

func replayWorld(t *testing.T, offer string, guided *instructionReplay) {
	binary := os.Getenv("KIKI_TEST_CORE_REPLAY_BINARY")
	if binary == "" {
		t.Skip("set KIKI_TEST_CORE_REPLAY_BINARY to runtime tests")
	}
	core := openRustReplay(t, binary, "protected_rio_transport::verified_core_relay::tests::replay_integration_condition_alert")
	playWorldConnection(t, core, offer, "", guided)
}

func playWorldConnection(t *testing.T, core peer, offer, previousPlayer string, guided *instructionReplay) {
	t.Helper()
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(c *serviceConfig) {
		c.mode = "general"
		if guided != nil {
			c.memoryLoaded = guided.loaded
			c.observeSelectedRelay = guided.observe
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
	if pub.world == nil || pub.world.Hz != 10 || pub.world.Fields[key.Field].Unit != "ft" ||
		!slices.Equal(pub.world.Context, []string{"aircraft", "seat", "power", "wow"}) || pub.world.ChannelRoster != "radio.recipients" {
		t.Fatal(pub.world)
	}
	client.send(pub.data)
	reply := fixtureReadUntil(client, "core_relay_publish_reply", nil)
	if reply["result"] != "ok" {
		t.Fatal(reply)
	}
	if guided != nil {
		guided.start(t, client, initial, pub.data)
	}
	provider := reply["provider_id"].(string)
	publication := reply["publication_id"].(string)
	state := newCoreRelayState(provider, nil)
	state.publish(pub.data["source_instance_id"].(string), 0)
	if relayPublicationID(publication) != state.current.id {
		t.Fatal(reply)
	}
	def, _ := decodeDefinition(pub.data["activity_definition"].(object), 8192)
	scope := worldmodel.Scope{Provider: provider, Publication: state.current.id, Revision: def.revision,
		Instance: state.current.instance, Activity: def.id, Context: pub.data["context_scope_id"].(string)}
	r := &attachedCoreRelay{world: worldmodel.New(scope, pub.world), state: state, definition: def, available: true, scope: scope.Context, validity: relayObservationValidity(pub.data["observation_validity"])}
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
		if !ok || v.Scope.Provider != provider || v.Definition.Fields[key.Field].Unit != "ft" || row.Value != want || s.operation != nil || len(state.pending) != 0 {
			t.Fatalf("unexpected sample or side effect %+v", v)
		}
		for _, item := range c.data["rows"].([]any) {
			raw := item.([]any)
			target, _ := raw[1].(string)
			k := worldmodel.Key{Field: raw[0].(string), Target: target}
			got, exists := v.Rows[k]
			value, err := json.Marshal(raw[2])
			if err != nil || !exists || got.Value != string(value) || got.Proof != raw[4] ||
				float64(got.AtMS) != raw[3] || got.Changed != v.Version || raw[5] == true && got.Broken != v.Version {
				t.Fatalf("Rust row %v became %+v in Rio at version %d", raw, got, v.Version)
			}
		}
		return row
	}
	fuel := worldmodel.Key{Field: "fuel"}
	selected := worldmodel.Key{Field: "selected"}
	coverage := worldmodel.Key{Field: "destination.complete", Target: "terrain_airfield"}
	nameA := worldmodel.Key{Field: "destination.name", Target: "airfield:A"}
	nameB := worldmodel.Key{Field: "destination.name", Target: "airfield:B"}
	etaA := worldmodel.Key{Field: "destination.eta", Target: "airfield:A"}
	etaB := worldmodel.Key{Field: "destination.eta", Target: "airfield:B"}
	warningA := worldmodel.Key{Field: "warning", Target: "PLT_WARN_A"}
	warningB := worldmodel.Key{Field: "warning", Target: "PLT_WARN_B"}
	one := worldmodel.Key{Field: "radio.recipients", Target: "1"}
	two := worldmodel.Key{Field: "radio.recipients", Target: "2"}
	seat := worldmodel.Key{Field: "seat"}
	power := worldmodel.Key{Field: "power"}
	wow := worldmodel.Key{Field: "wow"}
	if previousPlayer != "" {
		apply(worldSnapshot, "null")
		v, ok := r.world.Read(0)
		if !ok || v.Rows[one].Changed != 0 || v.Rows[two].Changed != 0 || v.Rows[seat].Value != "null" || v.Version != 1 || v.Definition.Player == previousPlayer || v.Rows[fuel].Value != "null" ||
			v.Rows[selected].Value != "null" || v.Rows[nameA].Changed != 0 || v.Rows[warningA].Changed != 0 {
			t.Fatalf("seat recovery leaked evidence: %+v", v)
		}
		dme := worldmodel.Key{Field: "destination.eta", Target: "tacan:74X"}
		slot := worldmodel.Key{Field: "destination.eta", Target: "steer:WAY PT 1"}
		apply(worldDelta, "null")
		initialETA, _ := r.world.Read(0)
		// T/R qualification, raw display and stored coordinate recover in order.
		for _, pair := range [][2]worldmodel.Key{{dme, slot}, {dme, slot}, {dme, slot}, {slot, dme}} {
			apply(worldDelta, "null")
			after, _ := r.world.Read(0)
			old, got := initialETA.Rows[pair[0]], after.Rows[pair[0]]
			if old.Value == "" || old.Value == "null" || old.Value != got.Value || got.Broken != after.Version || got.Proof == old.Proof || initialETA.Rows[pair[1]] != after.Rows[pair[1]] {
				t.Fatalf("ETA recovery %v: %v -> %v, unrelated %v -> %v", pair, old, got, initialETA.Rows[pair[1]], after.Rows[pair[1]])
			}
			if initialETA.Rows[selected] != after.Rows[selected] {
				t.Fatal("distance recovery changed selected ID")
			}
			initialETA = after
		}
		apply(worldDelta, "null")
		waypoint, _ := r.world.Read(0)
		apply(worldDelta, "null")
		back, _ := r.world.Read(0)
		if waypoint.Rows[selected].Value != "\"steer:WAY PT 1\"" || back.Rows[selected].Value != waypoint.Rows[selected].Value || back.Rows[selected].Broken != back.Version || back.Rows[slot] != waypoint.Rows[slot] || back.Rows[warningA] != waypoint.Rows[warningA] {
			t.Fatal("selection recovery crossed fields")
		}
		apply(worldDelta, "null")
		speed, _ := r.world.Read(0)
		if speed.Rows[slot].Value != back.Rows[slot].Value || speed.Rows[slot].Broken != speed.Version || speed.Rows[selected] != back.Rows[selected] {
			t.Fatal("speed source recovery lost")
		}
		id := "route:000" + strings.Repeat("x", 98)
		name := worldmodel.Key{Field: "destination.name", Target: id}
		apply(worldDelta, "null")
		apply(worldDelta, "null")
		apply(worldDelta, "null")
		replaced, _ := r.world.Read(2)
		if replaced.Deleted[name] != replaced.Version-1 || replaced.Rows[name].Broken != replaced.Version || replaced.Rows[name].Changed != replaced.Version {
			t.Fatal(replaced.Deleted[name], replaced.Rows[name])
		}
		apply(worldSnapshot, "null")
		for range 4 {
			apply(worldDelta, "null")
		}
		full, _ := r.world.Read(0)
		if len(full.Deleted) != 1024 {
			t.Fatal(len(full.Deleted))
		}
		apply(worldSnapshot, "null")
		apply(worldDelta, "null")
		renewed, _ := r.world.Read(0)
		if len(renewed.Deleted) != 256 || renewed.Deleted[worldmodel.Key{Field: "destination.name", Target: "route:4-0"}] != renewed.Version {
			t.Fatal("lost replacement after renewal")
		}
		apply(worldDelta, "null")
		firstCAP, _ := r.world.Read(0)
		apply(worldDelta, "null")
		nextCAP, _ := r.world.Read(0)
		eta := worldmodel.Key{Field: "destination.eta", Target: "route:5-0"}
		if firstCAP.Rows[eta].Value != nextCAP.Rows[eta].Value || nextCAP.Rows[eta].Broken != nextCAP.Version || firstCAP.Rows[eta].Proof == nextCAP.Rows[eta].Proof {
			t.Fatal("CAP recovery lost continuity break")
		}
		apply(worldSnapshot, "null")
		apply(worldSnapshot, "null")
		name.Target = "route:000" + strings.Repeat("z", 119)
		recovering, _ := r.world.Read(0)
		if recovering.Rows[name].Changed != 0 || recovering.Rows[coverage].Value != "false" {
			t.Fatal("premature return")
		}
		apply(worldDelta, "null")
		current, _ := r.world.Read(0)
		if current.Deleted[name] != current.Version || current.Rows[name].Broken != current.Version || current.Rows[coverage].Value != "false" {
			t.Fatal("missing deletion across family pressure")
		}
		apply(worldDelta, "null")
		restored, _ := r.world.Read(0)
		airfield := worldmodel.Key{Field: "destination.name", Target: "airfield:110" + strings.Repeat("z", 116)}
		if restored.Deleted[airfield] != restored.Version || restored.Rows[airfield].Broken != restored.Version || restored.Rows[coverage].Value != "true" {
			t.Fatal("lost airfield deletion during coverage loss")
		}

		apply(worldDelta, "null")
		watching, ok := readConditionInputs(r.world, conditionCursor{}, nil)
		if !ok || !watching.Destinations[nameA.Target].Seconds.Valid {
			t.Fatal("missing A before recovery")
		}
		decodeFrame(worldDelta) // The destination deletion never reaches Rio.
		apply(worldSnapshot, "null")
		recovery, _ := r.world.Read(0)
		resumed, ok := readConditionInputs(r.world, watching.Cursor, []string{nameA.Target, nameB.Target})
		b := resumed.Destinations[nameB.Target]
		if !ok || !resumed.Baseline || !resumed.Removed[nameA.Target] || resumed.Removed[nameB.Target] ||
			!b.Seconds.Valid || b.Seconds.Value != 300 || recovery.Rows[coverage].Value != "true" {
			t.Fatal("radio deletion suppressed navigation recovery", resumed)
		}
		apply(worldDelta, "null")
		settled, _ := r.world.Read(0)
		if settled.Deleted[one] != settled.Version || settled.Rows[etaB] != recovery.Rows[etaB] {
			t.Fatal("radio tombstone changed B")
		}
		return
	}
	first := apply(worldSnapshot, "1200")
	elapsed := worldmodel.Key{Field: "mission.elapsed_s"}
	before, _ := r.world.Read(0)
	if before.Rows[one].Value != `[["A","crew"],["B","crew"]]` || before.Rows[two].Value != `[["D","crew"]]` ||
		before.Rows[seat].Value != "0" || before.Rows[worldmodel.Key{Field: "aircraft"}].Value != `"F-14B"` ||
		before.Rows[power].Value != "false" || before.Rows[wow].Value != "false" || before.Definition.Fields["power"].Source != "DCS-BIOS estimate" {
		t.Fatal("missing DCS observations", before.Rows)
	}
	initialInputs, ok := readConditionInputs(r.world, conditionCursor{}, nil)
	if !ok || !initialInputs.FuelLB.Valid || initialInputs.FuelLB.Value != 0 || initialInputs.FuelSource != "DCS Lua" ||
		initialInputs.FuelLB.Sample != before.Rows[fuel] || initialInputs.Destinations[nameA.Target].Name.Value != "Port" ||
		initialInputs.Destinations[nameB.Target].Name.Value != "Port" || initialInputs.Selected.Value != "steer:WAY PT 1" {
		t.Fatal(initialInputs)
	}
	var minutes float64
	if err := json.Unmarshal([]byte(before.Rows[etaB].Value), &minutes); err != nil || minutes < 11.9 || minutes > 12.1 {
		t.Fatal(before.Rows[etaB])
	}
	if before.Rows[coverage].Value != "true" || before.Definition.Fields["fuel"].Unit != "lb" || before.Definition.Fields["destination.eta"].Unit != "min" ||
		before.Rows[fuel].Value != "0" || before.Rows[fuel].AtMS != 0 || before.Rows[fuel].Proof != "lua:0:1" ||
		before.Rows[nameA].Value != `"Port"` || before.Rows[nameB].Value != `"Port"` ||
		before.Rows[selected].Value != `"steer:WAY PT 1"` || before.Rows[warningA].Value != "false" || before.Rows[warningB].Value != "false" {
		t.Fatal(before)
	}
	row := before.Rows[elapsed]
	if before.Definition.Fields[elapsed.Field].Source != "DCS model time" || before.Definition.Fields[elapsed.Field].Tolerance != 1 || row.Value != "[3600,2]" {
		t.Fatal(before)
	}
	// Virtual receipt 600ms after capture, at a different monotonic origin.
	origin := time.Unix(12345, 0)
	receipt := origin.Add(600 * time.Millisecond)
	mapping := worldmodel.ClockMapping{Scope: before.Scope, AtMS: row.AtMS, Observed: origin, Uncertainty: 0}
	// Verify the actual mapping, assessment and proof emitted by Rust.
	var descriptor object
	for _, raw := range pub.data["capabilities"].([]any) {
		if d := raw.(object); d["id"] == clockQuery {
			descriptor = d
		}
	}
	output := r.localClock(descriptor, receipt, &mapping, 1)
	proof, valid := decodeRelayProof(output["observation"])
	if !valid || !proof.matches(*r.admission(), r.validity) {
		t.Fatalf("native clock proof: %v", output)
	}
	data := output["data"].(object)["data"].(object)
	if data["elapsed"] != 3601.2 || data["local"] != "00:30:01" || data["local_date"] != "2025-01-01" || data["zulu"] != "21:30:01" || data["zulu_date"] != "2024-12-31" {
		t.Fatal(data)
	}
	reader := func() worldmodel.Projection { return r.world.ReadClock(elapsed, receipt, &mapping) }
	// Independent readers on the same store must not advance each other's anchor.
	other := make(chan worldmodel.Projection, 1)
	go func(m worldmodel.ClockMapping) { other <- r.world.ReadClock(elapsed, receipt, &m) }(mapping)
	a, b := reader(), <-other
	if a != b || !a.Usable || a.Measured != 3600 || a.Estimate != 3601.2 || a.ErrorBound != 1 || a.Sample != row {
		t.Fatal(a, b)
	}
	mapping.Uncertainty = 600 * time.Millisecond
	if r.localClock(descriptor, receipt, &mapping, 1) != nil {
		t.Fatal("accepted 1.2 seconds of timing error")
	}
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
	// A second device can complete before the publishing connection's Delta.
	// Observe the same submission boundary as a synthetic text input, without
	// relying on provider execution time or requesting another Core sample.
	capture := func() worldmodel.View {
		t.Helper()
		v, ready := r.world.Read(0)
		if !ready || v.Scope != scope {
			t.Fatal("missing selected publication at completion")
		}
		return v
	}
	var inputs []worldmodel.View
	input := &attachment{submit: func(command, []byte) error {
		inputs = append(inputs, capture())
		return nil
	}}
	complete := func(id int) {
		t.Helper()
		input.input, input.samples = id, []byte{1, 0}
		if err := input.finish(command{kind: "utterance_end", data: object{
			"utterance_id": float64(id), "final_samples": float64(1),
		}}); err != nil {
			t.Fatal(err)
		}
	}
	complete(1)
	lost := apply(worldDelta, "null")
	complete(2)
	text := capture()
	after, _ := r.world.Read(0)
	watched := []string{nameA.Target, nameB.Target}
	if after.Rows[one].Value != `[["B","crew"],["C","crew"]]` || after.Rows[two] != before.Rows[two] ||
		after.Rows[power].Value != "true" || after.Rows[wow].Value != "true" {
		t.Fatal("unexpected channel or panel delta", after.Rows)
	}
	changed, ok := readConditionInputs(r.world, initialInputs.Cursor, watched)
	w := changed.Warnings[warningA.Target]
	eta := changed.Destinations[etaB.Target].Seconds
	if !ok || changed.FuelLB.Valid || changed.FuelLB.Sample != after.Rows[fuel] || changed.Selected.Value != "steer:WAY PT 2" ||
		!changed.Removed[nameA.Target] || !changed.Destinations[nameA.Target].Name.Valid || changed.Removed[nameB.Target] ||
		!eta.Valid || eta.Value != minutes*60 || !eta.Break || eta.Sample != after.Rows[etaB] ||
		!w.Valid || !w.Value || !w.Break || w.Sample != after.Rows[warningA] || changed.Warnings[warningB.Target].Break {
		t.Fatal(changed)
	}
	if after.Rows[etaB].Value != before.Rows[etaB].Value || after.Rows[etaB].Broken != after.Version || after.Deleted[etaB] != 0 {
		t.Fatal(after)
	}
	if after.Rows[fuel].Value != "null" || after.Rows[fuel].AtMS != 100 ||
		after.Rows[selected].Value != `"steer:WAY PT 2"` || after.Rows[nameB] != before.Rows[nameB] ||
		after.Deleted[nameA] != after.Version || after.Deleted[etaA] != after.Version ||
		after.Rows[nameA].Broken != after.Version || after.Rows[nameA].Value != before.Rows[nameA].Value ||
		after.Rows[warningA].Value != "true" || after.Rows[warningA].Broken != after.Version || after.Rows[warningB] != before.Rows[warningB] {
		t.Fatal(after)
	}
	if after.Rows[elapsed] != row || after.Rows[local] != before.Rows[local] || after.Rows[utc].Value != "null" {
		t.Fatal(after)
	}
	if lost.Broken == 0 || lost.Proof == first.Proof {
		t.Fatal(lost)
	}
	apply(worldDelta, "null")
	rechecked, _ := r.world.Read(0)
	if len(inputs) != 2 {
		t.Fatalf("expected two submissions, got %d", len(inputs))
	}
	for i, cut := range []worldmodel.View{inputs[0], inputs[1], text} {
		want := after
		if i == 0 {
			want = before
		}
		for _, key := range []worldmodel.Key{one, two, power, wow, seat} {
			if cut.Version != want.Version || cut.Rows[key] != want.Rows[key] {
				t.Fatalf("completion %d changed at %v: got %+v, want %+v", i, key, cut.Rows[key], want.Rows[key])
			}
		}
	}
	if rechecked.Rows[one].Value != after.Rows[one].Value || rechecked.Rows[one].Proof == after.Rows[one].Proof ||
		rechecked.Rows[one].Broken != rechecked.Version || rechecked.Rows[two] != after.Rows[two] {
		t.Fatal("frequency recovery lost its break or changed the alternate channel")
	}
	client.send(object{"type": worldDelta, "base": rechecked.Version + 1, "version": rechecked.Version + 2, "provider_id": provider, "publication_id": publication, "definition_revision": def.revision, "rows": []any{}, "deleted": []any{}})
	request := fixtureReadUntil(client, "world_resync", nil)
	if request["definition_revision"] != def.revision || request["publication_id"] != publication {
		t.Fatal(request)
	}
	core.send(request)
	apply(worldSnapshot, "0")
	recovered, _ := r.world.Read(0)
	resumed, ok := readConditionInputs(r.world, changed.Cursor, watched)
	if !ok || !resumed.SameScope || !resumed.Baseline || resumed.Destinations[nameB.Target].Seconds.Valid ||
		!resumed.Destinations[nameB.Target].Name.Valid || resumed.Removed[nameB.Target] {
		t.Fatal(resumed)
	}
	if recovered.Rows[etaB].Value != "null" || recovered.Rows[nameB].Value != before.Rows[nameB].Value {
		t.Fatal(recovered.Rows[etaB], recovered.Rows[nameB])
	}
	if recovered.Rows[fuel].Value != "2204.62262185" || recovered.Rows[fuel].AtMS != 200 {
		t.Fatal(recovered.Rows[fuel])
	}
	mapping.AtMS = 200
	mapping.Uncertainty = 0
	if got := reader(); !got.HasMeasurement || got.Measured != 3600.4 || got.Usable || got.Sample.AtMS != 200 || recovered.Rows[utc].Value != before.Rows[local].Value {
		t.Fatal(got, recovered)
	}
	if guided != nil {
		guided.check(t, client, f)
	}
	core.send(request)
	apply(worldSnapshot, "0")
	partial, _ := r.world.Read(0)
	uncertain, ok := readConditionInputs(r.world, resumed.Cursor, watched)
	if !ok || len(uncertain.Removed) != 0 || uncertain.Destinations[nameB.Target].Name.Valid {
		t.Fatal(uncertain)
	}
	if partial.Rows[coverage].Value != "false" || partial.Rows[nameA].Value != "null" || partial.Rows[nameB].Value != "null" || len(partial.Deleted) != 0 {
		t.Fatal(partial)
	}
	r.world.Retire()
	if _, ok := r.world.Read(0); ok {
		t.Fatal("retired publication remained available for input")
	}
	conn.Close()
	playWorldConnection(t, core, offer, before.Definition.Player, nil)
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
