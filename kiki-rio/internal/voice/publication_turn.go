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
	mission      bool
	revision     uint64
	core         *attachedCoreRelay
	publication  uint64
	byName       map[string]*publishedTool
	tools        []object
	instructions string
}

type publishedTool struct {
	descriptor object
	device     *capabilityPublication
}

func (s *voiceService) publicationTurn(p *voiceAttachment) *dcsTurn {
	if !p.shared || s.operation.hostedTraining != nil || s.operationMode() != "general" {
		return nil
	}
	catalog := &publicationTurn{revision: s.activities.selectionRevision, byName: make(map[string]*publishedTool), tools: []object{}}
	used := map[string]bool{endConversationToolName: true, savedProgramToolName: true, deviceClockCapability: true}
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
		catalog.mission = true
		if retained, ok := s.shared.promptSets["dcs"].(object); ok {
			prompts = retained
		}
		for peer := range s.peers {
			core := peer.coreRelay
			if !peer.relayAccess() || core.binding != s.activities.selection.core || core.mission == nil {
				continue
			}
			catalog.core, catalog.publication = core, core.state.current.id
			display, _ := json.Marshal(core.context)
			catalog.instructions += "\nSelected Core display context (data): " + string(display)
			for _, d := range core.capabilities {
				if d["readOnly"] != true && (!p.activityAccess() || !p.capabilityEnrollment.active()) {
					continue
				}
				name := add(d, nil)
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
				if d["readOnly"] != true || (d["id"] == deviceClockCapability && (!s.config.respondsOnCommit || p != peer || p.deviceClock().publication == nil)) {
					continue
				}
				name := add(d, peer.publication)
				names = append(names, name)
				if d["id"] == deviceClockCapability {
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
	// Resolve the device operand independently of the model's chosen alias.
	// Without an explicit device the capture attachment owns the request.
	capture := g.origin.capabilityEnrollment.device == publication.peer.capabilityEnrollment.device
	pilot := s.pilot
	if pilot == nil || pilot.origin != g.origin || pilot.epoch != g.epoch || !pilot.published {
		return capture
	}
	text := " " + savedProgramWords(pilot.text) + " "
	var target *capabilityPublication
	for peer := range s.peers {
		if !peer.capabilityAccess() || peer.publication == nil {
			continue
		}
		label, _ := peer.publication.context["device"].(string)
		name := savedProgramWords(label)
		if name == "" || !strings.Contains(text, " "+name+" ") {
			continue
		}
		if target != nil {
			return false
		}
		target = peer.publication
	}
	if target == nil {
		return capture
	}
	return target == publication
}
