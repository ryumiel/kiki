package voice

import (
	"context"
	"encoding/json"
	"maps"
	"os"
	"reflect"
	"slices"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
)

func TestCoreStructuredPublicationPreservesDeviceBoundary(t *testing.T) {
	tools := coremodule.ReadToolDescriptors[1:]
	for _, tool := range tools {
		name := tool["name"].(string)
		descriptor := object{"id": name, "readOnly": true, "tool": tool}
		if _, ok := publicationDescriptors([]any{descriptor}, true); !ok {
			t.Errorf("Core query %s rejected", name)
		}
		if _, ok := publicationDescriptors([]any{descriptor}, false); ok {
			t.Errorf("device query %s accepted", name)
		}
	}
	for _, tool := range coremodule.ActionToolDescriptors {
		name := tool["name"].(string)
		descriptor := object{"id": name, "readOnly": false, "tool": tool}
		if _, ok := publicationDescriptors([]any{descriptor}, true); !ok {
			t.Errorf("Core action %s rejected", name)
		}
		if _, ok := publicationDescriptors([]any{descriptor}, false); ok {
			t.Errorf("device action %s accepted", name)
		}
	}
	descriptor := object{"id": "query_navigation", "readOnly": true, "tool": tools[1]}
	if !validCoreArguments(descriptor, object{"select": "ownship", "reference_ids": []any{}}) {
		t.Error("structured arguments rejected")
	}
	if validCoreArguments(descriptor, object{"select": "ownship", "reference_ids": []any{}, "extra": true}) {
		t.Error("unexpected argument accepted")
	}
	if validCoreArguments(descriptor, object{"select": "ownship"}) {
		t.Error("missing required argument accepted")
	}
	nested := object{"select": object{"controls": []any{
		object{"id": "PLT_GEAR_LEVER", "output_index": float64(0)},
	}}}
	cockpit := object{"id": "query_cockpit", "readOnly": true, "tool": tools[0]}
	if !validCoreArguments(cockpit, nested) {
		t.Error("nested cockpit selector rejected before Core validation")
	}
	// A published schema cannot gain additional controls by reusing a known ID.
	mutated := object{}
	wire, err := json.Marshal(tools[1])
	if err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(wire, &mutated); err != nil {
		t.Fatal(err)
	}
	mutated["parameters"].(object)["additionalProperties"] = true
	if _, ok := publicationDescriptors([]any{object{"id": "query_navigation", "readOnly": true, "tool": mutated}}, true); ok {
		t.Error("altered Core schema accepted")
	}
}

func TestSharedRelayForwardsStructuredSelectors(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	service := &voiceService{ctx: ctx, peers: make(map[*voiceAttachment]struct{})}
	t.Cleanup(func() { cancel(); service.workers.Wait() })
	service.shared.Open()
	enrollment := make(chan struct{})
	service.config.relayPayload = integrationRelayPayload
	service.config.coreRelayGrant = func(e capabilityEnrollment) (coreRelayGrant, bool) {
		return coreRelayGrant{coreRef: fixtureCoreRef, name: "Fixture Core"}, e.revoked == enrollment
	}
	var frames []object
	peer := &voiceAttachment{
		capabilityEnrollment: capabilityEnrollment{device: [16]byte{1}, revoked: enrollment},
		out:                  make(chan deliveryItem, 8),
	}
	peer.attachment = &attachment{shared: true, send: func(frame object) error {
		frames = append(frames, frame)
		return nil
	}}
	service.peers[peer] = struct{}{}
	negotiateFixtureRelay(t, service, peer)
	peer.hello = true
	tools := coremodule.ReadToolDescriptors[1:]
	descriptors := []any{object{"id": "query_cockpit", "readOnly": true, "tool": tools[0]}}
	message := object{
		"type": coreRelayPublish, "activity_definition": fixtureRelayDefinition(), "context": object{}, "request_id": 1, "core_instance_id": "fixture",
		"capabilities": descriptors, "mission_state": object{"status": "current", "binding": object{
			"core_instance_id": "fixture", "mission_id": "mission", "generation": float64(1), "player_revision": float64(1),
		}},
	}
	if err := service.handleCoreRelay(peer, command{kind: coreRelayPublish, data: scopedFixture(message)}); err != nil {
		t.Fatal(err)
	}
	reply := frames[len(frames)-1]
	if reply["result"] != "ok" {
		t.Fatal(reply)
	}
	service.activities.selection = activitySelection{ID: reservedCoreActivity, Core: peer.coreRelay.binding}
	arguments := object{"select": object{"controls": []any{object{"id": "PLT_GEAR_LEVER", "output_index": float64(0)}}}}
	if !service.invokeSelectedCore(peer.coreRelay, relayPublicationID(reply["publication_id"]), "query_cockpit", arguments, true, func(string, object) {}) {
		t.Fatal("structured Core invocation rejected")
	}
	invocation := (<-peer.out).coreRelay.frame
	if invocation["capability_id"] != "query_cockpit" || !reflect.DeepEqual(invocation["arguments"], arguments) {
		t.Fatalf("selector changed during relay: %v", invocation)
	}
}

