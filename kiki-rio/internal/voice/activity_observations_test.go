package voice

import (
	"context"
	"encoding/json"
	"fmt"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

func TestActivityObservationProviders(t *testing.T) {
	for _, stage := range []string{"mapped_context_before", "mapped_context_after", "mapped_context_before_grok", "mapped_context_after_grok"} {
		t.Run(stage, func(t *testing.T) { testSelectedActivityTool(t, "current_mission_clock", stage) })
	}
}

func radioInput() object {
	return object{"recipient_class": "Tower", "radio_index": float64(0), "ptt_channel": object{
		"channel": "TX2", "frequency_mhz": 251.0, "radio_name": "UHF",
		"recipient": "Automatic", "recipient_type": "Radio", "recipient_category": "Tower",
	}}
}

func observationDelta(t *testing.T) object {
	delta := sharedWireCases(t)["world_delta"]
	delta["rows"] = append(delta["rows"].([]any),
		[]any{"power", nil, false, 30., "panel1", false},
		[]any{"wow", nil, true, 30., "panel1", false})
	return delta
}

func beginRadioTurn(p peer, op any, pcm []byte) {
	p.send(object{"type": "utterance_start", "request_id": 6, "operation_id": op, "utterance_id": 1,
		"interruption": object{"kind": "none"}, "context": radioInput()})
	p.reply(6)
	p.status(op, true, false)
	sendInputFrame(p, op, 1, 0, pcm)
}

func sendRadioTurn(t *testing.T, p peer, op any, publication, definition object, pcm []byte, before bool) {
	t.Helper()
	beginRadioTurn(p, op, pcm)
	delta := observationDelta(t)
	delta["definition_revision"] = definition["definition_revision"]
	delta["provider_id"], delta["publication_id"] = publication["provider_id"], publication["publication_id"]
	if before {
		p.send(delta)
	}
	endInput(p, op, 7, 1, len(pcm)/2)
	if !before {
		p.send(delta)
	}
}

func checkRadioRequest(t *testing.T, response object, before bool) {
	t.Helper()
	text := response["instructions"].(string)
	checkObservation(t, text, before)
	raw, _ := json.Marshal(response)
	if len(raw) > maxLine || strings.Contains(text, "F-14B") || strings.Count(text, "Type1") != 1 {
		t.Fatal(len(raw), text)
	}
}

func checkObservation(t *testing.T, text string, updated bool) {
	t.Helper()
	want := []string{"Type1", "Observed seat index", "Automatic", "ask the user", "cannot authorize transmission",
		`"candidates":[["A","tower"],["B","crew"]]`, `"Estimated power","unit":"unitless","value":true`, `"Weight on wheels","unit":"unitless","value":false`}
	if updated {
		want[5] = `"candidates":[["B","crew"],["C","tower"]]`
		want[6] = `"Estimated power","unit":"unitless","value":false`
		want[7] = `"Weight on wheels","unit":"unitless","value":true`
	}
	for _, value := range want {
		if !strings.Contains(text, value) {
			t.Fatalf("missing %q in %s", value, text)
		}
	}
	for _, hint := range []string{`"press_hints":{"ptt_channel":{`, `"channel":"TX2"`, `"recipient":"Automatic"`, "Do not infer a shared frequency"} {
		if !strings.Contains(text, hint) {
			t.Fatalf("missing %q in %s", hint, text)
		}
	}
	for _, leak := range []string{"frequency_mhz", "flight.altitude", "radio.recipients", "radio_index", "1200", "panel1", "destination.eta", "mission.elapsed_s", `["D",`} {
		if strings.Contains(text, leak) {
			t.Fatalf("leaked %q in %s", leak, text)
		}
	}
}

func TestSyntheticTextCompletion(t *testing.T) {
	s, peer, relay := conditionFixture(t)
	f := sharedWireCases(t)
	d := worldmodel.Normalize(f["world_definition"]["world_model"])
	relay.world = worldmodel.New(worldmodel.Scope{}, d)
	complete := func(routing object) string {
		// Inject a text submission at the same completion boundary as the PTT commit.
		in := &inputLease{origin: peer, routing: routing, sharedFlightStart: s.selectedFlightBinding(), activityRevision: s.activities.selection.Revision}
		turn := s.composeVoiceTurn(in)
		defer turn.retire()
		return capturedInstructions(turn.catalog)
	}
	if text := complete(nil); strings.Contains(text, "observations") {
		t.Fatal(text)
	}
	if relay.world.Apply(f["world_snapshot"]) {
		t.Fatal("snapshot rejected")
	}
	first := complete(radioInput())
	if relay.world.Apply(observationDelta(t)) {
		t.Fatal("delta rejected")
	}
	checkObservation(t, first, false)
	checkObservation(t, complete(radioInput()), true)
	if text := complete(nil); strings.Contains(text, "Automatic") || strings.Contains(text, "candidates") || len(relay.state.pending) != 0 {
		t.Fatal(text)
	}
	in := &inputLease{origin: peer, routing: radioInput(), sharedFlightStart: s.selectedFlightBinding()}
	relay.scope = "replacement seat"
	changed := s.composeVoiceTurn(in)
	defer changed.retire()
	if changed.catalog.observations || strings.Contains(changed.catalog.instructions, "Automatic") {
		t.Fatal("old input crossed the seat change")
	}
	relay.world.Retire()
	relay.world = worldmodel.New(worldmodel.Scope{}, d)
	if text := complete(nil); strings.Contains(text, "Type1") {
		t.Fatal(text)
	}
	relay.definition.id = "other"
	relay.world.Apply(f["world_snapshot"])
	if text := complete(radioInput()); strings.Contains(text, "Type1") || strings.Contains(text, "Automatic") {
		t.Fatal("reused DCS input in another activity", text)
	}
}

func capturedInstructions(c *publicationTurn) string {
	if c.captured == nil {
		return c.instructions
	}
	return c.instructions + c.captured.text
}

func projectedText(view worldmodel.View, routing object) string {
	return observationProjection(view, routing).text
}

func TestActivitySelectionAndCoverage(t *testing.T) {
	f := sharedWireCases(t)
	raw := f["world_definition"]["world_model"].(object)
	for _, bad := range []any{nil, []any{"flight.speed"}, []any{"aircraft", "aircraft"}, []any{"radio.recipients"}, []any{"mission.elapsed_s"}} {
		raw["context"] = bad
		if worldmodel.Normalize(raw) != nil {
			t.Fatalf("accepted %v", bad)
		}
	}
	delete(raw, "context")
	for _, id := range []any{"flight.speed", "flight.altitude", nil} {
		raw["channel_roster"] = id
		if worldmodel.Normalize(raw) != nil {
			t.Fatalf("bad roster %v", id)
		}
	}
	delete(raw, "channel_roster")
	replay := func() worldmodel.View {
		t.Helper()
		d := worldmodel.Normalize(raw)
		if d == nil {
			t.Fatal("invalid definition")
		}
		store := worldmodel.New(worldmodel.Scope{}, d)
		if store.Apply(f["world_snapshot"]) {
			t.Fatal("snapshot")
		}
		view, ok := store.Read(0)
		if !ok {
			t.Fatal("no cut")
		}
		return view
	}
	for _, selection := range []any{nil, []any{}} {
		if selection != nil {
			raw["context"] = selection
		}
		view := replay()
		if projectedText(view, nil) != "" || strings.Contains(projectedText(view, radioInput()), `"candidates":`) {
			t.Fatal("undeclared data")
		}
	}
	raw["context"] = []any{"flight.altitude", "power"}
	raw["channel_roster"] = "radio.recipients"
	view := replay()
	text := projectedText(view, nil)
	if !strings.Contains(text, `"unit":"ft","value":1200`) || strings.Contains(text, "Type1") || !strings.Contains(text, "Estimated power") {
		t.Fatal(text)
	}
	view.Rows[worldmodel.Key{Field: "flight.altitude"}] = worldmodel.Sample{Value: "null"}
	if text := projectedText(view, nil); strings.Contains(text, "altitude") || !strings.Contains(text, "Estimated power") {
		t.Fatal(text)
	}
	key := worldmodel.Key{Field: "radio.recipients", Target: "1"}
	view.Rows[key] = worldmodel.Sample{Value: `[["Automatic","Tower"]]`}
	routing := radioInput()
	before, _ := json.Marshal(routing)
	text = projectedText(view, routing)
	after, _ := json.Marshal(routing)
	if string(before) != string(after) || !strings.Contains(text, "Neither it nor a single candidate proves user selection") ||
		!strings.Contains(text, `"candidates":[["Automatic","Tower"]]`) || !strings.Contains(text, "ask the user") {
		t.Fatal(text)
	}
	for _, roster := range []string{"null", "[]", `[["A","crew"]]`, `[["B","crew"],["A","crew"]]`, `[["A","crew"],["B","crew"],["C","crew"],["E","crew"],["F","crew"]]`} {
		view.Rows[key] = worldmodel.Sample{Value: roster}
		routing := radioInput()
		routing["ptt_channel"].(object)["recipient"] = nil
		text := projectedText(view, routing)
		if (roster == "null") != strings.Contains(text, `"frequency_mhz":251`) {
			t.Fatal("press frequency must stay separate from roster evidence", text)
		}
		if (roster == "null") == strings.Contains(text, `"candidates":`) || roster != "null" && !strings.Contains(text, roster) || !strings.Contains(text, "ask the user") {
			t.Fatal(text)
		}
	}
	for _, routing := range []object{nil, {"recipient_class": "crew"}, {"ptt_channel": radioInput()["ptt_channel"]}} {
		if strings.Contains(projectedText(view, routing), `"candidates":`) {
			t.Fatal("guessed an unconfirmed channel")
		}
	}
}

func TestObservationBudget(t *testing.T) {
	data := object{"value": "좌석\n\""}
	base, _ := boundedObservation("", data)
	escaped, _ := json.Marshal(base)
	padding := strings.Repeat("x", observationBudget-len(escaped)+2)
	if _, ok := boundedObservation(padding, data); !ok {
		t.Fatal("rejected maximum")
	}
	if _, ok := boundedObservation(padding+"x", data); ok {
		t.Fatal("accepted excess byte")
	}
	f := sharedWireCases(t)
	d := worldmodel.Normalize(f["world_definition"]["world_model"])
	store := worldmodel.New(worldmodel.Scope{}, d)
	snap := f["world_snapshot"]
	for _, row := range snap["rows"].([]any) {
		r := row.([]any)
		if r[0] == d.ChannelRoster && r[1] == "1" {
			pairs := make([]any, 100)
			for i := range pairs {
				pairs[i] = []any{strings.Repeat("가", 40), "crew"}
			}
			r[2] = pairs
		}
	}
	wire, _ := json.Marshal(snap)
	if len(wire)+1 > maxLine || store.Apply(snap) {
		t.Fatal("invalid frame")
	}
	view, _ := store.Read(0)
	text := projectedText(view, radioInput())
	if !strings.Contains(text, "size limit") || strings.Contains(text, "가") || !strings.Contains(text, "Type1") {
		t.Fatal(text)
	}
}

func TestObservationPublisherBinding(t *testing.T) {
	s, owner, relay := conditionFixture(t)
	f := sharedWireCases(t)
	relay.world = worldmodel.New(worldmodel.Scope{}, worldmodel.Normalize(f["world_definition"]["world_model"]))
	complete := func(origin *voiceAttachment) *dcsTurn {
		turn := s.composeVoiceTurn(&inputLease{origin: origin, routing: radioInput(), sharedFlightStart: s.selectedFlightBinding(), activityRevision: s.activities.selection.Revision})
		t.Cleanup(turn.retire)
		return turn
	}
	hints := complete(owner).catalog
	if hints.observations || !strings.Contains(hints.instructions, "Automatic") {
		t.Fatal("input-only hint depends on an unavailable publication")
	}
	relay.world.Apply(f["world_snapshot"])
	other := &voiceAttachment{attachment: &attachment{shared: true}, coreRelay: &attachedCoreRelay{}}
	text := capturedInstructions(complete(other).catalog)
	if !strings.Contains(text, "Type1") || !strings.Contains(text, "Automatic") || strings.Contains(text, `"candidates":`) {
		t.Error("applied a foreign radio index", text)
	}
	turn := complete(owner)
	checkObservation(t, capturedInstructions(turn.catalog), false)
	// A device read on this same turn has its own independent lifetime.
	device := coreRelayReadSpeech{device: &capabilityPublication{}}
	g := &generation{origin: owner, epoch: owner.epoch, dcs: turn, coreRelaySpeech: device}
	key := coreRelayReadSpeech{relay: relay, publication: turn.catalog.publication}
	if !g.readSpeechMatches(owner, key) || !g.readSpeechMatches(owner, device) {
		t.Error("device read displaced the captured publication")
	}
	delivery := &deliveryState{coreRelaySpeech: g.coreRelaySpeech, observationSpeech: g.observationSpeech()}
	if !delivery.readSpeechMatches(key) || !delivery.readSpeechMatches(device) {
		t.Error("playback lost a publishing dependency")
	}
	key.publication++
	if g.readSpeechMatches(owner, key) || delivery.readSpeechMatches(key) {
		t.Error("unrelated publication retired the turn")
	}
}

func TestObservationWithdrawalBeforeGrokConfiguration(t *testing.T) {
	testSelectedActivityTool(t, "current_mission_clock", "mapped_context_retire_grok")
}

func TestObservationFinalDelivery(t *testing.T) {
	for _, model := range []string{"openai", "grok_setup", "grok_commit"} {
		t.Run(model, func(t *testing.T) {
			ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
			defer cancel()
			g := newGitRequests(t)
			src := stationFiles(t, guideRef.Source, "guide")
			gitDirectory(t, src)
			grantInstructions(t, src, "dcs", guideRef)
			r := g.openSources(memoryConfig(t, src), map[string]string{src.ID: noticePin})
			g.instructionGuide(src.Root, noticePin, "guide")
			refs := []instructionRef{guideRef}
			if err := r.DesignateFor("dcs", "dcs", refs); err != nil {
				t.Fatal(err)
			}
			set, err := loadInstructions(r, ctx, "dcs", refs)
			if err != nil {
				t.Fatal(err)
			}
			// Admission and final delivery each verify the pinned guide.
			// Grok also verifies the session update when preparing a commit.
			verifications := map[string]int{"openai": 4, "grok_setup": 5, "grok_commit": 6}
			g.Expect(src.Root, verifications[model], "commit\n", "cat-file", "-t", noticePin)
			client, remote := instructionSocket(t, ctx)
			p := &realtimeProvider{conn: client, grok: model != "openai"}
			action := func(id uint64, text string) providerAction {
				turnCtx, stop := context.WithCancel(ctx)
				t.Cleanup(stop)
				d := &dcsTurn{ctx: turnCtx, cancelCtx: stop, guidance: set, catalog: &publicationTurn{registered: true, observations: true, instructions: text}, relayTools: []object{}}
				a := providerAction{providerActionID: providerActionID{turn: id, kind: providerCreate}, route: d, dispatch: &providerDispatch{}}
				if p.grok {
					a.kind = providerCommit
				}
				return a
			}
			old := action(1, "old-observation")
			checks := 0
			p.afterDeliveryCheck = func() {
				checks++
				if model == "grok_commit" && checks == 1 {
					return
				}
				if !old.dispatch.cancel() {
					t.Error("claimed before verification finished")
				}
				old.route.(*dcsTurn).retire()
			}
			err = p.writeAction(ctx, old)
			if err != nil && err != errTurnRetired {
				t.Fatal(err)
			}
			if checks == 0 || old.dispatch.started() || p.expected.Load() != nil {
				t.Fatal("retired turn reached dispatch", err)
			}
			if model == "grok_commit" {
				// The configuration was already sent. Only the commit must be suppressed.
				_, frame, e := remote.Read(ctx)
				if e != nil || !strings.Contains(string(frame), "old-observation") {
					t.Fatal(e, string(frame))
				}
			}
			p.afterDeliveryCheck = nil
			next := action(2, "current-observation")
			if err := p.writeAction(ctx, next); err != nil {
				t.Fatal(err)
			}
			_, frame, err := remote.Read(ctx)
			if err != nil || !strings.Contains(string(frame), "current-observation") {
				t.Fatal("stale frame or lost session", err, string(frame))
			}
			if p.grok {
				_, frame, err = remote.Read(ctx)
				if err != nil || !strings.Contains(string(frame), "input_audio_buffer.commit") {
					t.Fatal(err, string(frame))
				}
			}
			if next.dispatch.cancel() {
				t.Fatal("canceled an already dispatched write")
			}
		})
	}
}

func TestObservationMemoryContinuation(t *testing.T) {
	for _, model := range []string{"openai", "grok"} {
		for _, state := range []string{"live", "withdrawn"} {
			t.Run(model+"/"+state, func(t *testing.T) {
				ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
				defer cancel()
				client, remote := instructionSocket(t, ctx)
				p := &realtimeProvider{conn: client, grok: model == "grok"}
				reg := decisionRegistry(t, stationFiles(t, "station", "guide"))
				turnCtx, stop := context.WithCancel(ctx)
				defer stop()
				d := &dcsTurn{ctx: turnCtx, cancelCtx: stop, catalog: &publicationTurn{registered: true, observations: true, instructions: "captured"}, relayTools: []object{}}
				a := providerAction{providerActionID: providerActionID{kind: providerCreate, turn: 1}, dispatch: &providerDispatch{}, route: d,
					memory: &memoryTurn{ctx: ctx, scope: &memoryScope{registry: reg, activity: "dcs"}, lookup: memory.FixtureLookup(reg, time.Second)}, memorySequence: 2,
					rioResult: &realtimeToolReply{callID: "lookup", output: object{"partial": true}, memoryID: "result"}}
				want := []string{"conversation.item.create"}
				if p.grok {
					want = []string{"session.update", "conversation.item.create"}
				}
				// Withdraw after the tool reply but before the final response claim.
				checks := 0
				p.afterDeliveryCheck = func() {
					checks++
					if state == "withdrawn" && checks == len(want)+1 {
						d.retire()
						a.dispatch.cancel()
					}
				}
				if err := p.writeAction(ctx, a); err != nil {
					t.Fatal(err)
				}
				if checks != len(want)+1 {
					t.Fatal("missing final validation", checks)
				}
				if state == "live" {
					want = append(want, "response.create")
				}
				if err := writeJSONMessage(ctx, client, object{"type": "marker"}); err != nil {
					t.Fatal(err)
				}
				for _, typ := range append(want, "marker") {
					_, data, err := remote.Read(ctx)
					var frame object
					if err != nil || json.Unmarshal(data, &frame) != nil || frame["type"] != typ {
						t.Fatal(typ, err, string(data))
					}
				}
				if a.dispatch.started() != (state == "live") {
					t.Fatal("wrong response claim")
				}
			})
		}
	}
}

// Exercise the last permit after the request was built. A later ordinary
// sample is for the next turn. Only interrupted evidence leaves this one.
func TestObservationInstructionPermit(t *testing.T) {
	for _, model := range []string{"openai", "grok"} {
		for _, phase := range []string{"first", "continuation", "after_config"} {
			if phase == "after_config" && model != "grok" {
				continue
			}
			t.Run(model+"/"+phase, func(t *testing.T) {
				ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
				defer cancel()
				client, remote := instructionSocket(t, ctx)
				writer := &realtimeProvider{conn: client, grok: model == "grok"}
				s, peer, r := conditionFixture(t)
				f := sharedWireCases(t)
				r.world = worldmodel.New(worldmodel.Scope{}, worldmodel.Normalize(f["world_definition"]["world_model"]))
				if r.world.Apply(f["world_snapshot"]) {
					t.Fatal("snapshot rejected")
				}
				in := &inputLease{origin: peer, routing: radioInput(), sharedFlightStart: s.selectedFlightBinding(), activityRevision: s.activities.selection.Revision}
				turn := s.composeVoiceTurn(in)
				defer turn.retire()
				a := providerAction{providerActionID: providerActionID{turn: 1, kind: providerCreate}, dispatch: &providerDispatch{}, route: turn}
				if phase == "continuation" {
					reg := decisionRegistry(t, stationFiles(t, "station", "guide"))
					a.memory = &memoryTurn{ctx: ctx, scope: &memoryScope{registry: reg, activity: "dcs"}, lookup: memory.FixtureLookup(reg, time.Second)}
					a.memorySequence = 2
					a.rioResult = &realtimeToolReply{callID: "lookup", output: object{"partial": true}, memoryID: "result"}
				}
				if writer.grok && phase != "continuation" {
					a.kind = providerCommit
					in.dcs = turn
					s.input = in
				} else {
					s.generation = &generation{dcs: turn}
				}
				apply := func(base float64, rows, deleted []any) {
					delta := object{"type": worldDelta, "provider_id": r.state.provider, "publication_id": fmt.Sprintf("%032x", r.state.current.id), "definition_revision": r.definition.revision, "base": base, "version": base + 1, "rows": rows, "deleted": deleted}
					if err := s.handleCoreRelay(peer, command{kind: worldDelta, data: delta}); err != nil {
						t.Fatal(err)
					}
				}
				checks := 0
				target := 1
				if phase == "after_config" || !writer.grok && phase == "continuation" {
					target = 2
				}
				writer.afterDeliveryCheck = func() {
					checks++
					if checks != target {
						return
					}
					apply(10, []any{
						[]any{"power", nil, nil, 30., "panel1", false},
						[]any{"wow", nil, true, 30., "panel1", false},
						[]any{"flight.altitude", nil, nil, 30., "lua1", false},
					}, []any{[]any{"radio.recipients", "1"}})
					apply(11, []any{
						[]any{"power", nil, false, 40., "panel1", false},
						[]any{"radio.recipients", "1", []any{[]any{"Recovered", "crew"}}, 40., "com1", false},
					}, []any{})
				}
				if err := writer.writeAction(ctx, a); err != nil {
					t.Fatal(err)
				}
				if checks < target || !a.dispatch.started() || turn.ctx.Err() != nil {
					t.Fatal("row loss canceled a turn or skipped verification")
				}
				read := func(kind string) object {
					_, data, err := remote.Read(ctx)
					var frame object
					if err != nil || json.Unmarshal(data, &frame) != nil || frame["type"] != kind {
						t.Fatal(kind, err, string(data))
					}
					return frame
				}
				var text string
				if writer.grok {
					text = read("session.update")["session"].(object)["instructions"].(string)
				}
				if phase == "continuation" {
					read("conversation.item.create")
				}
				if !writer.grok {
					text = read("response.create")["response"].(object)["instructions"].(string)
				} else if phase == "continuation" {
					read("response.create")
				} else {
					read("input_audio_buffer.commit")
				}
				if phase == "after_config" {
					checkObservation(t, text, false)
				} else if strings.Contains(text, "Estimated power") || strings.Contains(text, `"candidates":`) || strings.Contains(text, "Recovered") || !strings.Contains(text, `"Weight on wheels","unit":"unitless","value":false`) || !strings.Contains(text, "Automatic") || !strings.Contains(text, "Type1") {
					t.Fatal(text)
				}
				next := s.composeVoiceTurn(in)
				defer next.retire()
				fresh := capturedInstructions(next.catalog)
				if !strings.Contains(fresh, "Recovered") || !strings.Contains(fresh, `"Estimated power","unit":"unitless","value":false`) {
					t.Fatal(fresh)
				}
			})
		}
	}
}

func TestObservationContinuityOnlyRemovesAffectedRows(t *testing.T) {
	f := sharedWireCases(t)
	store := worldmodel.New(worldmodel.Scope{}, worldmodel.Normalize(f["world_definition"]["world_model"]))
	if store.Apply(f["world_snapshot"]) {
		t.Fatal("snapshot rejected")
	}
	view, _ := store.Read(0)
	c := observationProjection(view, radioInput())
	delta := observationDelta(t)
	delta["rows"] = []any{
		[]any{"power", nil, true, 30., "panel2", false},
		[]any{"radio.recipients", "1", []any{}, 30., "com1", true},
		[]any{"wow", nil, true, 30., "panel1", false},
	}
	if store.Apply(delta) {
		t.Fatal("delta rejected")
	}
	v, _ := store.Read(0)
	c.prune(v)
	if strings.Contains(c.text, "Estimated power") || strings.Contains(c.text, `"candidates":`) || !strings.Contains(c.text, `"Weight on wheels","unit":"unitless","value":false`) || !strings.Contains(c.text, "Automatic") {
		t.Fatal(c.text)
	}
	c.prune(worldmodel.View{})
	if strings.Contains(c.text, `"observations":`) || !strings.Contains(c.text, "Automatic") {
		t.Fatal(c.text)
	}
}
