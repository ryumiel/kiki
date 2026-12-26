package voice

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"os"
	"os/exec"
	"reflect"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

func TestSelectedActivityOffersAndRoutesChecklistWithoutLegacyCoreRoute(t *testing.T) {
	t.Run("Core checklist", func(t *testing.T) { testSelectedActivityTool(t, "execute_checklist") })
	t.Run("capture clock", func(t *testing.T) { testSelectedActivityTool(t, deviceClockCapability) })
	t.Run("clock from replaced Core", func(t *testing.T) { testSelectedActivityTool(t, "replaced_core_clock") })
	t.Run("stale mission clock", func(t *testing.T) { testSelectedActivityTool(t, "stale_mission_clock") })
	t.Run("current mission clock", func(t *testing.T) { testSelectedActivityTool(t, "current_mission_clock") })
	t.Run("mission clock unavailable", func(t *testing.T) { testSelectedActivityTool(t, "get_mission_time") })
	t.Run("Kiki status", func(t *testing.T) { testSelectedActivityTool(t, "get_kiki_status") })
	t.Run("saved program stays on its registering peer", func(t *testing.T) { testSelectedActivityTool(t, savedProgramToolName) })
	t.Run("cockpit voice ends DCS activity", func(t *testing.T) { testSelectedActivityTool(t, "end_rio_activity") })
	t.Run("end with a writing call keeps General voice", func(t *testing.T) { testSelectedActivityTool(t, "end_while_writing") })
}

func TestSupervisedRelayRetainsOriginalOperationOutcomes(t *testing.T) {
	t.Run("confirmed", func(t *testing.T) {
		testSelectedActivityTool(t, "execute_checklist", "supervised_receipt")
	})
	t.Run("unknown", func(t *testing.T) {
		testSelectedActivityTool(t, "end_while_writing", "supervised_receipt")
	})
}

type supervisedRelayFixtureListener struct {
	net.Listener
	ctx context.Context
}

func (l supervisedRelayFixtureListener) Accept() (net.Conn, error) {
	conn, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	return newSupervisedRelayConn(l.ctx, conn), nil
}

func TestSelectionSnapshotOnlyProjectsRioTrainingWithoutCore(t *testing.T) {
	s := &voiceService{}
	s.activities.client = &clientActivity{definition: &clientActivityDefinition{driven: true}, incarnation: "active"}
	s.activities.selection.ID = "synthetic"
	if s.activityView()["selection"] != nil {
		t.Fatal("bare generic selection is not a native snapshot")
	}
	s.activities.client = nil
	s.activities.selection.ID = ReservedTrainingActivity
	if s.activityView()["selection"].(object)["activity"] != ReservedTrainingActivity {
		t.Fatal("missing Training selection")
	}
}

func TestRegisteredIntegrationActivityUsesCorePublication(t *testing.T) {
	testSelectedActivityTool(t, "registered_mission_clock")
}

func TestUnavailableCoreDefinitionPreservesDeviceOffers(t *testing.T) {
	for _, state := range []string{"registered_withdrawal", "registered_no_mission"} {
		t.Run(state, func(t *testing.T) {
			testSelectedActivityTool(t, "registered_mission_clock", state)
		})
	}
}

// The Core ingress test verifies these same frames at the publication boundary.
func TestObservedCoreClockReplay(t *testing.T) {
	testSelectedActivityTool(t, "current_mission_clock", "observed_core")
}

// Rust fixtures exchange one JSON value per TCP line. The separate Rio
// service connection still uses Voice v4 WebSocket frames.
type rustReplayConn struct {
	net.Conn
	reader *bufio.Reader
}

func (c *rustReplayConn) control(m object) error {
	return json.NewEncoder(c).Encode(m)
}

func (c *rustReplayConn) read(t *testing.T, kind string) object {
	t.Helper()
	line, err := c.reader.ReadSlice('\n')
	if err != nil {
		t.Fatalf("reading Rust replay %s: %v", kind, err)
	}
	var m object
	if json.Unmarshal(line, &m) != nil || m["type"] != kind {
		t.Fatalf("expected Rust replay %s, got %s", kind, line)
	}
	return m
}

func openRustReplay(t *testing.T, binary, testName string) peer {
	t.Helper()
	ln, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	if err := ln.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	t.Cleanup(cancel)
	cmd := exec.CommandContext(ctx, binary, "--exact", testName)
	cmd.Env = append(os.Environ(), "KIKI_TEST_REPLAY_LISTENER="+ln.Addr().String())
	var log bytes.Buffer
	cmd.Stdout, cmd.Stderr = &log, &log
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if err := cmd.Wait(); err != nil {
			t.Errorf("Rust replay: %v: %s", err, log.String())
		}
	})
	conn, err := ln.Accept()
	if err != nil {
		cancel()
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	if err := conn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	return peer{t: t, c: &rustReplayConn{Conn: conn, reader: bufio.NewReaderSize(conn, maxLine+1)}}
}

func TestCoreRelayValidityProofsRejectSupersededScopes(t *testing.T) {
	binding := relayAdmission{scope: "one"}
	proof := &relayProofNode{proof: relayProof{scope: binding.scope, dependencies: map[string]string{"bios": "1"}}}
	proof = &relayProofNode{proof: relayProof{scope: binding.scope, dependencies: map[string]string{"lua": "2"}}, previous: proof}
	if !proof.matches(binding, map[string]string{"bios": "1", "lua": "2", "unrelated": "changed"}) {
		t.Fatal("unrelated scope invalidated the combined answer")
	}
	if proof.matches(binding, map[string]string{"bios": "3", "lua": "2"}) {
		t.Fatal("superseded first read remained valid")
	}
	if proof.matches(binding, map[string]string{"bios": "1"}) {
		t.Fatal("missing proof scope remained valid")
	}
	for _, value := range []any{nil, object{"bios": ""}, object{"bios": 12}} {
		if validRelayObservationValidity(value) {
			t.Fatalf("invalid validity accepted: %v", value)
		}
	}
}

func TestConsumedRelayCorrectionDoesNotRetireNewSpeech(t *testing.T) {
	binding := relayAdmission{scope: "one"}
	relay := &attachedCoreRelay{payload: integrationRelayPayload, scope: "one", available: true, state: newCoreRelayState("one", nil), validity: map[string]string{"bios": "2"}}
	proof := &relayProofNode{proof: relayProof{scope: binding.scope, dependencies: map[string]string{"bios": "1"}}}
	p := &voiceAttachment{}
	correction := &outputCorrection{origin: p, consumed: true, delivery: &deliveryState{coreRelaySpeech: coreRelayReadSpeech{relay: relay}, relayProofs: proof}}
	op := &voiceOperation{}
	op.interrupt.current = correction
	s := &voiceService{current: p, operation: op, config: serviceConfig{afterDCSRetirement: func() { t.Fatal("consumed correction retired unrelated speech") }}}
	s.retireInvalidCoreRelayReadSpeech(relay)
}

func TestCoreRelayReadSpeechRetiresWithPublication(t *testing.T) {
	for _, stage := range []string{"outage_before_audio", "mission_end_with_queued_audio", "mission_replacement_during_playback", "owner_detach_during_playback", "validity_withdrawal_during_playback"} {
		t.Run(stage, func(t *testing.T) { testSelectedActivityTool(t, "query_flight_state", stage) })
	}
}

func TestRelayStopHistoryAcrossOwnerDisconnect(t *testing.T) {
	for _, stage := range []string{"unclaimed_stop", "claimed_stop"} {
		t.Run(stage, func(t *testing.T) { testSelectedActivityTool(t, "query_flight_state", stage) })
	}
}

func TestCoreRelayConfirmedWriteSurvivesObservationLoss(t *testing.T) {
	testSelectedActivityTool(t, "execute_checklist", "confirmed_write_survives_outage")
}

// Hold the provider writer after the peer receives response.create, while
// the service can still process provider events and retire the publication.
type relayCreateGate struct {
	armed                    atomic.Bool
	result, response         context.Context
	releaseWriter            func()
	entered, release, closed chan struct{}
}

func (g *relayCreateGate) wrap(conn net.Conn) net.Conn {
	socket := &observeSocketClose{Conn: conn, done: sync.OnceFunc(func() { close(g.closed) })}
	return &interruptionWireGate{Conn: socket, armed: &g.armed, entered: g.entered, release: g.release, afterWrite: true}
}

func (g *relayCreateGate) configure(c *serviceConfig) {
	newInterruptionClock().configure(c)
	setup := c.setup
	c.setup = func(ctx context.Context, prompts object) (streamingProvider, error) {
		provider, err := setup(ctx, prompts)
		if err == nil {
			// The next write after the tool result is its continuation.
			provider.(*realtimeProvider).observeReadContexts = func(result, response context.Context) {
				g.result, g.response = result, response
				g.armed.Store(true)
			}
		}
		return provider, err
	}
}

func testSelectedActivityTool(t *testing.T, tool string, readRetirement ...string) {
	testClockActivity(t, tool, nil, readRetirement...)
}

