package voice

import (
	"cmp"
	"context"
	"encoding/json"
	"maps"
	"slices"
	"strconv"
	"strings"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/conditions"
)

// The owner builds the catalog before committing input. Provider readers and
// writers consult this immutable catalog. The separate observation set can
// only lose evidence before an instruction write.
type publicationTurn struct {
	generalActivity    bool
	contextAvailable   bool
	observations       bool
	captured           *turnObservations
	allowConditions    bool
	moduleOwnsNotes    bool
	revision           uint64
	core               *attachedCoreRelay
	publication        uint64
	byName             map[string]*publishedTool
	tools              []object
	instructions       string
	definitionRevision string
	registered         bool
}

type publishedTool struct {
	descriptor       object
	device           *capabilityPublication
	readContinuation bool
}

// General owns its own tools. Add only the capture peer's opt-in spatial
// read, without importing unrelated publications or shadowing a primitive.
func generalSpatialCatalog(in *inputLease) *publicationTurn {
	const name = "read_selected_object"
	p := in.origin
	if !in.base.general || in.utterance <= 0 || in.base.primitives[name] != "" ||
		!p.capabilityAccess() || p.publication == nil {
		return nil
	}
	for _, d := range p.publication.descriptors {
		if d["id"] != spatialCapability || d["readOnly"] != true || d["activity_scoped"] == true {
			continue
		}
		tool := d["tool"].(object)
		if tool["name"] != name || len(tool["parameters"].(object)["properties"].(object)) != 0 {
			continue
		}
		return &publicationTurn{generalActivity: true, revision: in.activityRevision,
			tools: []object{tool}, byName: map[string]*publishedTool{
				name: {descriptor: d, device: p.publication},
			}}
	}
	return nil
}

func (s *voiceService) selectedFlightBinding() *relayAdmission {
	if s.activities.selection.HasCore() {
		for peer := range s.peers {
			if peer.relayAccess() && peer.coreRelay.binding == s.activities.selection.Core {
				return peer.coreRelay.marker()
			}
		}
	}
	return nil
}

func (s *voiceService) publicationTurnForFlight(p *voiceAttachment, admitted *relayAdmission) *dcsTurn {
	if !p.shared || s.config.mode != "general" {
		return nil
	}
	catalog := &publicationTurn{generalActivity: !s.activities.selection.HasCore(), revision: s.activities.selection.Revision, byName: make(map[string]*publishedTool), tools: []object{}}
	used := map[string]bool{reportProblemName: true, endConversationToolName: true, savedProgramToolName: true, deviceClockCapability: true}
	noteNames := make(map[string]bool, len(s.config.integration.Notes))
	for _, tool := range s.config.integration.Notes {
		noteNames[tool["name"].(string)] = true
	}
	for _, tool := range slices.Concat(realTimerTools, conditions.Tools, s.config.integration.Notes) {
		used[tool["name"].(string)] = true
	}
	for _, name := range s.config.turnPolicy.ReservedToolNames {
		used[name] = true
	}
	add := func(d object, device *capabilityPublication, module, readContinuation bool) string {
		tool := maps.Clone(d["tool"].(object))
		name := tool["name"].(string)
		for n := 1; memoryName(name) || used[name] && !(module && noteNames[name] && name == tool["name"]); n++ {
			name = "provider_tool_" + strconv.Itoa(n)
		}
		used[name] = true
		tool["name"] = name
		catalog.tools = append(catalog.tools, tool)
		catalog.byName[name] = &publishedTool{descriptor: d, device: device,
			readContinuation: readContinuation}
		return name
	}
	prompts := s.state.prompts
	if s.activities.selection.HasCore() {
		for peer := range s.peers {
			core := peer.coreRelay
			if !peer.relayAccess() || core.binding != s.activities.selection.Core {
				continue
			}
			catalog.registered = slices.Contains(peer.activityFeatures, coreActivityFeature)
			binding := core.marker()
			if admitted == nil || binding == nil || *admitted != *binding {
				break
			}
			catalog.contextAvailable = core.available
			catalog.allowConditions = core.conditionDefinition != nil && core.available && p.activityAccess() && p.capabilityEnrollment.active()
			catalog.moduleOwnsNotes = core.ownsFlightRecords
			catalog.core, catalog.publication = core, core.state.current.id
			if !catalog.registered {
				if retained, ok := s.shared.promptSets[s.activities.selection.ID].(object); ok {
					prompts = retained
				}
			} else {
				catalog.definitionRevision = core.definition.revision
				catalog.instructions = core.definition.instructions
			}
			display, _ := json.Marshal(core.context)
			catalog.instructions += "\nSelected Core display context (data): " + string(display)
			if !core.available {
				break
			}
			for _, d := range core.capabilities {
				if d["readOnly"] != true && (!p.activityAccess() || !p.capabilityEnrollment.active()) {
					continue
				}
				metadata, module := core.moduleTools[d["id"].(string)]
				name := add(d, nil, module && catalog.moduleOwnsNotes, metadata.readContinuation)
				if catalog.registered {
					continue
				}
				// Older Integration peers supply role markers instead of activity instructions.
				if hint := core.payload.Hint; hint != nil {
					catalog.instructions += hint(d["purpose"], name)
				}
			}
			break
		}
	}
	if p.capabilityAccess() {
		var devices []*voiceAttachment
		for peer := range s.peers {
			if peer.capabilityAccess() && peer.publication != nil {
				devices = append(devices, peer)
			}
		}
		slices.SortFunc(devices, func(a, b *voiceAttachment) int { return cmp.Compare(a.capabilityProvider, b.capabilityProvider) })
		for _, peer := range devices {
			var names []string
			for _, d := range peer.publication.descriptors {
				if d["id"] == spatialCapability && peer != p {
					continue
				}
				if d["readOnly"] != true || d["activity_scoped"] == true || (d["id"] == deviceClockCapability && (!s.config.respondsOnCommit || p != peer || p.deviceClock().publication == nil)) {
					continue
				}
				name := add(d, peer.publication, false, false)
				names = append(names, name)
				if !catalog.registered && d["id"] == deviceClockCapability {
					catalog.instructions += "\nUse " + name + " only for the capturing device clock."
				}
			}
			if len(names) > 0 {
				display, _ := json.Marshal(object{"context": peer.publication.context, "tools": names, "capture_device": p.capabilityEnrollment.device == peer.capabilityEnrollment.device})
				catalog.instructions += "\nDevice registration (data): " + string(display)
			}
		}
	}
	if !s.activities.selection.HasCore() && len(catalog.tools) == 0 && !s.config.respondsOnCommit {
		return nil
	}
	ctx, cancel := context.WithCancel(s.operation.ctx)
	return &dcsTurn{compatibility: s.config.turnPolicy.Compatibility, integration: s.config.integration, ctx: ctx, cancelCtx: cancel, prompts: prompts, catalog: catalog, relayTools: catalog.tools}
}