func TestNativeCoreHTTPCatalog(t *testing.T) {
	binary := os.Getenv("KIKI_RIO_TEST_CORE")
	if binary == "" {
		t.Skip("set KIKI_RIO_TEST_CORE to the built headless fixture")
	}
	route := nativeDCSFixture(t, binary, "ready")
	var catalog struct {
		Tools []object `json:"tools"`
	}
	if err := route.readJSON(context.Background(), "/v1/tools", nil, 65536, &catalog); err != nil {
		t.Fatal(err)
	}
	if len(catalog.Tools) != 16 {
		t.Fatalf("expected all 16 Core tools, got %d", len(catalog.Tools))
	}
	purposes := map[string]any{}
	for _, item := range catalog.Tools {
		if purpose, ok := item["purpose"]; ok {
			purposes[item["id"].(string)] = purpose
		}
	}
	if !maps.Equal(purposes, map[string]any{"query_mission_time": "mission_time", "query_flight_state": "flight_status"}) {
		t.Fatalf("unexpected HTTP tool purposes: %v", purposes)
	}
}

func TestIntegrationToolPublication(t *testing.T) {
	// Rust compares both arrays to VerifiedCoreRelay's active F-14 publication.
	raw, err := os.ReadFile("../../../test-data/core-relay-tools.json")
	if err != nil {
		t.Fatal(err)
	}
	var publication struct {
		Capabilities []any `json:"capabilities"`
		Module       []any `json:"module_capabilities"`
	}
	if err := json.Unmarshal(raw, &publication); err != nil {
		t.Fatal(err)
	}
	policy := RelayPayloadPolicy{}
	items, ok := policy.descriptors(publication.Capabilities, true)
	if !ok {
		t.Fatal("Rio rejected Integration's Core descriptors")
	}
	if !validRelayModuleCapabilities(publication.Module) {
		t.Fatal("Rio rejected Integration's module descriptors")
	}
	base := make(map[string]object)
	for _, item := range items {
		base[item["id"].(string)] = item
	}
	for _, id := range []string{
		"query_cockpit", "query_navigation", "query_radio_history", "query_mission",
		"execute_comm", "execute_checklist", "execute_jester",
	} {
		if base[id] == nil {
			t.Errorf("missing structured Core tool %s", id)
		}
	}
	for id, purpose := range map[string]string{"query_mission_time": "mission_time", "query_flight_state": "flight_status"} {
		item := maps.Clone(base[id])
		if item == nil {
			t.Fatalf("missing Core tool %s", id)
		}
		item["purpose"] = purpose
		if _, ok := policy.descriptors([]any{item}, true); ok {
			t.Errorf("relay accepted HTTP purpose on %s", id)
		}
	}
	var module []string
	for _, raw := range publication.Module {
		id := raw.(object)["capability"].(object)["id"].(string)
		if base[id] != nil {
			t.Errorf("module tool %s also published in base capabilities", id)
		}
		module = append(module, id)
	}
	slices.Sort(module)
	want := []string{"cancel_mission_timer", "list_flight_notes", "read_remembered_flight", "record_landing_note",
		"remember_flight_observation", "save_flight_note", "start_mission_timer"}
	if !slices.Equal(module, want) {
		t.Errorf("module tools = %v, want %v", module, want)
	}

	t.Run("seventeen tools per list", func(t *testing.T) {
		core := append(publication.Capabilities, fixtureTools("core_read_", max(0, 17-len(publication.Capabilities)), true)...)
		modules := publication.Module
		for _, tool := range fixtureTools("module_action_", max(0, 17-len(modules)), false) {
			modules = append(modules, object{"capability": tool})
		}
		message := scopedFixture(object{
			"type": coreRelayPublish, "request_id": 1, "context": object{}, "core_instance_id": "fixture",
			"mission_state":       object{"status": "current", "binding": object{"core_instance_id": "fixture"}},
			"activity_definition": fixtureRelayDefinition(), "capabilities": core, "module_capabilities": modules,
		})
		accepted := func() bool {
			wire, err := json.Marshal(message)
			if err != nil {
				t.Fatal(err)
			}
			cmd, err := decodeShared(wire, true)
			if err != nil {
				t.Fatal(err)
			}
			return !cmd.invalidCapabilityBody
		}
		if !accepted() {
			t.Fatal("rejected Core and Module publication")
		}
		message["module_capabilities"] = append(modules, modules[0])
		if accepted() {
			t.Fatal("accepted duplicate Module tool")
		}
	})
}
