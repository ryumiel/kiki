package voice

import (
	"cmp"
	"context"
	"encoding/json"
	"maps"
	"slices"
	"strconv"
	"strings"
	"time"
)

// The owner builds the catalog before committing input. Provider readers and
// writers only consult this immutable snapshot, including for Grok's automatic
// response to a commit.
type publicationTurn struct {
	generalActivity    bool
	mission            bool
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
	descriptor object
	device     *capabilityPublication
}

func (relay *attachedCoreRelay) flightBinding() *coreBinding {
	if relay.mission == nil || relay.missionUnavailable {
		return nil
	}
	raw, err := json.Marshal(relay.mission)
	var binding coreBinding
	if err != nil || json.Unmarshal(raw, &binding) != nil || !binding.Matches(binding) {
		return nil
	}
	return &binding
}

func (s *voiceService) selectedFlightBinding() *coreBinding {
	if s.activities.selection.kind == activityDCS {
		for peer := range s.peers {
			if peer.relayAccess() && peer.coreRelay.binding == s.activities.selection.core {
				return peer.coreRelay.flightBinding()
			}
		}
	}
	return nil
}

func (s *voiceService) publicationTurnForFlight(p *voiceAttachment, admitted *coreBinding) *dcsTurn {
	if !p.shared || s.operation.hostedTraining != nil || s.operationMode() != "general" {
		return nil
	}
	catalog := &publicationTurn{generalActivity: s.activities.selection.kind != activityDCS, revision: s.activities.selectionRevision, byName: make(map[string]*publishedTool), tools: []object{}}
	used := map[string]bool{endConversationToolName: true, savedProgramToolName: true, deviceClockCapability: true}
	for _, tool := range slices.Concat(realTimerTools, conditionalAlertTools, flightNoteTools) {
		used[tool["name"].(string)] = true
	}
	for _, tool := range rioConversationTools {
		used[tool["name"].(string)] = true
	}
	add := func(d object, device *capabilityPublication) string {
		tool := maps.Clone(d["tool"].(object))
		name := tool["name"].(string)
		for n := 1; used[name]; n++ {
			name = "provider_tool_" + strconv.Itoa(n)
		}
		used[name] = true
		tool["name"] = name
		catalog.tools = append(catalog.tools, tool)
		catalog.byName[name] = &publishedTool{descriptor: d, device: device}
		return name
	}
	prompts := s.state.prompts
	if s.activities.selection.kind == activityDCS {
		if retained, ok := s.shared.promptSets["dcs"].(object); ok {
			prompts = retained
		}
		for peer := range s.peers {
			core := peer.coreRelay
			if !peer.relayAccess() || core.binding != s.activities.selection.core {
				continue
			}
			catalog.registered = slices.Contains(peer.activityFeatures, coreActivityFeature)
			if catalog.registered {
				catalog.definitionRevision = core.definition.revision
				catalog.instructions = core.definition.instructions
			}
			binding := core.flightBinding()
			if admitted == nil || binding == nil || !admitted.Matches(*binding) {
				break
			}
			catalog.mission = true
			catalog.core, catalog.publication = core, core.state.current.id
			display, _ := json.Marshal(core.context)
			catalog.instructions += "\nSelected Core display context (data): " + string(display)
			for _, d := range core.capabilities {
				if d["readOnly"] != true && (!p.activityAccess() || !p.capabilityEnrollment.active()) {
					continue
				}
				name := add(d, nil)
				if catalog.registered {
					continue
				}
				// Older Integration peers supply role markers instead of activity instructions.
				switch d["purpose"] {
				case "mission_time":
					catalog.instructions += "\nUse " + name + " for mission time and unspecified time in this mission."
				case "flight_status":
					catalog.instructions += "\nUse " + name + " for flight status and unspecified status in this mission."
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
				if d["readOnly"] != true || d["activity_scoped"] == true || (d["id"] == deviceClockCapability && (!s.config.respondsOnCommit || p != peer || p.deviceClock().publication == nil)) {
					continue
				}
				name := add(d, peer.publication)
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
	if s.activities.selection.kind != activityDCS && len(catalog.tools) == 0 && !s.config.respondsOnCommit {
		return nil
	}
	ctx, cancel := context.WithCancel(s.operation.ctx)
	return &dcsTurn{ctx: ctx, cancelCtx: cancel, prompts: prompts, catalog: catalog, relayTools: catalog.tools}
}

func (t *publicationTurn) bind(call *dcsToolCall) bool {
	if t == nil {
		return true
	}
	call.publicationTool = t.byName[call.Name]
	return call.publicationTool != nil
}

func publishedClockOutput(output object) object {
	switch output["status"] {
	case "current":
		display, ok := output["display"].(string)
		if parsed, err := time.Parse("15:04:05", display); ok && len(output) == 2 && err == nil && parsed.Format("15:04:05") == display {
			return output
		}

	case "stale", "unavailable":
		if len(output) == 1 {
			return output
		}
	}
	return object{"status": "unavailable"}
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
	call       *dcsToolCall
}

func (s *voiceService) resumeDeviceRead(g *generation) {
	call := g.deviceRead
	g.deviceRead = nil
	g.deviceReadTimer.Stop()
	if s.current != g.origin || s.operation == nil || g.retired {
		return
	}
	s.dispatchPublishedTool(g, s.operation, call, false)
}
