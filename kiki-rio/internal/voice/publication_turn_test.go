package voice

import (
	"context"
	"encoding/json"
	"net"
	"slices"
	"strconv"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
)

func TestSharedTurnAdmittedBeforeSameSlotRestart(t *testing.T) {
	peer := &voiceAttachment{
		attachment:           &attachment{shared: true, hello: true},
		capabilityEnrollment: capabilityEnrollment{device: [16]byte{1}, revoked: make(chan struct{})},
	}
	relay := &attachedCoreRelay{payload: integrationRelayPayload,
		binding:   activityCoreBinding{logicalID: "core", enrollment: peer.capabilityEnrollment.revoked},
		state:     newCoreRelayState("core", nil),
		available: true, scope: "one", transition: 1,
		capabilities: []object{
			{"id": "checklist", "readOnly": true, "tool": dcsTool("query_checklist_status", "Read checklist", object{})},
			{"id": "synthetic", "readOnly": true, "tool": dcsTool("start_fallon_drill", "Read a fixture", object{})},
		},
	}
	peer.coreRelay = relay
	s := &voiceService{operation: &voiceOperation{ctx: context.Background()}, peers: map[*voiceAttachment]struct{}{peer: {}}}
	s.config.mode = "general"
	s.config.turnPolicy = kikiapp.GeneralPolicy()
	s.activities.selection = activitySelection{ID: reservedCoreActivity, Core: relay.binding}
	relay.state.publish("one", 0)
	relay.available = false
	peer.activityFeatures = []string{coreActivityFeature}
	relay.definition = activityDefinition{id: "fixture", revision: "first", instructions: "Current definition"}
	before := s.selectedFlightBinding()
	s.operation.lastSharedFlight = before
	unavailable := s.publicationTurnForFlight(peer, before)
	defer unavailable.cancelCtx()
	if before == nil || unavailable.catalog.definitionRevision != "first" || unavailable.catalog.contextAvailable || len(unavailable.catalog.tools) != 0 {
		t.Fatal("Unavailable registration lost its definition or gained tools")
	}
	peer.activityFeatures = nil
	relay.available = true
	relay.transition++
	relay.scope = "recovered"
	s.operation.observeSharedFlight(s.selectedFlightBinding())
	if s.operation.dcsMissionVersion != 1 {
		t.Fatal("Missing initial recovery transition")
	}
	before = s.selectedFlightBinding()
	relay.scope = "two"
	for _, tc := range []struct {
		name  string
		start *relayAdmission
		want  bool
	}{
		{"before restart", before, false},
		{"while loading", nil, false},
		{"after restart", s.selectedFlightBinding(), true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			turn := s.publicationTurnForFlight(peer, tc.start)
			defer turn.cancelCtx()
			if turn.catalog.contextAvailable != tc.want || turn.catalog.bind(&calls.Call{Name: "query_checklist_status"}) != tc.want {
				t.Fatalf("catalog does not match admission binding: %+v", turn.catalog)
			}
			if tc.want {
				if turn.catalog.bind(&calls.Call{Name: "start_fallon_drill"}) {
					t.Fatal("external capability claimed a reserved conversation tool name")
				}
				aliased := &calls.Call{Name: "provider_tool_1"}
				if !turn.catalog.bind(aliased) || turn.published(aliased.Name).descriptor["id"] != "synthetic" {
					t.Fatal("reserved-name collision did not resolve to the published capability")
				}
			}
		})
	}
}

func TestScopedTransitionsIncludeSourceOwner(t *testing.T) {
	op := voiceOperation{}
	a := relayAdmission{owner: &attachedCoreRelay{}, source: "source", scope: "one", transition: 1}
	op.observeSharedFlight(&a)
	b := a
	b.scope = "two"
	b.transition++
	op.observeSharedFlight(&b)
	op.observeSharedFlight(&b)
	if op.dcsMissionVersion != 1 {
		t.Fatal("duplicate transition")
	}
	c := b
	c.owner = &attachedCoreRelay{}
	op.observeSharedFlight(&c)
	if op.dcsMissionVersion != 2 {
		t.Fatal("replacement inherited transition")
	}
}

