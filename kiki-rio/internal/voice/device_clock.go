package voice

import (
	"context"
	"encoding/json"
	"regexp"
	"slices"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
)

const deviceClockCapability = "read_device_clock"

var deviceClockTool = dcsTool(deviceClockCapability,
	"Read the capturing device's clock when the user explicitly asks for real-world time. Do not call for mission time or for hypothetical requests.", object{})

var deviceClockFallbackTool = dcsTool(deviceClockCapability,
	"Read the capturing device's real-world clock for a time question when there is no current mission. Identify the clock source. Do not substitute it for explicitly requested mission time.", object{})

var deviceClockTimestamp = regexp.MustCompile(`^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,9})?(Z|[+-]([01]\d|2[0-3]):[0-5]\d)$`)

func (p *voiceAttachment) deviceClock() capabilitySelection {
	publication := p.publication
	if publication == nil {
		return capabilitySelection{}
	}
	for _, descriptor := range publication.descriptors {
		if descriptor["id"] != deviceClockCapability || descriptor["readOnly"] != true {
			continue
		}
		tool := descriptor["tool"].(object)
		params := tool["parameters"].(object)
		if tool["name"] == deviceClockCapability && len(params["properties"].(object)) == 0 {
			return capabilitySelection{publication, descriptor}
		}
	}
	return capabilitySelection{}
}

func decodeDeviceClockTerminal(raw []byte, f *providerFact) bool {
	if !endConversationIdentityIsUnambiguous(raw, f.response) {
		return false
	}
	var event struct {
		Response struct {
			Status string `json:"status"`
			Output []struct {
				Type      string `json:"type"`
				Status    string `json:"status"`
				ID        string `json:"id"`
				CallID    string `json:"call_id"`
				Name      string `json:"name"`
				Arguments string `json:"arguments"`
			} `json:"output"`
		} `json:"response"`
	}
	if json.Unmarshal(raw, &event) != nil {
		return false
	}
	cancelled := event.Response.Status == "cancelled"
	if event.Response.Status != "completed" && !cancelled {
		return false
	}
	callIndex := -1
	seen := make(map[string]struct{}, len(event.Response.Output))
	for i, output := range event.Response.Output {
		if _, duplicate := seen[output.ID]; duplicate {
			return false
		}
		seen[output.ID] = struct{}{}
		if output.Type != "function_call" {
			continue
		}
		if callIndex >= 0 || output.Name != deviceClockCapability {
			return false
		}
		callIndex = i
	}
	if callIndex < 0 {
		return false
	}
	item := event.Response.Output[callIndex]
	if !cancelled {
		var args object
		if item.Status != "completed" || !validRealtimeID(item.ID) || !validRealtimeID(item.CallID) ||
			json.Unmarshal([]byte(item.Arguments), &args) != nil || args == nil || len(args) != 0 {
			return false
		}
	}
	var media realtimeEnvelope
	if json.Unmarshal(raw, &media) != nil {
		return false
	}
	media.Response.Output = slices.Delete(media.Response.Output, callIndex, callIndex+1)
	part, text, err := media.terminalAudio()
	if err != nil {
		return false
	}
	f.part, f.text = part, text
	if cancelled {
		f.kind, f.cancelled = factTerminal, true
	} else {
		f.kind, f.item = factDeviceClock, item.ID
		f.tool = &calls.Call{ItemID: item.ID, CallID: item.CallID, Name: item.Name, Arguments: item.Arguments}
	}
	return true
}

type realtimeToolReply struct {
	memoryID    string
	turnLocalID string
	callID      string
	output      object
}

func (s *voiceService) dispatchDeviceClock(g *generation, call *calls.Call) {
	if g.memory != nil && g.memory.calls > 0 && !g.allowsSaveRead() {
		s.lose()
		return
	}
	if g.progress.terminal || g.base == nil && g.clock.publication == nil || !g.tools.startClock(call) {
		return
	}
	// This provider response is already complete. If the capture retires
	// while waiting for its clock, the next response is still cancellable.
	g.response = ""
	g.createDispatch = &providerDispatch{}
	answer := func(result string, output object) {
		p := g.origin
		_, attached := s.peers[p]
		if !g.tools.settleClock(call) || !attached || s.operation == nil || s.generation != g || g.retired || s.current != p || p.epoch != g.epoch {
			return
		}
		response := object{"result": result}
		if result == "executed" && (g.clock.publication != p.publication || !p.capabilityAccess()) {
			s.finishGeneration()
			return
		}
		if result == "executed" {
			g.coreRelaySpeech = coreRelayReadSpeech{device: g.clock.publication}
			response["local_time"] = output["local_time"]
		}
		toolReply := &realtimeToolReply{callID: call.Native().Call, output: response, turnLocalID: dcsResultItemID(g.token)}
		action := providerAction{
			providerActionID: providerActionID{kind: providerCreate, turn: g.token},
			dispatch:         g.createDispatch, route: g.dcs.providerRoute(),
		}
		action.saveSequence = g.memory.completedChange()
		if g.base == nil {
			action.clockResult = toolReply
		} else if g.base.author.active() {
			action.rioResult = toolReply
		} else {
			s.finishGeneration()
			return
		}
		s.operation.writes <- action
	}
	var authorized bool
	if g.base == nil {
		authorized = s.invokeCapability(g.clock, s.shared.ID(), s.state.id, object{}, answer)
	} else {
		auth := &capabilityAuthorization{baseAuthor: g.base.author, clock: g, origin: g.origin,
			operation: s.operation, epoch: g.epoch}
		authorized = s.invokeDeviceCapability(g.clock, s.shared.ID(), s.state.id, object{},
			func(result, _ string, output object) { answer(result, output) }, auth)
	}
	if !authorized {
		answer("unavailable", nil)
	}
}

func (s *voiceService) retireQueuedClockReads(g *generation) {
	if !g.tools.clockUsed || g.base == nil {
		return
	}
	for _, call := range s.capabilityCalls {
		if auth := call.authorization; auth != nil && auth.clock == g {
			s.retireQueuedCapability(call, false)
		}
	}
}

func validDeviceClockResult(output object) bool {
	value, ok := output["local_time"].(string)
	if !ok || len(output) != 1 || !deviceClockTimestamp.MatchString(value) {
		return false
	}
	_, err := time.Parse(time.RFC3339Nano, value)
	return err == nil
}

func (p *realtimeProvider) writeToolReply(ctx context.Context, action providerAction, reply *realtimeToolReply) error {
	output, err := json.Marshal(reply.output)
	if err != nil {
		return err
	}
	item := object{"type": "function_call_output", "call_id": reply.callID, "output": string(output)}
	if reply.memoryID != "" {
		item["id"] = reply.memoryID
	}
	if reply.turnLocalID != "" {
		item["id"] = reply.turnLocalID
	}
	generalID := ""
	if set := action.instructionsForTurn(); set != nil && set.activity == "" && reply.turnLocalID == "" {
		if reply.memoryID == "" {
			item["id"] = newConversationID()
		}
		generalID = item["id"].(string)
	}
	if err := p.writeTurnMessage(ctx, action, object{"type": "conversation.item.create", "item": item}); err != nil {
		return err
	}
	p.rememberGeneralItem(generalID)
	if reply.turnLocalID != "" {
		p.rememberDCSHistory(reply.turnLocalID)
		p.relayReadHistoryPending.Store(true)
	}
	return nil
}