func testClockActivity(t *testing.T, tool string, sample object, readRetirement ...string) {
	registered := tool == "registered_mission_clock"
	if registered {
		tool = "current_mission_clock"
	}
	clockRead := tool == "current_mission_clock" || tool == "replaced_core_clock" || tool == "stale_mission_clock"
	stage := ""
	if len(readRetirement) != 0 {
		stage = readRetirement[0]
	}
	revokeGuide := stage == "revoke_guide"
	dispatchedGuide := make(chan bool, 1)
	guided := stage == "guided" || revokeGuide
	var guideRegistry *memory.Registry
	if guided {
		deliveries := 4
		if revokeGuide {
			deliveries = 2
		}
		guideRegistry = instructionRegistry(t, "dcs", 2, deliveries, revokeGuide)
		stage = ""
	}
	retireAttachment := stage == "mapped_local_detach"
	revoke := stage == "mapped_local_revoke" || retireAttachment
	supervisedClock := stage == "mapped_local_supervised" || stage == "mapped_gap_supervised"
	var grantRetired, armed atomic.Bool
	writeDone := make(chan struct{}, 1)
	observations := strings.HasPrefix(stage, "mapped_context")
	mapped := strings.HasPrefix(stage, "mapped_")
	grok := strings.HasSuffix(stage, "_grok")
	local := strings.HasPrefix(stage, "mapped_local")
	withSnapshot := observations || local || stage == "mapped_unmapped" || stage == "mapped_uncertain_midnight"
	observed := stage == "observed_core" || mapped
	live := !mapped && observed && os.Getenv("KIKI_TEST_CORE_REPLAY_BINARY") != ""
	supervisedReceipt := stage == "supervised_receipt"
	if supervisedReceipt {
		stage = ""
	}
	writerEntered, writerRelease := make(chan struct{}), make(chan struct{})
	releaseWriter := sync.OnceFunc(func() { close(writerRelease) })
	t.Cleanup(releaseWriter)
	retired, completion, lateTerminal := make(chan struct{}, 1), make(chan struct{}, 1), make(chan struct{}, 1)
	var transport realtimeTestTransport
	transport.ownedProvider = supervisedClock
	var gate *relayCreateGate
	if stage == "outage_before_audio" || stage == "mission_end_with_queued_audio" {
		gate = &relayCreateGate{entered: make(chan struct{}), release: make(chan struct{}), closed: make(chan struct{})}
		gate.releaseWriter = sync.OnceFunc(func() { close(gate.release) })
		transport.wrapSocket = gate.wrap
	}
	wrap := func(ln net.Listener) net.Listener {
		if stage == "mission_end_with_queued_audio" {
			ln = &firstWriteListener{Listener: ln, entered: writerEntered, release: writerRelease,
				match: func(frame []byte) bool {
					return bytes.Contains(frame, []byte(`"type":"status"`)) && bytes.Contains(frame, []byte(`"reason":"output_active"`))
				}}
		}
		if supervisedReceipt || supervisedClock {
			return supervisedRelayFixtureListener{Listener: ln, ctx: t.Context()}
		}
		capabilities := &capabilityFixtureListener{Listener: ln}
		if revoke {
			return clockGrantListener{capabilities, &grantRetired, retireAttachment}
		}
		if tool == savedProgramToolName {
			return savedProgramSettingsListener{capabilities, false}
		}
		return capabilities
	}
	configure := func(c *serviceConfig) {
		c.clientPolicy = live
		if guided {
			c.fixtureMemory = guideRegistry
		}
		if revokeGuide {
			instructionWriteFence(t, c, dispatchedGuide)
		}
		if local || stage == "mapped_uncertain_midnight" {
			// Replay the same capture and invocation instant. Only uncertainty changes.
			var uncertainty time.Duration
			if stage == "mapped_uncertain_midnight" {
				uncertainty = time.Millisecond
			}
			observed := time.Now()
			var at uint64
			if sample != nil {
				at = uint64(sample["rows"].([]any)[0].([]any)[3].(float64))
			}
			c.mapMissionClock = func(scope worldmodel.Scope) missionClockReader {
				mapping := &worldmodel.ClockMapping{Scope: scope, AtMS: at, Observed: observed, Uncertainty: uncertainty}
				return func() (time.Time, *worldmodel.ClockMapping) { return observed, mapping }
			}
		}
		if gate != nil {
			gate.configure(c)
		} else if stage == "mapped_context_retire_grok" {
			c.beforeProviderWrite = func(ctx context.Context, id providerActionID) bool {
				if id.kind != providerCommit {
					return true
				}
				close(writerEntered)
				select {
				case <-ctx.Done():
					return false
				case <-writerRelease:
					return true
				}
			}
		} else if stage == "claimed_stop" {
			newInterruptionClock().configure(c)
		}
		if stage == "unclaimed_stop" {
			c.beforeProviderWrite = func(ctx context.Context, id providerActionID) bool {
				if id.kind != providerTruncate {
					return true
				}
				close(writerEntered)
				select {
				case <-ctx.Done():
					return false
				case <-writerRelease:
					return true
				}
			}
		}
		c.mode = "general"
		if stage != "" {
			c.afterDCSRetirement = func() { retired <- struct{}{} }
			c.observeOutputCompletion = func(*deliveryState) { completion <- struct{}{} }
			c.afterProviderFact = func(fact providerFact) {
				if fact.kind == factTerminal && fact.response == "read-speech" {
					lateTerminal <- struct{}{}
				}
			}
		}
		if revoke {
			c.beforeProviderWrite = func(_ context.Context, id providerActionID) bool {
				if id.kind == providerCreate && armed.Load() {
					grantRetired.Store(true)
				}
				return true
			}
			c.afterProviderWrite = func(id providerActionID, _ bool) {
				if id.kind == providerCreate && grantRetired.Load() {
					select {
					case writeDone <- struct{}{}:
					default:
					}
				}
			}
		} else if !supervisedReceipt && !supervisedClock {
			c.coreRelayGrant = func(e capabilityEnrollment) (coreRelayGrant, bool) {
				return coreRelayGrant{coreRef: fixtureCoreRef, name: "Isolated Core"}, e.device == ([16]byte{1})
			}
		}
	}
	var f *realtimeFixture
	if grok {
		f = newGrokFixtureWithListener(t, configure, nil, wrap, nil)
	} else {
		f = newRealtimeTransportFixture(t, wrap, nil, configure, transport)
	}
	if gate != nil {
		defer gate.releaseWriter()
	}
	conn, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	defer releaseWriter()
	if err := conn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	p := upgradePeer(t, conn)
	features := []string{activityFeature, coreRelayFeature, capabilityFeature, voiceHandoffFeature, clientActivityFeature, coreActivityFeature}
	if live {
		features = append(features, coreRelayNoticeFeature, coreRelayRecordsFeature, baseDefinitionFeature)
	}
	if mapped {
		features = append(features, worldFeature)
	}
	if tool == savedProgramToolName {
		features = append(features, savedProgramsFeature)
	}
	p.send(object{"type": "hello", "request_id": 1, "version": 4,
		"optional_features": features})
	hello := p.read("hello_reply")
	if !slices.Contains(hello["optional_features"].([]any), coreActivityFeature) {
		t.Fatal(hello)
	}
	p.read("status")
	initial := p.read("conversation_snapshot")
	p.read("conversation_ready")
	p.read("capability_availability")
	p.read(voiceStateType)
	p.read("activity_state")
	var executor peer
	if tool == savedProgramToolName {
		executor, _ = savedProgramPeer(t, f.ln, true)
		executor.send(object{"type": capabilityPublish, "context": map[string]any{}, "request_id": 2, "capabilities": []object{{
			"id": "flight_log", "readOnly": false, "tool": dcsTool("flight_log", "Save a pilot log.", object{}),
			"saved_program": object{"device": "Office PC", "confirmation": "never", "success": "completed", "feedback": "quiet"},
		}}})
		if reply := executor.read("capability_publish_reply"); reply["result"] != "ok" {
			t.Fatal(reply)
		}
		p.read("capability_availability")
	}
	if reply := publishClock(p, 12, true); reply["result"] != "ok" {
		t.Fatal(reply)
	}
	p.read("capability_availability")
	checklist := object{"type": "function", "name": "execute_checklist", "description": "Operate a checklist on explicit request.",
		"parameters": object{"type": "object", "properties": object{"intent": object{"type": "string"}, "action": object{"type": "string"}},
			"required": []string{"intent", "action"}, "additionalProperties": false}}
	capabilities := []object{{"id": "execute_checklist", "readOnly": false, "tool": checklist}}
	if stage != "" && tool == "query_flight_state" {
		capabilities = append(capabilities, object{"id": "query_flight_state", "readOnly": true, "tool": coremodule.CorePublicationFlightTool})
	}
	binding := object{"core_instance_id": "local-runtime", "mission_id": "local-mission", "generation": 1, "player_revision": 1}
	if clockRead {
		capabilities = append(capabilities, object{"id": "fixture-clock", "readOnly": true, "purpose": "mission_time", "tool": dcsTool("read_simulator_clock", "Read the current simulator clock.", object{})})
	}
	publish := object{"type": coreRelayPublish, "context": map[string]any{}, "request_id": 2, "core_instance_id": binding["core_instance_id"], "capabilities": capabilities, "mission_state": object{"status": "current", "binding": binding}, "observation_validity": object{"test": "v1"}}
	var replay struct{ Publication, Clock, Ended object }
	var core peer
	if live {
		core = openRustReplay(t, os.Getenv("KIKI_TEST_CORE_REPLAY_BINARY"), "runtime::context_task::tests::replay_observed_aircraft_catalog_and_midnight_clock")
		core.send(object{"conversation_id": initial["conversation_id"], "hello": hello})
		publish = core.read(coreRelayPublish)
		if publish["activity_definition"].(object)["execution_profile"] != coreRelayFeature || publish["module_capabilities"] == nil {
			t.Fatal("missing scoped module registration")
		}
	} else if observed {
		data, err := os.ReadFile("../../../test-data/core-clock-replay.json")
		if err != nil {
			t.Fatal(err)
		}
		if err = json.Unmarshal(data, &replay); err != nil {
			t.Fatal(err)
		}
		publish = replay.Publication
		publish["request_id"] = 2
	}
	definition := fixtureRelayDefinition()
	var snapshot object
	if mapped {
		reg, snap := clockFixture(t)
		snapshot = snap
		if observations {
			fixtures := sharedWireCases(t)
			reg, snapshot = fixtures["world_definition"], fixtures["world_snapshot"]
		}
		if sample != nil {
			replay.Clock = sample["direct"].(object)
			snapshot["rows"] = sample["rows"]
			publish["observation_validity"].(object)["mission_clock"] = sample["proof"]
		}
		definition["instructions"] = "DCS profile. Request a fresh mission clock query."
		for _, raw := range publish["capabilities"].([]any) {
			delete(raw.(object), "purpose")
		}
		if !strings.HasPrefix(stage, "mapped_baseline") {
			publish["world_model"] = reg["world_model"]
		}
	}
	if registered {
		p.send(publish)
		if reply := p.read("core_relay_publish_reply"); reply["result"] != "invalid" {
			t.Fatal("missing negotiated activity definition accepted", reply)
		}
		publish["request_id"] = 30
		if guided {
			definition["instruction_refs"] = []instructionRef{guideRef, guideRef}
		}
		publish["context"] = object{"source": "Fixture Integration"}
	}
	if !observed || mapped {
		publish["activity_definition"] = definition
	}
	p.send(publish)
	publication := p.read("core_relay_publish_reply")
	if publication["result"] != "ok" {
		t.Fatal(publication)
	}
	if withSnapshot {
		snapshot["definition_revision"] = definition["definition_revision"]
		snapshot["provider_id"], snapshot["publication_id"] = publication["provider_id"], publication["publication_id"]
		p.send(snapshot)
	}
	if live {
		core.send(publication)
	}
	p.read("activity_state")
	p.send(object{"type": activityRequest, "request_id": 3, "conversation_id": initial["conversation_id"],
		"activity": "dcs", "op": "start", "activity_revision": "0"})
	p.read("activity_state")
	if result := p.read("activity_reply"); result["result"] != "ok" {
		t.Fatal(result)
	}
	p.send(object{"type": "media_ready", "request_id": 4, "ready": true})
	p.reply(4)
	p.status(nil, false, false)
	p.send(object{"type": "start", "request_id": 5, "prompt_sets": object{
		"general": object{"user_profile": "", "ai_persona": "General profile"},
		"dcs":     object{"user_profile": "", "ai_persona": "DCS profile"},
	}})
	var op any
	if live {
		var scope object
		for op == nil || scope == nil {
			raw, err := p.readRaw()
			var frame object
			if err != nil || json.Unmarshal(raw, &frame) != nil {
				t.Fatal(err)
			}
			switch frame["type"] {
			case "reply":
				op = frame["operation_id"]
			case "core_relay_notice_scope":
				scope = frame
			}
		}
		if scope["publication_id"] != publication["publication_id"] {
			t.Fatal(scope)
		}
	} else {
		op = p.reply(5)["operation_id"]
	}
	p.status(op, false, false)
	expectSharedEvent(p, "conversation_event", initial, "1", "state")
	f.watch(f.peers)
	switch stage {
	case "registered_withdrawal":
		p.send(object{"type": coreRelayWithdraw, "request_id": 31,
			"provider_id": publication["provider_id"], "publication_id": publication["publication_id"]})
		p.read("activity_state")
		if reply := p.read("core_relay_withdraw_reply"); reply["result"] != "settled" {
			t.Fatal(reply)
		}
	case "registered_no_mission":
		publish["request_id"] = 31
		publish["previous_publication_id"] = publication["publication_id"]
		publish["mission_state"] = object{"status": "no_mission"}
		publish["context"] = object{}
		publish["capabilities"] = []object{}
		delete(publish, "observation_validity")
		p.send(publish)
		if reply := p.read("core_relay_publish_reply"); reply["result"] != "ok" {
			t.Fatal(reply)
		}
		p.read("activity_state")
	}
	pcm := testPCM(12, 9)
	if observations {
		sendRadioTurn(t, p, op, publication, definition, pcm, strings.Contains(stage, "before"))
	} else if stage == "registered_no_mission" {
		beginRadioTurn(p, op, pcm)
		endInput(p, op, 7, 1, len(pcm)/2)
	} else {
		sendTurn(p, op, 6, 1, pcm)
	}
	if stage == "mapped_context_retire_grok" {
		f.wsCommand("input_audio_buffer.append")
		select {
		case <-writerEntered:
		case <-f.ctx.Done():
			t.Fatal("commit did not reach the writer")
		}
		p.send(object{"type": coreRelayWithdraw, "request_id": 31, "provider_id": publication["provider_id"], "publication_id": publication["publication_id"]})
		fixtureReadUntil(p, "core_relay_withdraw_reply", nil)
		releaseWriter()
		f.wsCommand("input_audio_buffer.clear")
		return
	}
	var response object
	if grok {
		f.wsCommand("input_audio_buffer.append")
		response = f.wsCommand("session.update")["session"].(object)
		f.wsCommand("input_audio_buffer.commit")
	} else if stage == "registered_no_mission" {
		f.wsCommand("input_audio_buffer.append")
		update := f.wsCommand("conversation.item.create")["item"].(object)
		text := update["content"].([]any)[0].(object)["text"]
		if text != "Activity context transitions (data): 1" {
			t.Fatal("expected a transition observation", update)
		}
		if commit := f.wsCommand("input_audio_buffer.commit"); !bytes.Equal(pcm, commit["captured_pcm"].([]byte)) {
			t.Fatal("committed PCM differs from input")
		}
	} else {
		f.commit(pcm)
	}
	f.provider(f.committed("checklist-pilot"))
	if revokeGuide {
		if awaitTestValue(t, f.ctx, dispatchedGuide) {
			t.Fatal("sent revoked DCS guide")
		}
		f.noCreate()
		fixtureReadUntil(p, "activity_state", nil)
		return
	}
	if !grok {
		response = f.wsCommand("response.create")["response"].(object)
	}
	if observations {
		checkRadioRequest(t, response, strings.Contains(stage, "before"))
		return
	}
	if stage == "registered_withdrawal" || stage == "registered_no_mission" {
		instructions := response["instructions"].(string)
		tools := response["tools"].([]any)
		offers := func(name string) bool {
			return slices.ContainsFunc(tools, func(tool any) bool { return tool.(object)["name"] == name })
		}
		if stage == "registered_no_mission" && (!strings.Contains(instructions, "Automatic") || !strings.Contains(instructions, "ask the user") || strings.Contains(instructions, `"candidates":`)) {
			t.Fatal("lost radio hint or invented roster", instructions)
		}
		if strings.Contains(instructions, definition["instructions"].(string)) != (stage == "registered_no_mission") ||
			offers("read_simulator_clock") || offers("execute_checklist") ||
			!offers(deviceClockCapability) || !offers("get_kiki_status") {
			t.Fatal("withdrawal changed offers owned by the device or retained the Core definition", response)
		}
		return
	}
	if registered {
		instructions := response["instructions"].(string)
		if !strings.Contains(instructions, definition["instructions"].(string)) ||
			!strings.Contains(instructions, "Fixture Integration") ||
			strings.Contains(instructions, "Use read_simulator_clock for mission time") ||
			strings.Contains(instructions, "You are Kiki") {
			t.Fatal(instructions)
		}
	}
	tools, _ := response["tools"].([]any)
	tools = withoutRioReminders(tools)
	if guided {
		checkInstructionRequest(t, response, "read_simulator_clock")
		return
	}
	if registered && slices.ContainsFunc(tools, func(tool any) bool { return tool.(object)["name"] == "query_flight_state" }) {
		t.Fatal("no verified ownship source was published", tools)
	}
	if stage == "confirmed_write_survives_outage" {
		verifyConfirmedRelayWrite(t, f, p, op, publication, response)
		return
	}
	if stage != "" && !observed {
		testCoreRelayReadSpeechRetirement(t, stage, f, p, op, publication, capabilities, response, gate, writerEntered, releaseWriter, retired, completion, lateTerminal)
		return
	}
	wantTools := 2 + len(kikiapp.GeneralPolicy().ConversationTools)
	if tool == savedProgramToolName {
		wantTools++
	}
	if clockRead {
		wantTools++
	}
	if observed {
		// The clock-only peer does not negotiate Rio timer ownership.
		for _, raw := range tools {
			if isMissionTimer(raw.(object)["name"]) {
				t.Fatal("legacy timer exposed")
			}
		}
		wantTools = len(publish["capabilities"].([]any)) + 1 + len(kikiapp.GeneralPolicy().ConversationTools)
		if !strings.Contains(response["instructions"].(string), "F-14B") {
			t.Fatal(response)
		}
	}
	if live {
		instructions := response["instructions"].(string)
		if !strings.Contains(instructions, "Inert owner profile") || !strings.Contains(instructions, "Inert owner style") || strings.Contains(instructions, "DCS profile") {
			t.Fatal("wrong module preference source")
		}
	} else if grok {
		// Grok aliases the one device tool. checkClockTools verifies each Core schema.
		if want := len(publish["capabilities"].([]any)) + 1; len(tools) != want {
			t.Fatalf("Grok offered %d activity and device tools, want %d", len(tools), want)
		}
	} else if len(tools) != wantTools || !slices.ContainsFunc(tools, func(t any) bool { return t.(object)["name"] == "execute_checklist" }) ||
		!slices.ContainsFunc(tools, func(t any) bool { return t.(object)["name"] == deviceClockCapability }) ||
		slices.ContainsFunc(tools, func(t any) bool { return t.(object)["name"] == "start_fallon_drill" }) ||
		!strings.Contains(response["instructions"].(string), publish["activity_definition"].(object)["instructions"].(string)) {
		t.Fatal(response)
	}
	if tool == "get_mission_time" {
		for _, entry := range tools {
			if entry.(object)["name"] == tool || entry.(object)["name"] == "read_simulator_clock" {
				t.Fatalf("offered unavailable clock: %v", entry)
			}
		}
		return
	}
	if mapped {
		checkClockTools(t, publish, response, snapshot, withSnapshot, local)
	}
	if grok {
		f.provider(object{"type": "response.created", "response": object{"id": "checklist-response"}})
		f.provider(object{"type": "response.function_call_arguments.done", "response_id": "checklist-response", "call_id": "builtin-call", "name": clockQuery, "arguments": "{}"})
	} else {
		f.provider(responseCreated("checklist-response", response["metadata"].(object)["turn"].(string)))
	}
	p.reply(7)
	if tool == savedProgramToolName {
		if !slices.ContainsFunc(tools, func(tool any) bool { return tool.(object)["name"] == savedProgramToolName }) {
			t.Fatal(response)
		}
		f.provider(object{"type": "response.done", "response": object{"id": "checklist-response", "status": "completed", "output": []object{
			{"type": "function_call", "status": "completed", "id": "program-item", "call_id": "program-call", "name": savedProgramToolName,
				"arguments": `{"command":"flight_log","device":"Office PC","inputs":{}}`},
		}}})
		f.provider(savedProgramFinal("checklist-pilot", "Run flight log on Office PC.", -0.1))
		if receipt := f.wsCommand("conversation.item.create")["item"].(object); receipt["call_id"] != "program-call" {
			t.Fatal(receipt)
		}
		invoke := fixtureReadUntil(executor, "capability_invoke", nil)
		if invoke["capability_id"] != "flight_log" || invoke["conversation_id"] != initial["conversation_id"] {
			t.Fatal(invoke)
		}
		return
	}
	if tool == deviceClockCapability {
		f.provider(clockTerminal("checklist-response"))
		call := p.read("capability_invoke")
		if call["capability_id"] != deviceClockCapability || call["read_only"] != true {
			t.Fatal(call)
		}
		p.send(object{"type": capabilityResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"],
			"call_id": call["call_id"], "conversation_id": call["conversation_id"], "result": "executed",
			"output": object{"local_time": "2026-12-03T12:00:00+09:00"}})
		item := f.wsCommand("conversation.item.create")["item"].(object)
		var result object
		if item["call_id"] != "clock-call" || json.Unmarshal([]byte(item["output"].(string)), &result) != nil ||
			result["local_time"] != "2026-12-03T12:00:00+09:00" {
			t.Fatal(item)
		}
		followup := f.wsCommand("response.create")["response"].(object)
		if followup["tool_choice"] != "none" || followup["metadata"].(object)["device_clock_result"] != "true" {
			t.Fatal(followup)
		}
		return
	}
	if tool != "execute_checklist" && tool != "end_while_writing" {
		name := tool
		if clockRead {
			name = "read_simulator_clock"
			if observed {
				for _, d := range publish["capabilities"].([]any) {
					desc := d.(object)
					if desc["purpose"] == "mission_time" || desc["id"] == "query_mission_time" {
						name = desc["tool"].(object)["name"].(string)
					}
				}
			}
		}
		args := "{}"
		if tool == "end_rio_activity" {
			args = `{"activity":"dcs"}`
		}
		started := time.Now()
		armed.Store(true)
		f.provider(object{"type": "response.done", "response": object{"id": "checklist-response", "status": "completed", "output": []object{
			{"type": "function_call", "status": "completed", "id": "builtin-item", "call_id": "builtin-call",
				"name": name, "arguments": args},
		}}})
		if revoke {
			select {
			case <-writeDone:
			case <-time.After(2 * time.Second):
				t.Fatal("writer did not reach result")
			}
			select {
			case out := <-f.commands:
				t.Fatalf("retired read reached provider: %v", out)
			case <-time.After(100 * time.Millisecond):
			}
			return
		}
		if clockRead && !local {
			call := fixtureReadUntil(p, "core_relay_invoke", nil)
			expectedID := "fixture-clock"
			if observed {
				expectedID = "query_mission_time"
			}
			if call["capability_id"] != expectedID || call["read_only"] != true || call["publication_id"] != publication["publication_id"] {
				t.Fatal(call)
			}
			output := object{"status": "partial", "data": object{"elapsed": 3661.0}}
			if observed {
				output = replay.Clock
				if sample != nil {
					source := sample["peer"].(peer)
					source.t = t
					source.send(call)
					answer := source.read("clock_answer")
					if answer["call_id"] != call["call_id"] {
						t.Fatal(answer)
					}
					output = answer["result"].(object)
				}
			}
			if !live {
				if observed {
					output = object{"data": output, "observation": object{"context_scope_id": publish["context_scope_id"], "dependencies": publish["observation_validity"]}}
				} else {
					if tool == "stale_mission_clock" {
						output["status"] = "stale"
						output["data"] = object{}
					}
					output = object{"data": output, "observation": object{"binding": binding, "scopes": object{"test": "v1"}}}
				}
			}
			switch tool {
			case "replaced_core_clock":
				p.send(object{"type": coreRelayResult, "provider_id": call["provider_id"], "publication_id": "0000000000000000000000000000ffff", "call_id": call["call_id"], "conversation_id": call["conversation_id"], "result": "executed", "output": output})
				output = object{"data": object{"status": "unavailable", "data": object{}}, "observation": object{"binding": binding, "scopes": object{"test": "v1"}}}
			}
			if live {
				core.send(call)
				reply := core.read(coreRelayResult)
				if reply["context_scope_id"] != publish["context_scope_id"] || reply["observation_revision"] == nil {
					t.Fatal("unscoped native result")
				}
				p.send(reply)
			} else {
				p.send(object{"type": coreRelayResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"], "call_id": call["call_id"], "conversation_id": call["conversation_id"], "result": "executed", "output": output})
			}
		}
		if tool == "end_rio_activity" {
			if state := p.read("activity_state"); state["selection"] != nil || state["activity_revision"] != "2" {
				t.Fatal(state)
			}
		}
		if grok {
			f.wsCommand("session.update")
		}
		item := f.wsCommand("conversation.item.create")["item"].(object)
		var result object
		if item["call_id"] != "builtin-call" || json.Unmarshal([]byte(item["output"].(string)), &result) != nil {
			t.Fatal(item)
		}
		switch tool {
		case "current_mission_clock":
			elapsed := 3661.0
			if observed {
				elapsed = 2.0
			}
			if sample == nil {
				if data, ok := result["data"].(object); !ok || data["status"] != "partial" || data["data"].(object)["elapsed"] != elapsed {
					t.Fatal(result)
				}
			} else if !reflect.DeepEqual(result["data"], sample["direct"]) {
				t.Fatal(result)
			}
			if mapped {
				t.Logf("validated result %d bytes after %v", len(item["output"].(string)), time.Since(started))
				if !reflect.DeepEqual(result["data"], replay.Clock) || result["intent"] != clockQuery {
					t.Fatal(result)
				}
				if grok || !local || sample != nil || supervisedClock {
					return
				}
			}
			id, ok := item["id"].(string)
			if !ok || id == "" {
				t.Fatal("mission clock output has no history ID", item)
			}
			followup := f.wsCommand("response.create")["response"].(object)
			f.provider(object{"type": "response.created", "response": object{"id": "clock-speech", "metadata": followup["metadata"]}})
			f.provider(responsePCM("clock-speech", []byte{1, 2}))
			f.provider(responsePartDone("clock-speech"))
			f.provider(assistantTerminalText("clock-speech", "Mission elapsed time received."))
			fixturePlayback(p, op)
			end := object{"type": coreRelayPublish, "context": map[string]any{}, "request_id": 22, "previous_publication_id": publication["publication_id"],
				"core_instance_id": "local-runtime", "capabilities": []object{}, "mission_state": object{"status": "no_mission"}}
			if live {
				end = core.read(coreRelayPublish)
			} else if observed {
				end = replay.Ended
				end["request_id"] = 22
				end["previous_publication_id"] = publication["publication_id"]
			}
			if !observed || mapped {
				end["activity_definition"] = definition
			}
			p.send(end)
			reply := fixtureReadUntil(p, "core_relay_publish_reply", nil)
			if reply["result"] != "ok" {
				t.Fatal(reply)
			}
			if live {
				core.send(reply)
			}
			endRelayReadActivity(t, p, initial["conversation_id"])
			if live {
				baseRequest(p, initial["conversation_id"], 23, "register", "ok", object{"definition": baseDefinitionFixture("", "")})
			}
			verifyVoiceAfterRetiredRelayRead(t, f, p, op, 2, id, live)
		case "replaced_core_clock", "stale_mission_clock":
			want := "unavailable"
			if tool == "stale_mission_clock" {
				want = "stale"
			}
			if data, ok := result["data"].(object); !ok || data["status"] != want || len(data) != 2 || len(data["data"].(object)) != 0 {
				t.Fatal(result)
			}
		case "get_kiki_status":
			if result["result"] != "ok" || result["rio_connected"] != true || result["voice_active"] != true ||
				result["activity"].(object)["activity"] != "dcs" {
				t.Fatal(result)
			}
		case "end_rio_activity":
			if result["result"] != "ok" {
				t.Fatal(result)
			}
		}
		return
	}
	f.provider(object{"type": "response.done", "response": object{"id": "checklist-response", "status": "completed", "output": []object{
		{"type": "function_call", "status": "completed", "id": "checklist-item", "call_id": "checklist-call", "name": "execute_checklist",
			"arguments": `{"intent":"CHK.LANDING","action":"start"}`},
	}}})
	call := p.read("core_relay_invoke")
	if call["publication_id"] != publication["publication_id"] || call["capability_id"] != "execute_checklist" || call["read_only"] != false {
		t.Fatal(call)
	}
	if tool == "end_while_writing" {
		p.send(object{"type": activityRequest, "request_id": 8, "conversation_id": initial["conversation_id"],
			"activity": "dcs", "op": "end", "activity_revision": "1"})
		outcome := p.read("conversation_event")["event"].(object)
		if outcome["type"] != "outcome" || outcome["record"].(object)["result"] != "unknown" {
			t.Fatal(outcome)
		}
		if state := p.read("activity_state"); state["selection"] != nil {
			t.Fatal(state)
		}
		if reply := p.read("activity_reply"); reply["result"] != "ok" {
			t.Fatal(reply)
		}
		p.send(object{"type": coreRelayResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"],
			"call_id": call["call_id"], "conversation_id": call["conversation_id"], "result": "executed", "output": object{}})
		if supervisedReceipt {
			assertSupervisedOutcomeAfterEnd(t, p, op, "unknown")
			return
		}
		sendTurn(p, op, 9, 2, pcm)
		f.commit(pcm)
		f.provider(f.committed("general-pilot"))
		reply := f.wsCommand("response.create")["response"].(object)
		if !strings.Contains(reply["instructions"].(string), "General profile") {
			t.Fatal(reply)
		}
		return
	}
	p.send(object{"type": coreRelayResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"],
		"call_id": call["call_id"], "conversation_id": call["conversation_id"], "result": "executed", "output": object{"executed": true}})
	item := f.wsCommand("conversation.item.create")["item"].(object)
	var result object
	if item["call_id"] != "checklist-call" || json.Unmarshal([]byte(item["output"].(string)), &result) != nil || result["outcome"] != "executed" {
		t.Fatal(item)
	}
	if supervisedReceipt {
		assertSupervisedOutcomeAfterEnd(t, p, op, "executed")
	}
}

func assertSupervisedOutcomeAfterEnd(t *testing.T, p peer, operation any, expected string) {
	t.Helper()
	p.send(object{"type": "end", "request_id": 80, "operation_id": operation})
	end := fixtureReadUntil(p, "reply", func(m object) bool { return m["request_id"] == float64(80) })
	if end["result"] != "ok" || end["operation_id"] != nil {
		t.Fatal(end)
	}
	p.send(object{"type": "outcomes", "request_id": 81, "operation_id": operation})
	snapshot := fixtureReadUntil(p, "outcomes_snapshot", nil)
	records := snapshot["records"].([]any)
	if snapshot["request_id"] != float64(81) || snapshot["operation_id"] != operation || snapshot["retention"] != "retained" || len(records) != 1 {
		t.Fatal(snapshot)
	}
	record := records[0].(object)
	if record["operation_id"] != operation || record["result"] != expected || record["trace_id"] == "" {
		t.Fatal(record)
	}
}

func testCoreRelayReadSpeechRetirement(t *testing.T, stage string, f *realtimeFixture, p peer, op any, publication object,
	capabilities []object, response object, gate *relayCreateGate, writerEntered <-chan struct{}, releaseWriter func(), retired, completion, lateTerminal <-chan struct{}) {
	t.Helper()
	proposeDCSTool(f, response["metadata"].(object)["turn"].(string), "flight-state", "query_flight_state", "{}")
	p.reply(7)
	call := p.read("core_relay_invoke")
	if call["publication_id"] != publication["publication_id"] || call["read_only"] != true || call["capability_id"] != "query_flight_state" {
		t.Fatal(call)
	}
	p.send(object{"type": coreRelayResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"],
		"call_id": call["call_id"], "conversation_id": call["conversation_id"], "result": "executed", "output": object{"data": object{"status": "partial", "data": object{"readings": object{"altitude_ft": 1200}}}, "observation": object{"binding": object{"core_instance_id": "local-runtime", "mission_id": "local-mission", "generation": 1, "player_revision": 1}, "scopes": object{"test": "v1"}}}})
	item := f.wsCommand("conversation.item.create")["item"].(object)
	if !strings.Contains(item["output"].(string), "1200") {
		t.Fatal(item)
	}
	followup := f.wsCommand("response.create")["response"].(object)
	wait := func(name string, signal <-chan struct{}) {
		t.Helper()
		var closed <-chan struct{}
		if gate != nil {
			closed = gate.closed
		}
		select {
		case <-signal:
		case <-closed:
			t.Fatalf("provider socket closed before %s", name)
		case <-f.ctx.Done():
			t.Fatalf("fixture stopped before %s", name)
		}
	}
	if gate != nil {
		wait("follow-up write", gate.entered)
	}
	const answer = "read-speech"
	f.provider(object{"type": "response.created", "response": object{"id": answer, "metadata": followup["metadata"]}})

	// Leave one answer awaiting its first sample, another queued behind a
	// blocked writer, and one fully delivered to the client's playback queue.
	var output object
	if stage != "outage_before_audio" {
		f.provider(responsePCM(answer, testPCM(48, 3)))
		f.provider(responsePartDone(answer))
		f.provider(assistantTerminalText(answer, "The simulator altitude is 1200."))
		wait("queued completion", completion)
		if stage == "mission_end_with_queued_audio" {
			wait("blocked writer", writerEntered)
		} else {
			output = fixtureReadUntil(p, "output_audio", nil)
			fixtureReadUntil(p, "output_done", nil)
			p.send(object{"type": "playback", "operation_id": op, "output_id": output["output_id"], "state": "playing", "played_samples": 24})
			fixtureReadUntil(p, "status", func(m object) bool { return m["reason"] == "playback_progress" })
		}
	}
	if stage == "owner_detach_during_playback" || stage == "unclaimed_stop" || stage == "claimed_stop" {
		observer, _ := savedProgramPeer(t, f.ln, false, activityFeature, voiceHandoffFeature)
		var claimedEdit object
		if stage != "owner_detach_during_playback" {
			stopPlayback(p, op, estimatedStop(output["output_id"], 24))
			if stage == "unclaimed_stop" {
				wait("blocked writer", writerEntered)
			} else {
				claimedEdit = assertEdit(f, "conversation.item.truncate", "assistant-"+answer, 1)
			}
		}
		p.c.Close()
		paused := fixtureReadUntil(observer, voiceStateType, func(m object) bool { return m["role"] == "paused" })
		if claimedEdit != nil {
			f.provider(editACK(claimedEdit, "heard-prefix"))
		}
		releaseWriter()
		endRelayReadActivity(t, observer, call["conversation_id"])
		observer.send(object{"type": voiceSelect, "request_id": 30, "conversation_id": call["conversation_id"], "voice_revision": paused["voice_revision"]})
		if reply := fixtureReadUntil(observer, voiceSelectReply, nil); reply["result"] != "ok" {
			t.Fatal(reply)
		}
		observer.send(object{"type": "media_ready", "request_id": 31, "ready": true})
		if reply := fixtureReadUntil(observer, "reply", func(m object) bool { return m["request_id"] == float64(31) }); reply["result"] != "ok" {
			t.Fatal(reply)
		}
		truncated := verifyVoiceAfterRetiredRelayRead(t, f, observer, op, 3, item["id"], false)
		want := []string{"assistant-" + answer}
		if stage == "claimed_stop" {
			want = nil
		}
		if !slices.Equal(truncated, want) {
			t.Fatalf("recovered truncations %v, want %v", truncated, want)
		}
		return
	}
	if stage == "validity_withdrawal_during_playback" {
		p.send(object{"type": coreRelayObservationValidity, "provider_id": call["provider_id"], "publication_id": call["publication_id"], "observation_validity": object{"test": "v1", "unrelated": "v2"}})
		// This peer's frames go through one reader and actor. Its heartbeat
		// is acknowledged only after processing the unrelated update.
		p.send(object{"type": "heartbeat"})
		fixtureReadUntil(p, "heartbeat", nil)
		select {
		case <-retired:
			t.Fatal("unrelated observation retired valid speech")
		default:
		}
		p.send(object{"type": coreRelayObservationValidity, "provider_id": call["provider_id"], "publication_id": call["publication_id"], "observation_validity": object{"test": "v2", "unrelated": "v2"}})
		wait("publication retirement", retired)
		abort := fixtureReadUntil(p, "output_abort", nil)
		if abort["output_id"] != output["output_id"] || abort["reason"] != "context_changed" {
			t.Fatal(abort)
		}
		endRelayReadActivity(t, p, call["conversation_id"])
		verifyVoiceAfterRetiredRelayRead(t, f, p, op, 2, item["id"], false)
		return
	}
	var mission object
	switch stage {
	case "outage_before_audio":
		mission, capabilities = object{"status": "unavailable"}, []object{}
	case "mission_end_with_queued_audio":
		mission, capabilities = object{"status": "no_mission"}, []object{}
	default:
		mission = object{"status": "current", "binding": object{
			"core_instance_id": "local-runtime", "mission_id": "new-mission", "generation": 2, "player_revision": 1}}
	}
	p.send(object{"type": coreRelayPublish, "context": map[string]any{}, "request_id": 22, "previous_publication_id": publication["publication_id"],
		"activity_definition": fixtureRelayDefinition(), "core_instance_id": "local-runtime", "capabilities": capabilities, "mission_state": mission})
	wait("publication retirement", retired)
	releaseWriter()
	if gate != nil {
		// entered publishes the two contexts. Wait for the asynchronous
		// turn cancellation before letting the WebSocket write return.
		wait("read result cancellation", gate.result.Done())
		if err := gate.response.Err(); err != nil {
			t.Fatalf("turn retirement canceled the claimed response write: %v", err)
		}
		gate.releaseWriter()
	}
	if stage == "outage_before_audio" {
		if cancel := f.wsCommand("response.cancel"); cancel["response_id"] != answer {
			t.Fatal(cancel)
		}
		f.provider(responsePCM(answer, testPCM(48, 3)))
		f.provider(assistantTerminalText(answer, "Late output from the retired reading."))
		wait("late terminal", lateTerminal)
		// The publish reply precedes the late provider facts. Fence their
		// client output with a later event on this same attachment.
		p.send(object{"type": "heartbeat"})
	}
	var sawAbort, published bool
	for {
		var m object
		line, err := p.readRaw()
		if err != nil || json.Unmarshal(line, &m) != nil {
			t.Fatalf("publication did not retire speech: %v (%s)", err, line)
		}
		switch m["type"] {
		case "output_audio", "output_done":
			t.Fatal("retired audio passed the output fence", m)
		case "output_abort":
			sawAbort = m["reason"] == "context_changed" && m["operation_id"] == op &&
				(output == nil || m["output_id"] == output["output_id"])
			continue
		case "core_relay_publish_reply":
			if m["result"] != "ok" || sawAbort != (output != nil) {
				t.Fatal(m, sawAbort)
			}
			published = true
			if stage == "outage_before_audio" {
				continue
			}
		case "heartbeat":
			if stage != "outage_before_audio" || !published {
				t.Fatal("unexpected heartbeat before publication reply", m)
			}
		default:
			continue
		}
		if output != nil {
			p.send(object{"type": "playback", "operation_id": op, "output_id": output["output_id"], "state": "complete", "played_samples": 48})
		}
		endRelayReadActivity(t, p, call["conversation_id"])
		verifyVoiceAfterRetiredRelayRead(t, f, p, op, 2, item["id"], false)
		return
	}
}

func endRelayReadActivity(t *testing.T, p peer, conversationID any) {
	t.Helper()
	p.send(object{"type": activityRequest, "request_id": 23, "conversation_id": conversationID, "op": "end",
		"activity": "dcs", "activity_revision": "1"})
	if reply := fixtureReadUntil(p, "activity_reply", nil); reply["result"] != "ok" {
		t.Fatal(reply)
	}
}

func verifyVoiceAfterRetiredRelayRead(t *testing.T, f *realtimeFixture, p peer, op any, utterance int, resultItem any, live bool) []string {
	t.Helper()
	p.send(object{"type": "utterance_start", "request_id": 24, "operation_id": op, "utterance_id": utterance, "interruption": object{"kind": "none"}})
	if reply := fixtureReadUntil(p, "reply", func(m object) bool { return m["request_id"] == float64(24) }); reply["result"] != "ok" {
		t.Fatal(reply)
	}
	pcm := testPCM(12, 9)
	sendInputFrame(p, op, utterance, 0, pcm)
	endInput(p, op, 25, utterance, len(pcm)/2)
	f.wsCommand("input_audio_buffer.append")
	var removedResult, cleared bool
	var truncated []string
	for {
		select {
		case command := <-f.commands:
			switch command["type"] {
			case "session.update":
				instructions := command["session"].(object)["instructions"].(string)
				if live {
					if instructions != "" {
						t.Fatal("previous Activity instructions survived retirement", command)
					}
					cleared = true
				} else if !strings.Contains(instructions, "General profile") {
					t.Fatal(command)
				}
			case "conversation.item.delete":
				removedResult = removedResult || command["item_id"] == resultItem
				f.provider(object{"type": "conversation.item.deleted", "item_id": command["item_id"]})
			case "conversation.item.truncate":
				truncated = append(truncated, command["item_id"].(string))
				if command["audio_end_ms"] != float64(1) {
					t.Fatal(command)
				}
				command["type"] = "conversation.item.truncated"
				f.provider(command)
			case "input_audio_buffer.commit":
				if !removedResult {
					t.Fatal("obsolete Core reading preceded the next provider turn")
				}
				f.provider(f.committed("general-after-observation"))
				reply := fixtureReadUntil(p, "reply", func(m object) bool { return m["request_id"] == float64(25) })
				if reply["result"] != "ok" || reply["operation_id"] != op {
					t.Fatal(reply)
				}
				response := f.wsCommand("response.create")["response"].(object)
				instructions := response["instructions"].(string)
				if live {
					if !cleared || !strings.Contains(instructions, "general conversation companion") || strings.Contains(instructions, "General profile") || strings.Contains(instructions, "DCS profile") || response["tool_choice"] != "none" || len(response["tools"].([]any)) != 0 {
						t.Fatal("expected Rio General response after clearing the retired Activity", response)
					}
				} else if !strings.Contains(instructions, "General profile") {
					t.Fatal(response)
				}
				return truncated
			default:
				t.Fatal(command)
			}
		case <-f.ctx.Done():
			t.Fatal("next General turn did not reach the provider")
		}
	}
}

func verifyConfirmedRelayWrite(t *testing.T, f *realtimeFixture, p peer, op any, publication, response object) {
	t.Helper()
	proposeDCSTool(f, response["metadata"].(object)["turn"].(string), "checklist", "execute_checklist", `{"intent":"CHK.LANDING","action":"start"}`)
	p.reply(7)
	call := p.read("core_relay_invoke")
	result := object{"type": coreRelayResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"],
		"call_id": call["call_id"], "conversation_id": call["conversation_id"], "result": "executed", "output": object{"executed": true}}
	p.send(result)
	event := fixtureReadUntil(p, "conversation_event", func(m object) bool {
		return m["event"].(object)["type"] == "outcome"
	})["event"].(object)
	if record := event["record"].(object); record["result"] != "executed" || record["intent_id"] != "execute_checklist" {
		t.Fatal(record)
	}
	f.wsCommand("conversation.item.create")
	followup := f.wsCommand("response.create")["response"].(object)
	const answer = "confirmed-checklist"
	f.provider(object{"type": "response.created", "response": object{"id": answer, "metadata": followup["metadata"]}})
	p.send(object{"type": coreRelayPublish, "context": map[string]any{}, "request_id": 22, "previous_publication_id": publication["publication_id"],
		"activity_definition": fixtureRelayDefinition(), "core_instance_id": "local-runtime", "capabilities": []object{}, "mission_state": object{"status": "unavailable"}})
	if reply := fixtureReadUntil(p, "core_relay_publish_reply", nil); reply["result"] != "ok" {
		t.Fatal(reply)
	}
	f.provider(responsePCM(answer, []byte{1, 2}))
	f.provider(responsePartDone(answer))
	f.provider(assistantTerminalText(answer, "Checklist started."))
	fixturePlayback(p, op)
	p.send(result)
	p.send(object{"type": "heartbeat"})
	for {
		var m object
		line, err := p.readRaw()
		if err != nil || json.Unmarshal(line, &m) != nil {
			t.Fatalf("confirmed write did not leave voice usable: %v (%s)", err, line)
		}
		if m["type"] == "heartbeat" {
			break
		}
		if m["type"] == "conversation_event" && m["event"].(object)["type"] == "outcome" {
			t.Fatal("old result settled twice", m)
		}
	}
}

const fixtureCoreRef = "0123456789abcdef0123456789abcdef"

func TestCoreWithdrawalDoesNotReplyAfterActivityBroadcastDetachesProvider(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	s := &voiceService{ctx: ctx, peers: make(map[*voiceAttachment]struct{})}
	t.Cleanup(func() { cancel(); s.workers.Wait() })
	s.shared.Open()
	enrollment := make(chan struct{})
	s.config.relayPayload = integrationRelayPayload
	s.config.coreRelayGrant = func(e capabilityEnrollment) (coreRelayGrant, bool) {
		return coreRelayGrant{coreRef: fixtureCoreRef, name: "Fixture Core"}, e.revoked == enrollment
	}
	conn, remote := net.Pipe()
	t.Cleanup(func() { conn.Close(); remote.Close() })
	p := &voiceAttachment{conn: conn, capabilityEnrollment: capabilityEnrollment{device: [16]byte{1}, revoked: enrollment}, out: make(chan deliveryItem, 1)}
	p.attachment = &attachment{shared: true, send: func(frame object) error { return p.enqueue(deliveryItem{message: frame}) }}
	s.peers[p] = struct{}{}
	s.admitCoreRelay(p)
	p.hello = true
	p.activityFeatures = append(p.activityFeatures, activityFeature)
	publication, result := p.coreRelay.state.publish("original", 0)
	if result != coreRelayAccepted {
		t.Fatal(result)
	}
	s.broadcastActivity()
	if len(p.out) != 1 {
		t.Fatal("expected an already full output queue")
	}
	err := s.handleCoreRelay(p, command{kind: coreRelayWithdraw, data: object{"request_id": 1,
		"provider_id": p.coreRelay.state.provider, "publication_id": fmt.Sprintf("%032x", publication)}})
	if !errors.Is(err, net.ErrClosed) || len(s.peers) != 0 {
		t.Fatal(err, len(s.peers))
	}
}

type coreReconnectFixtureListener struct {
	*capabilityFixtureListener
	core <-chan chan struct{}
}

func (l coreReconnectFixtureListener) Accept() (net.Conn, error) {
	conn, err := l.capabilityFixtureListener.Accept()
	if err != nil {
		return nil, err
	}
	select {
	case enrollment := <-l.core:
		peer := conn.(capabilityFixtureConn)
		peer.device, peer.revoked = [16]byte{1}, enrollment
		return peer, nil
	default:
		return conn, nil
	}
}

func fixtureRelayDefinition() object {
	return object{"activity_id": "dcs", "definition_revision": fixtureCoreRef, "execution_profile": coreRelayFeature,
		"instructions": "DCS profile. Use the registered fixture clock. If the ownship source is unavailable, report that the readings are unavailable."}
}

func negotiateFixtureRelay(t *testing.T, s *voiceService, p *voiceAttachment) {
	t.Helper()
	s.config.mode = "general"
	s.config.clientPolicy = true
	hello := command{data: object{"optional_features": []any{
		capabilityFeature, clientActivityFeature, coreRelayFeature, coreActivityFeature, coreRelayNoticeFeature, coreRelayRecordsFeature,
	}}}
	s.negotiateCapabilities(p, hello)
	s.negotiateActivities(p, hello)
	if p.coreRelay == nil || !slices.Contains(p.activityFeatures, coreActivityFeature) {
		t.Fatal("authorized relay was not negotiated")
	}
}

func TestActivityAndRelayNegotiateIndependently(t *testing.T) {
	coreClaims := make(chan chan struct{}, 1)
	enrollment := make(chan struct{})
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		listener := &capabilityFixtureListener{Listener: ln}
		return coreReconnectFixtureListener{capabilityFixtureListener: listener, core: coreClaims}
	}, nil, func(c *serviceConfig) {
		c.mode = "general"
		c.clientPolicy = true
		c.coreRelayGrant = func(e capabilityEnrollment) (coreRelayGrant, bool) {
			return coreRelayGrant{coreRef: fixtureCoreRef, name: "Fixture Core"}, e.revoked == enrollment
		}
	})
	join := func(offers, want []string) (peer, object) {
		t.Helper()
		conn, err := net.DialTimeout("tcp", f.ln.Addr().String(), time.Second)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { conn.Close() })
		if err := conn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
			t.Fatal(err)
		}
		p := upgradePeer(t, conn)
		p.send(object{"type": "hello", "request_id": 1, "version": 4, "optional_features": offers})
		reply := p.read("hello_reply")
		var got []string
		if list, ok := reply["optional_features"].([]any); ok {
			for _, feature := range list {
				got = append(got, feature.(string))
			}
		}
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("offered %v: features = %v, want %v", offers, got, want)
		}
		p.read("status")
		initial := p.read("conversation_snapshot")
		p.read("conversation_ready")
		if slices.Contains(want, capabilityFeature) {
			p.read("capability_availability")
		}
		return p, initial
	}
	offers := []string{coreRelayFeature, capabilityFeature, clientActivityFeature, coreActivityFeature, coreRelayNoticeFeature, coreRelayRecordsFeature}
	want := []string{capabilityFeature, clientActivityFeature, coreRelayFeature, coreActivityFeature, coreRelayNoticeFeature, coreRelayRecordsFeature}
	for _, missing := range offers[1:] {
		incomplete := slices.DeleteFunc(slices.Clone(offers), func(id string) bool { return id == missing })
		var selected []string
		if missing != capabilityFeature {
			selected = append(selected, capabilityFeature)
			if missing != clientActivityFeature {
				selected = append(selected, clientActivityFeature)
			}
		}
		coreClaims <- enrollment
		p, _ := join(incomplete, selected)
		p.send(object{"type": "heartbeat"})
		p.read("heartbeat")
		_ = p.c.Close()
	}
	// A complete offer alone cannot grant publication authority.
	ungranted, _ := join(offers, []string{capabilityFeature, clientActivityFeature})
	_ = ungranted.c.Close()
	coreClaims <- enrollment
	core, _ := join(offers, want)
	sendPublication := func(frame object) {
		frame["activity_definition"] = fixtureRelayDefinition()
		core.send(frame)
	}
	app, initial := join([]string{coreRelayFeature, activityFeature}, []string{activityFeature})
	if state := app.read("activity_state"); state["selection"] != nil {
		t.Fatal(state)
	}
	legacy, _ := join([]string{coreRelayFeature}, nil)
	old, _ := join([]string{"dcs-core-relay/1", "device-capabilities/1", savedProgramsFeature, savedShortcutsFeature}, nil)
	old.send(object{"type": "heartbeat"})
	old.read("heartbeat")
	legacy.send(object{"type": "heartbeat"})
	legacy.read("heartbeat")

	first := object{"type": coreRelayPublish, "context": object{}, "request_id": 20, "core_instance_id": "core-one",
		"capabilities": []object{}, "mission_state": object{"status": "no_mission"}}
	core.send(first)
	if reply := core.read("core_relay_publish_reply"); reply["result"] != "invalid" {
		t.Fatal("accepted definition-free Core publication", reply)
	}
	first["request_id"] = 2
	sendPublication(first)
	publication := core.read("core_relay_publish_reply")
	if publication["result"] != "ok" {
		t.Fatal(publication)
	}
	state := app.read("activity_state")
	if state["activity_revision"] != "0" || len(state["cores"].([]any)) != 1 {
		t.Fatal(state)
	}
	sendPublication(object{"type": coreRelayPublish, "context": map[string]any{}, "request_id": 15, "core_instance_id": "core-one",
		"previous_publication_id": publication["publication_id"], "capabilities": []object{},
		"mission_state": object{"status": "current", "binding": object{"core_instance_id": "wrong-instance"}}})
	if reply := core.read("core_relay_publish_reply"); reply["result"] != "invalid" || reply["request_id"] != float64(15) {
		t.Fatal(reply)
	}
	core.send(object{"type": "heartbeat"})
	core.read("heartbeat")
	request := func(id int, op string, revision string) {
		m := object{"type": activityRequest, "request_id": id, "conversation_id": initial["conversation_id"], "op": op}
		if op != "list" {
			m["activity"], m["activity_revision"] = "dcs", revision
		}
		app.send(m)
	}
	request(2, "start", "0")
	if state := app.read("activity_state"); state["selection"].(object)["availability"] != "unavailable" {
		t.Fatal(state)
	}
	if reply := app.read("activity_reply"); reply["activity_revision"] != "1" || reply["result"] != "ok" {
		t.Fatal(reply)
	}
	sendPublication(object{"type": coreRelayPublish, "context": map[string]any{}, "request_id": 19, "core_instance_id": "core-one",
		"previous_publication_id": publication["publication_id"], "mission_state": object{"status": "unavailable"},
		"capabilities": []object{{"id": "query_flight_state", "readOnly": true, "tool": object{
			"type": "function", "name": "query_flight_state", "description": "Fixture state",
			"parameters": object{"type": "object", "properties": object{}, "required": []string{}, "additionalProperties": false}}}}})
	if reply := core.read("core_relay_publish_reply"); reply["request_id"] != float64(19) || reply["result"] != "invalid" {
		t.Fatal(reply)
	}

	for i, step := range []struct{ mission, availability string }{
		{"unavailable", "unavailable"}, {"no_mission", "unavailable"},
	} {
		sendPublication(object{"type": coreRelayPublish, "context": map[string]any{}, "request_id": 16 + i, "core_instance_id": "core-one",
			"previous_publication_id": publication["publication_id"], "capabilities": []object{},
			"mission_state": object{"status": step.mission}})
		reply := core.read("core_relay_publish_reply")
		if reply["result"] != "ok" || reply["provider_id"] != publication["provider_id"] ||
			reply["publication_id"] == publication["publication_id"] {
			t.Fatal(reply, publication)
		}
		request(40+i, "list", "")
		app.read("activity_reply")
		state := app.read("activity_state")
		selected := state["selection"].(object)
		if selected["availability"] != step.availability || selected["core_ref"] != publication["core_ref"] ||
			state["activity_revision"] != "1" {
			t.Fatal(state)
		}
		publication = reply
	}
	core.send(object{"type": coreRelayWithdraw, "request_id": 3, "provider_id": publication["provider_id"], "publication_id": publication["publication_id"]})
	if reply := core.read("core_relay_withdraw_reply"); reply["result"] != "settled" {
		t.Fatal(reply)
	}
	if state := app.read("activity_state"); state["selection"].(object)["availability"] != "offline" || state["activity_revision"] != "1" {
		t.Fatal(state)
	}
	request(3, "end", "1")
	if state := app.read("activity_state"); state["selection"] != nil {
		t.Fatal(state)
	}
	if reply := app.read("activity_reply"); reply["activity_revision"] != "2" || reply["result"] != "ok" {
		t.Fatal(reply)
	}
	sendPublication(object{"type": coreRelayPublish, "context": map[string]any{}, "request_id": 4, "core_instance_id": "core-two", "capabilities": []object{},
		"previous_publication_id": publication["publication_id"], "mission_state": object{"status": "no_mission"}})
	replacement := core.read("core_relay_publish_reply")
	if replacement["result"] != "ok" || replacement["publication_id"] == publication["publication_id"] {
		t.Fatal(replacement)
	}
	if state := app.read("activity_state"); state["selection"] != nil || state["activity_revision"] != "2" {
		t.Fatal("replacement restored a selection ended while offline", state)
	}
	if err := core.c.Close(); err != nil {
		t.Fatal(err)
	}
	if state := app.read("activity_state"); state["selection"] != nil || len(state["cores"].([]any)) != 0 {
		t.Fatal(state)
	}
	coreClaims <- enrollment
	core, _ = join(offers, want)
	sendPublication(object{"type": coreRelayPublish, "context": object{}, "request_id": 5,
		"core_instance_id": "core-two", "capabilities": []object{}, "mission_state": object{"status": "no_mission"}})
	if reply := core.read("core_relay_publish_reply"); reply["result"] != "ok" ||
		reply["provider_id"] == replacement["provider_id"] || reply["core_ref"] != replacement["core_ref"] {
		t.Fatal(reply)
	}
	if state := app.read("activity_state"); state["selection"] != nil || state["activity_revision"] != "2" || len(state["cores"].([]any)) != 1 {
		t.Fatal("reconnect restored a selection ended while offline", state)
	}
	request(4, "start", "1")
	if reply := app.read("activity_reply"); reply["result"] != "stale" {
		t.Fatal(reply)
	}
	request(5, "list", "")
	reply := app.read("activity_reply")
	if state := app.read("activity_state"); state["selection"] != nil || state["state_revision"] != reply["state_revision"] {
		t.Fatal(state, reply)
	}
}

