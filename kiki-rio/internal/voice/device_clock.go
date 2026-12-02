package voice

import (
	"context"
	"encoding/json"
	"regexp"
	"time"

	"github.com/coder/websocket"
)

const deviceClockCapability = "read_device_clock"

var deviceClockTool = dcsTool(deviceClockCapability,
	"Read the capturing device's clock when the user explicitly asks for real-world time. Do not call for mission time or for hypothetical requests.", object{})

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
	if json.Unmarshal(raw, &event) != nil || event.Response.Status != "completed" || len(event.Response.Output) != 1 {
		return false
	}
	item := event.Response.Output[0]
	if item.Type != "function_call" || item.Status != "completed" || item.Name != deviceClockCapability ||
		!validRealtimeID(item.ID) || !validRealtimeID(item.CallID) {
		return false
	}
	var args object
	if json.Unmarshal([]byte(item.Arguments), &args) != nil || args == nil || len(args) != 0 {
		return false
	}
	f.kind, f.item, f.clockCall = factDeviceClock, item.ID, item.CallID
	return true
}

type deviceClockReply struct {
	callID string
	output object
}

func (s *voiceService) dispatchDeviceClock(g *generation, f providerFact) {
	if g.clock.publication == nil || g.clockUsed || g.terminal {
		return
	}
	if g.part.item != "" {
		s.lose()
		return
	}
	g.clockUsed = true
	// This provider response is already complete. If the capture retires
	// while waiting for its clock, the next response is still cancellable.
	g.response = ""
	g.createDispatch = &providerDispatch{}
	answer := func(result string, output object) {
		p := g.origin
		_, attached := s.peers[p]
		if !attached || s.operation == nil || s.generation != g || g.retired || s.current != p || p.epoch != g.epoch {
			return
		}
		response := object{"result": result}
		if result == "executed" {
			response["local_time"] = output["local_time"]
		}
		s.operation.writes <- providerAction{
			providerActionID: providerActionID{kind: providerCreate, turn: g.token},
			dispatch:         g.createDispatch,
			clockResult:      &deviceClockReply{f.clockCall, response},
		}
	}
	if !s.invokeCapability(g.clock, s.shared.id, s.state.id, object{}, answer) {
		answer("unavailable", nil)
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

func (p *realtimeProvider) writeDeviceClockReply(ctx context.Context, reply *deviceClockReply) error {
	output, err := json.Marshal(reply.output)
	if err != nil {
		return err
	}
	message := object{"type": "conversation.item.create", "item": object{
		"type": "function_call_output", "call_id": reply.callID, "output": string(output),
	}}
	wire, err := json.Marshal(message)
	if err != nil {
		return err
	}
	return p.conn.Write(ctx, websocket.MessageText, wire)
}