func (t *publicationTurn) bind(call *calls.Call) bool {
	if t == nil {
		return true
	}
	return t.byName[call.Name] != nil
}

func (s *voiceService) deviceReadDestination(g *generation, publication *capabilityPublication) bool {
	capture := g.origin.capabilityEnrollment.device == publication.peer.capabilityEnrollment.device
	pilot := s.pilot
	if pilot == nil || pilot.origin != g.origin || pilot.epoch != g.epoch || !pilot.published {
		return false
	}
	words := strings.Fields(savedProgramWords(pilot.text))
	// Keep one last accepted name per enrolled device so disconnecting a
	// named provider cannot silently redirect a request to the capture device.
	var target [16]byte
	explicit := false
	for i := 0; i < len(words); i++ {
		before := i - 1
		if before >= 0 && words[before] == "the" {
			before--
		}
		literal := before >= 0 && slices.Contains([]string{"called", "named", "label"}, words[before])
		var longest int
		var matched [16]byte
		ambiguous := false
		for device, label := range s.deviceLabels {
			name := strings.Fields(label)
			end := i + len(name)
			if len(name) == 0 || end > len(words) || len(name) < longest || !slices.Equal(words[i:end], name) {
				continue
			}
			if len(name) > longest {
				matched, longest, ambiguous = device, len(name), false
			} else if matched != device {
				ambiguous = true
			}
		}
		if literal {
			if longest > 0 {
				i += longest - 1
			}
			continue
		}
		if longest == 0 {
			deviceNoun := slices.Contains([]string{"pc", "phone", "laptop", "desktop", "tablet", "workstation", "computer", "device"}, words[i])
			qualifier := i+1 < len(words) && slices.Contains([]string{"s", "status", "location", "clock"}, words[i+1])
			destination := false
			for j := max(0, i-3); j < i; j++ {
				if slices.Contains([]string{"on", "from", "using", "of", "my", "our", "is"}, words[j]) {
					destination = true
				}
			}
			if deviceNoun && (destination || qualifier) {
				return false
			}
			continue
		}
		if ambiguous || explicit && matched != target {
			return false
		}
		explicit, target = true, matched
		i += longest - 1
	}
	if !explicit {
		return capture
	}
	return target == publication.peer.capabilityEnrollment.device
}

type deviceReadExpired struct {
	generation *generation
	call       *calls.Call
}

func (s *voiceService) resumeDeviceRead(g *generation) {
	call := g.tools.ResumeAfterPilot()
	g.deviceReadTimer.Stop()
	if call == nil || !s.currentRequest(g) {
		return
	}
	s.dispatchPublishedTool(g, s.operation, call, false)
}