func TestActivityRelayReceiptSettlesOlderWritingRevision(t *testing.T) {
	t.Run("protected", func(t *testing.T) { testActivityRelayReceipt(t, false) })
	t.Run("verified supervisor", func(t *testing.T) { testActivityRelayReceipt(t, true) })
}

func testActivityRelayReceipt(t *testing.T, supervised bool) {
	ctx, cancel := context.WithCancel(context.Background())
	s := &voiceService{ctx: ctx, peers: make(map[*voiceAttachment]struct{})}
	t.Cleanup(func() { cancel(); s.workers.Wait() })
	s.shared.Open()
	enrollment := make(chan struct{})
	var providerFrames []object
	p := &voiceAttachment{out: make(chan deliveryItem, 8)}
	if supervised {
		local, remote := net.Pipe()
		t.Cleanup(func() { _ = remote.Close() })
		owner := newSupervisedRelayConn(ctx, local)
		t.Cleanup(func() { _ = owner.Close() })
		p.conn = owner
		p.capabilityEnrollment.device, p.capabilityEnrollment.revoked = owner.PairingCapabilityEnrollment()
	} else {
		s.config.relayPayload = integrationRelayPayload
		s.config.coreRelayGrant = func(e capabilityEnrollment) (coreRelayGrant, bool) {
			return coreRelayGrant{coreRef: fixtureCoreRef, name: "Fixture Core"}, e.revoked == enrollment
		}
		p.capabilityEnrollment = capabilityEnrollment{device: [16]byte{1}, revoked: enrollment}
	}
	p.attachment = &attachment{shared: true, send: func(frame object) error { providerFrames = append(providerFrames, frame); return nil }}
	s.peers[p] = struct{}{}
	negotiateFixtureRelay(t, s, p)
	p.hello = true
	tools := []any{
		object{"id": "fixture_read", "readOnly": true, "tool": dcsTool("fixture_read", "Read a fixture value.", object{})},
		object{"id": "fixture_effect", "readOnly": false, "tool": dcsTool("fixture_effect", "Record an inert fixture marker.", object{})},
	}
	definition := object{"activity_id": "dcs", "definition_revision": fixtureCoreRef, "instructions": "Fixture guidance."}
	publish := func(instance, previous string) string {
		t.Helper()
		generation := float64(1)
		if previous != "" {
			generation++
		}
		m := object{"type": coreRelayPublish, "context": map[string]any{}, "request_id": 1, "core_instance_id": instance, "capabilities": tools,
			"activity_definition": definition, "mission_state": object{"status": "current", "binding": object{"core_instance_id": instance, "mission_id": "fixture-mission", "generation": generation, "player_revision": float64(0)}}}
		if previous != "" {
			m["previous_publication_id"] = previous
		}
		m = scopedFixture(m)
		line, err := json.Marshal(m)
		if err != nil {
			t.Fatal(err)
		}
		command, err := decodeActivityCommand(line, m, coreRelayPublish, true)
		if err != nil {
			t.Fatal(err)
		}
		if err = s.handleCoreRelay(p, command); err != nil {
			t.Fatal(err)
		}
		reply := providerFrames[len(providerFrames)-1]
		if reply["result"] != "ok" {
			t.Fatal(reply)
		}
		return reply["publication_id"].(string)
	}
	p1 := publish("original", "")
	s.activities.selection = activitySelection{ID: reservedCoreActivity, Core: p.coreRelay.binding}
	var outcomes []string
	finish := func(result string, _ object) { outcomes = append(outcomes, result) }
	if s.invokeSelectedCore(p.coreRelay, relayPublicationID(p1), "fixture_read", object{}, false, func(string, object) { t.Fatal("mismatched invocation settled") }) {
		t.Fatal("read-only definition accepted a write invocation")
	}
	startEffect := func() *coreRelayDelivery {
		t.Helper()
		if !s.invokeSelectedCore(p.coreRelay, relayPublicationID(p1), "fixture_effect", object{}, false, finish) {
			t.Fatal("inert effect was not queued")
		}
		item := (<-p.out).coreRelay
		if !item.beginWrite() {
			t.Fatal("writer claim failed")
		}
		return item
	}
	confirmed := startEffect()
	unconfirmed := startEffect()
	p2 := publish("original", p1)
	settle := func(item *coreRelayDelivery, publication string) {
		t.Helper()
		ref := item.call.ref
		result := object{"provider_id": ref.provider, "conversation_id": ref.conversation,
			"publication_id": publication, "call_id": item.frame["call_id"], "result": "executed", "output": object{}}
		if err := s.handleCoreRelay(p, command{kind: coreRelayResult, data: result}); err != nil {
			t.Fatal(err)
		}
	}
	settle(confirmed, p2)
	if len(outcomes) != 0 {
		t.Fatal("a later publication settled the original effect", outcomes)
	}
	settle(confirmed, p1)
	settle(confirmed, p1)
	if !reflect.DeepEqual(outcomes, []string{"executed"}) {
		t.Fatal("original result did not settle exactly once", outcomes)
	}
	if err := s.handleCoreRelay(p, command{kind: coreRelayWithdraw, data: object{"request_id": 2, "provider_id": p.coreRelay.state.provider, "publication_id": p2}}); err != nil {
		t.Fatal(err)
	}
	receipt := (<-p.out).coreReceipt
	if reply := receipt.frame; reply["result"] != "settled" || !reflect.DeepEqual(outcomes, []string{"executed", "unknown"}) {
		t.Fatal(reply, outcomes)
	}
	if err := s.handleCoreRelay(p, command{kind: coreRelayPublish, data: object{"request_id": 3, "core_instance_id": "replacement", "previous_publication_id": p2, "activity_definition": definition}}); err != nil {
		t.Fatal(err)
	}
	if reply := providerFrames[len(providerFrames)-1]; reply["result"] != "withdraw_required" {
		t.Fatal("publication was accepted before the withdrawal receipt write", reply)
	}
	receipt.delivery.Store(coreReceiptWriting)
	before := len(providerFrames)
	if err := s.handleCoreRelay(p, command{kind: coreRelayPublish, data: object{"request_id": 4,
		"source_instance_id": "replacement", "context_scope_id": "one", "transition_revision": "1", "observation_revision": "1", "observation_validity": object{}, "availability": "unavailable", "previous_publication_id": p2, "capabilities": []any{}, "activity_definition": definition}}); err != nil {
		t.Fatal(err)
	}
	if len(providerFrames) != before || receipt.waiting == nil {
		t.Fatal("replacement did not wait for the in-progress receipt")
	}
	receipt.delivery.Store(coreReceiptWritten)
	s.finishCoreRelayReceipt(coreRelayReceiptWritten{peer: p, receipt: receipt})
	reply := providerFrames[len(providerFrames)-1]
	if reply["result"] != "ok" || reply["request_id"] != 4 {
		t.Fatal(reply)
	}
	p3 := reply["publication_id"].(string)
	if p3 == p2 || s.invokeSelectedCore(p.coreRelay, relayPublicationID(p1), "fixture_effect", object{}, false, func(string, object) { t.Fatal("old call replayed") }) {
		t.Fatal("replacement inherited old dispatch")
	}
	settle(unconfirmed, p1)
	if !reflect.DeepEqual(outcomes, []string{"executed", "unknown"}) || len(p.out) != 0 {
		t.Fatal(outcomes)
	}
	if supervised {
		current := publish("replacement", p3)
		if !s.invokeSelectedCore(p.coreRelay, relayPublicationID(current), "fixture_effect", object{}, false, finish) {
			t.Fatal("replacement effect was not queued")
		}
		queued := (<-p.out).coreRelay
		_ = p.conn.Close()
		if queued.beginWrite() {
			t.Fatal("queued dispatch crossed socket retirement")
		}
		s.detachCoreRelay(p)
		if !reflect.DeepEqual(outcomes, []string{"executed", "unknown", "rejected"}) {
			t.Fatal(outcomes)
		}
	}
}