func TestSharedDCSFollowupRejectsUnpublishedToolsAndDeviceReads(t *testing.T) {
	read := object{"readOnly": true}
	current := &publishedTool{descriptor: read}
	device := &publishedTool{descriptor: read, device: &capabilityPublication{}}
	turn := &dcsTurn{catalog: &publicationTurn{byName: map[string]*publishedTool{
		"steering": current, "device": device,
	}}}
	for _, tc := range []struct {
		call calls.Call
		want bool
	}{
		{calls.Call{Name: "steering"}, true},
		{calls.Call{Name: "unpublished"}, false},
		{calls.Call{Name: "device"}, false},
	} {
		if turn.allowsFollowupRead(&tc.call) != tc.want {
			t.Fatalf("unexpected follow-up admission for %s, want %v", tc.call.Name, tc.want)
		}
	}
}

func fixtureTools(prefix string, count int, readOnly bool) []any {
	tools := make([]any, count)
	for i := range tools {
		id := prefix + strconv.Itoa(i)
		tools[i] = object{"id": id, "readOnly": readOnly, "tool": dcsTool(id, "Fixture tool "+id, object{})}
	}
	return tools
}

func TestPublishedDeviceReadAtRealtimeBoundary(t *testing.T) {
	for _, adapter := range []string{"OpenAI", "Grok", "OpenAI end", "OpenAI 17 tools"} {
		t.Run(adapter, func(t *testing.T) {
			wrap := func(l net.Listener) net.Listener { return &capabilityFixtureListener{Listener: l} }
			var f *realtimeFixture
			if adapter == "Grok" {
				f = newGrokFixtureWithListener(t, nil, nil, wrap, nil)
			} else if adapter == "OpenAI end" {
				f = newRealtimeFixtureWithConfig(t, wrap, nil, func(cfg *serviceConfig) {
					cfg.generalEndTool = true
				})
			} else {
				f = newRealtimeFixture(t, wrap)
			}
			p, initial := capabilityPeer(t, f.ln)
			expectSharedFrame(p, "conversation_ready", initial, "0")
			p.read("capability_availability")
			definition := object{"id": "fixture-reading", "readOnly": true, "tool": dcsTool("read_fixture", "Return a fixture reading.", object{"zone": object{"type": "string"}, "scaled": object{"type": "boolean"}}, "zone")}
			definitions := []any{definition}
			if adapter == "OpenAI 17 tools" {
				definitions = append(definitions, fixtureTools("read_extra_", 16, true)...)
			}
			p.send(object{"type": capabilityPublish, "request_id": 2, "context": object{"device": "Desk", "reading": "Overcast"}, "capabilities": definitions})
			publication := p.read("capability_publish_reply")
			if publication["result"] != "ok" {
				t.Fatal(publication)
			}
			providers := p.read("capability_availability")["providers"].([]any)
			if len(providers) != 1 || providers[0].(object)["provider_id"] != publication["provider_id"] {
				t.Fatalf("unexpected availability: %v", providers)
			}
			available, err := json.Marshal(providers[0].(object)["capabilities"])
			if err != nil {
				t.Fatal(err)
			}
			published, err := json.Marshal(definitions)
			if err != nil || string(available) != string(published) {
				t.Fatalf("availability differs from publication: %s, %v", available, err)
			}
			p.send(object{"type": "media_ready", "request_id": 4, "ready": true})
			p.reply(4)
			p.status(nil, false, false)
			p.send(object{"type": "start", "request_id": 5})
			op := p.reply(5)["operation_id"]
			p.status(op, false, false)
			expectSharedEvent(p, "conversation_event", initial, "1", "state")
			f.watch(f.peers)
			sendTurn(p, op, 6, 1, testPCM(12, 9))
			f.wsCommand("input_audio_buffer.append")
			var offered object
			if adapter == "Grok" {
				offered = f.wsCommand("session.update")["session"].(object)
			}
			f.wsCommand("input_audio_buffer.commit")
			f.provider(f.committed("fixture-input"))
			if adapter != "Grok" {
				offered = f.wsCommand("response.create")["response"].(object)
			}
			instructions, _ := offered["instructions"].(string)
			if !strings.Contains(instructions, "Device registration (data):") ||
				!strings.Contains(instructions, `"context":{"device":"Desk","reading":"Overcast"}`) {
				t.Fatalf("missing device observation in %s instructions: %s", adapter, instructions)
			}
			list := offered["tools"].([]any)
			list = withoutRealTimerTools(list)
			if adapter == "OpenAI end" {
				if len(list) != 2 || list[0].(object)["name"] != "read_fixture" || list[1].(object)["name"] != endConversationToolName {
					t.Fatal(offered)
				}
				f.provider(responseCreated("end", offered["metadata"].(object)["turn"].(string)))
				p.reply(7)
				f.provider(endConversationResponse("end"))
				if status := fixtureReadUntil(p, "status", nil); status["operation_id"] != nil || status["reason"] != "operation_ended" {
					t.Fatal(status)
				}
				return
			}
			var got, want []string
			for _, tool := range list {
				got = append(got, tool.(object)["name"].(string))
			}
			for _, descriptor := range definitions {
				want = append(want, descriptor.(object)["tool"].(object)["name"].(string))
			}
			slices.Sort(got)
			slices.Sort(want)
			if !slices.Equal(got, want) {
				t.Fatalf("model tools = %v, want %v", got, want)
			}
			response, callID := "fixture-response", "fixture-call"
			args := "{\"zone\":\"UTC\",\"scaled\":true}"
			if adapter == "Grok" {
				p.reply(7)
				f.provider(object{"type": "response.created", "response": object{"id": response}})
				f.provider(object{"type": "response.function_call_arguments.done", "response_id": response, "name": "read_fixture", "call_id": callID, "arguments": args})
				f.provider(object{"type": "response.done", "response_id": response, "response": object{"status": "completed", "output": []object{{"id": "fixture-item", "type": "function_call", "call_id": callID}}}})
			} else {
				f.provider(responseCreated(response, offered["metadata"].(object)["turn"].(string)))
				p.reply(7)
				f.provider(object{"type": "response.done", "response": object{"id": response, "status": "completed", "output": []object{{"id": "fixture-item", "type": "function_call", "status": "completed", "call_id": callID, "name": "read_fixture", "arguments": args}}}})
			}
			f.provider(savedProgramFinal("fixture-input", "Read the fixture.", -0.1))
			call := fixtureReadUntil(p, "capability_invoke", nil)
			if call["publication_id"] != publication["publication_id"] || call["capability_id"] != "fixture-reading" || call["read_only"] != true || call["arguments"].(object)["scaled"] != true {
				t.Fatal(call)
			}
			p.send(object{"type": capabilityResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"], "call_id": call["call_id"], "conversation_id": call["conversation_id"], "result": "executed", "output": object{"value": 9}})
			if adapter == "Grok" {
				update := f.wsCommand("session.update")["session"].(object)
				if len(update["tools"].([]any)) != 0 {
					t.Fatal(update)
				}
			}
			item := f.wsCommand("conversation.item.create")["item"].(object)
			var result object
			if json.Unmarshal([]byte(item["output"].(string)), &result) != nil || result["data"].(object)["value"] != float64(9) || item["call_id"] != callID {
				t.Fatal(item)
			}
		})
	}
}

func TestPublicationReplacementUpdatesProviderToolSets(t *testing.T) {
	for _, adapter := range []string{"OpenAI", "Grok"} {
		t.Run(adapter, func(t *testing.T) {
			wrap := func(l net.Listener) net.Listener { return &capabilityFixtureListener{Listener: l} }
			var f *realtimeFixture
			if adapter == "Grok" {
				f = newGrokFixtureWithListener(t, nil, nil, wrap, nil)
			} else {
				f = newRealtimeFixture(t, wrap)
			}
			p, initial := capabilityPeer(t, f.ln)
			expectSharedFrame(p, "conversation_ready", initial, "0")
			p.read("capability_availability")
			p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
			p.reply(2)
			p.status(nil, false, false)
			p.send(object{"type": "start", "request_id": 3})
			op := p.reply(3)["operation_id"]
			p.status(op, false, false)
			expectSharedEvent(p, "conversation_event", initial, "1", "state")
			f.watch(f.peers)
			var previous string
			for i, name := range []string{"new_read", "new_read", "second_read", ""} {
				id := strconv.Itoa(i)
				var defs = []object{}
				if name != "" {
					defs = append(defs, object{"id": "registration-" + id, "readOnly": true, "tool": dcsTool(name, "Current definition "+id, object{})})
				}
				p.send(object{"type": capabilityPublish, "request_id": 10 + i, "context": object{}, "capabilities": defs})
				if ack := p.read("capability_publish_reply"); ack["result"] != "ok" {
					t.Fatal(ack)
				}
				p.read("capability_availability")
				req := 100 + 2*i
				sendTurn(p, op, req, i+1, testPCM(12, 9))
				f.wsCommand("input_audio_buffer.append")
				var offer object
				if adapter == "Grok" {
					offer = f.wsCommand("session.update")["session"].(object)
				}
				f.wsCommand("input_audio_buffer.commit")
				f.provider(f.committed("pilot-" + id))
				if adapter == "OpenAI" {
					offer = f.wsCommand("response.create")["response"].(object)
				}
				tools, _ := offer["tools"].([]any)
				tools = withoutRealTimerTools(tools)
				if len(tools) != len(defs) || name != "" && (tools[0].(object)["name"] != name || tools[0].(object)["description"] != "Current definition "+id) {
					t.Fatal(offer)
				}
				response := "reply-" + id
				if adapter == "OpenAI" {
					f.provider(responseCreated(response, offer["metadata"].(object)["turn"].(string)))
				} else {
					f.provider(object{"type": "response.created", "response": object{"id": response}})
				}
				p.reply(req + 1)
				if previous != "" {
					f.provider(object{"type": "response.done", "response_id": previous, "response": object{"id": previous, "status": "completed", "output": []object{{"type": "function_call", "status": "completed", "id": "retired-item-" + id, "call_id": "retired-call-" + id, "name": "new_read", "arguments": "{}"}}}})
				}
				if adapter == "OpenAI" {
					f.provider(object{"type": "response.done", "response": object{"id": response, "status": "completed", "output": []object{}}})
				} else {
					f.provider(object{"type": "response.done", "response_id": response, "response": object{"status": "completed", "output": []object{}}})
				}
				p.status(op, false, false)
				previous = response
			}
		})
	}
}

func TestDeviceReadDispatchAfterLocalRevocation(t *testing.T) {
	t.Run("implicit", func(t *testing.T) {
		testDeviceReadAfterRevocation(t, "Read workspace status", false)
	})
	t.Run("named", func(t *testing.T) {
		testDeviceReadAfterRevocation(t, "Read workspace status on Hangar PC", true)
	})
}

func testDeviceReadAfterRevocation(t *testing.T, text string, wantRemote bool) {
	s, capture := requestFixture(t)
	s.state = s.operation.state
	s.config.mode = "general"
	s.activities.selection = activitySelection{}
	capture.capabilityNegotiated = true
	capture.capabilityEnrollment.device = [16]byte{1}
	provider := func(id byte, revoked <-chan struct{}) *voiceAttachment {
		p := &voiceAttachment{
			attachment: &attachment{hello: true, shared: true}, out: make(chan deliveryItem, 1),
			capabilityNegotiated: true, capabilityEnrollment: capabilityEnrollment{[16]byte{id}, revoked},
		}
		p.publication = &capabilityPublication{peer: p, descriptors: []object{
			{"id": "workspace-status", "readOnly": true, "tool": clientActivityFixtureTool()},
		}}
		s.peers[p] = struct{}{}
		return p
	}
	localRevoked := make(chan struct{})
	provider(1, localRevoked)
	remote := provider(2, make(chan struct{}))
	remote.publication.descriptors = append(remote.publication.descriptors,
		object{"id": "update", "readOnly": false, "tool": dcsTool("update_workspace", "Update workspace.", object{})})
	s.deviceLabels = map[[16]byte]string{remote.capabilityEnrollment.device: "hangar pc"}
	close(localRevoked)

	g := s.reserveGeneration(1, capture)
	g.dcs = s.publicationTurnForFlight(capture, nil)
	if g.dcs == nil || len(g.dcs.catalog.tools) != 1 {
		t.Fatal("expected only the remote read after local revocation")
	}
	if tool := g.dcs.published("workspace_status"); tool == nil || tool.device != remote.publication {
		t.Fatal("remote read missing from catalog")
	}
	s.pilot = &pilotTurn{origin: capture, epoch: g.epoch, published: true, text: text}
	call := &calls.Call{CallID: "read", Name: "workspace_status", Arguments: "{}"}
	if !g.tools.Admit(call, nil, false) {
		t.Fatal("read admission failed")
	}
	s.dispatchPublishedTool(g, s.operation, call, false)
	if wantRemote {
		if len(remote.out) != 1 {
			t.Fatal("explicitly named remote read was not queued")
		}
		invocation := (<-remote.out).capability
		if invocation == nil || invocation.selection.publication != remote.publication {
			t.Fatal("expected an invocation on the remote publication")
		}
		invocation.timer.Stop()
		return
	}
	if len(remote.out) != 0 || len(s.operation.writes) != 1 {
		t.Fatal("expected rejection without a remote invocation")
	}
	if result := (<-s.operation.writes).toolResult; result["reason"] != "device_rejected" {
		t.Fatal(result)
	}
}

func TestDeviceReadTargetsAndRefreshDestination(t *testing.T) {
	device := func(id byte, label string) *voiceAttachment {
		p := &voiceAttachment{capabilityEnrollment: capabilityEnrollment{device: [16]byte{id}, revoked: make(chan struct{})}, capabilityNegotiated: true}
		p.attachment = &attachment{hello: true, shared: true, savedCatalogRefresh: true, send: func(object) error { return nil }}
		p.programAuthority.Store(true)
		p.publication = &capabilityPublication{peer: p, context: object{"device": label}}
		return p
	}
	capture, local, remote := device(1, "Phone"), device(1, "Phone"), device(2, "Hangar PC")
	s := &voiceService{peers: map[*voiceAttachment]struct{}{capture: {}, local: {}, remote: {}}}
	s.deviceLabels = map[[16]byte]string{local.capabilityEnrollment.device: "phone", remote.capabilityEnrollment.device: "hangar pc", {3}: "hangar"}
	// Another app on the same enrolled device can publish without a device label.
	sibling := device(2, "")
	sibling.publication = nil
	sibling.capabilityProvider = "sibling"
	s.peers[sibling] = struct{}{}
	if err := s.publishCapabilities(sibling, command{data: object{"request_id": 1, "context": object{}, "capabilities": []any{}}}); err != nil {
		t.Fatal(err)
	}
	delete(s.peers, sibling)
	capture.savedCatalogRefresh = false
	g := &generation{origin: capture, epoch: &deliveryEpoch{}}
	s.pilot = &pilotTurn{origin: capture, epoch: g.epoch, published: true}
	for _, test := range []struct {
		utterance string
		want      *voiceAttachment
	}{
		{"Read my location", local}, {"Read the data on Hangar PC", remote}, {"Where is my Hangar PC?", remote},
		{"Read it from retired PC", nil}, {"Read it using Phone and from Hangar PC", nil},
		{"Report the label called Hangar PC", local}, {"Read the log from Hangar", nil},
		{"Where is the Hangar PC?", remote}, {"Read the status of the Hangar PC", remote},
		{"Where is the retired PC?", nil}, {`Read the log from "Hangar PC"`, remote}, {"Find notes on runway markings", local},
		{"Find notes about laptop batteries", local}, {"Read status from yesterday", local}, {"Show Hangar PC's status", remote},
		{"Report retired PC status", nil}, {"What's my location on the Hangar PC?", remote},
	} {
		s.pilot.text = test.utterance
		for _, candidate := range []*voiceAttachment{local, remote} {
			if s.deviceReadDestination(g, candidate.publication) != (test.want == candidate) {
				t.Fatalf("%s resolved incorrectly for %v", test.utterance, candidate.publication.context)
			}
		}
	}
	r := &savedProgramRequest{origin: capture}
	if got := s.refreshDestination(r); got != local {
		t.Fatal("did not prefer the capture device registration")
	}
	r.proposal.device = "Hangar PC"
	if got := s.refreshDestination(r); got != remote {
		t.Fatal("missed named executor")
	}
	r.proposal.device = "Other PC"
	if got := s.refreshDestination(r); got != nil {
		t.Fatal("redirected missing destination")
	}
}