// Adapt the older synthetic Core input catalog at the fixture boundary only.
func scopedFixture(in object) object {
	if in["context_scope_id"] != nil {
		return in
	}
	m := object{}
	for k, v := range in {
		m[k] = v
	}
	switch m["type"] {
	case coreRelayPublish:
		state, ok := m["mission_state"].(object)
		if !ok {
			return in
		}
		m["source_instance_id"] = m["core_instance_id"]
		delete(m, "core_instance_id")
		delete(m, "mission_state")
		m["availability"] = "unavailable"
		if state["status"] == "current" {
			binding, _ := state["binding"].(object)
			if binding["core_instance_id"] != m["source_instance_id"] {
				return in
			}
			m["availability"] = "available"
		}
		m["transition_revision"] = "1"
		if previous := relayPublicationID(m["previous_publication_id"]); previous > 0 {
			m["transition_revision"] = strconv.FormatUint(previous+1, 10)
		}
		m["context_scope_id"] = "context-" + m["transition_revision"].(string)
		m["observation_revision"] = "1"
		if m["observation_validity"] == nil {
			m["observation_validity"] = object{}
		}
		if d, ok := m["activity_definition"].(object); ok {
			d["execution_profile"] = coreRelayFeature
		}
	case coreRelayObservationValidity, coreRelayResult:
		if o, ok := m["output"].(object); ok {
			if proof, ok := o["observation"].(object); ok && m["observation_validity"] == nil {
				m["observation_validity"] = proof["scopes"]
				if proof["dependencies"] != nil {
					m["observation_validity"] = proof["dependencies"]
				}
			}
		}
		if m["observation_validity"] != nil {
			m["context_scope_id"] = "context-1"
			m["observation_revision"] = "2"
			if m["type"] == coreRelayResult && m["observation_validity"].(object)["test"] == "v1" {
				m["observation_revision"] = "1"
			}
			if m["observation_validity"].(object)["test"] == "v2" {
				m["observation_revision"] = "3"
			}
		}
		if o, ok := m["output"].(object); ok {
			if proof, ok := o["observation"].(object); ok && proof["binding"] != nil {
				o["observation"] = object{"context_scope_id": "context-1", "dependencies": proof["scopes"]}
			}
		}
	}
	return m
}
