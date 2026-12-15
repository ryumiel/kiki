package voice

import (
	"context"
	"encoding/json"
	"slices"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

func (p *realtimeProvider) configureGrokTurn(ctx context.Context, eventID string, definition interaction.Definition) error {
	return writeJSONMessage(ctx, p.conn, object{
		"type": "session.update", "event_id": eventID,
		"session": object{"instructions": definition.Instructions, "tools": definition.Tools},
	})
}

// Grok sends complete arguments on a separate event. Keep them provisional
// until the corresponding response has completed.
type grokFunctionArguments struct {
	ItemID    string `json:"item_id"`
	Name      string `json:"name"`
	CallID    string `json:"call_id"`
	Arguments string `json:"arguments"`
}

func (a grokFunctionArguments) toolCall() calls.Call {
	return calls.Call{ItemID: a.ItemID, Name: a.Name, CallID: a.CallID, Arguments: a.Arguments}
}

// Bound unconfirmed argument storage independently of the operation history.
const maxProvisionalGrokItems = 8

type grokToolEvents struct {
	provisional []grokFunctionArguments
	scoped      *grokFunctionArguments
}

func (g *grokToolEvents) observeArguments(raw []byte, scoped bool, registry *calls.Registry, items map[string]realtimeDCSItemOwner, response string, feedbackOffered bool) error {
	var event grokFunctionArguments
	if json.Unmarshal(raw, &event) != nil || !validRealtimeID(event.CallID) ||
		!validRealtimeID(event.Name) || (len(event.Arguments) > 2048 && !(feedbackOffered && event.Name == reportProblemName)) ||
		(event.ItemID != "" && !validRealtimeID(event.ItemID)) {
		return errRealtime
	}
	if scoped {
		if g.scoped != nil && *g.scoped != event {
			return errRealtime
		}
		g.scoped = &event
		return nil
	}
	// Cancelled responses can own items without registering a call.
	if event.ItemID == "" {
		if registry.Seen(event.CallID) {
			return nil
		}
	} else if owner, known := items[event.ItemID]; known && owner.response != response {
		return nil
	}
	// Unscoped packets may arrive after cancellation, in either order.
	for _, prior := range g.provisional {
		if prior.ItemID == event.ItemID && (event.ItemID != "" || prior.CallID == event.CallID) {
			if prior != event {
				return errRealtime
			}
			return nil
		}
	}
	if len(g.provisional) >= maxProvisionalGrokItems {
		return errRealtime
	}
	g.provisional = append(g.provisional, event)
	return nil
}

// Prefer an explicit response or item association. A bare call ID cannot
// disambiguate a different item that used the same ID.
func (g *grokToolEvents) confirmedArguments(itemID, callID string) (*grokFunctionArguments, error) {
	pending := g.scoped
	var bare *grokFunctionArguments
	otherItem := false
	for i := range g.provisional {
		candidate := &g.provisional[i]
		switch {
		case candidate.ItemID == "":
			if candidate.CallID == callID {
				bare = candidate
			}
		case candidate.ItemID == itemID:
			if pending != nil {
				confirmed := *pending
				if confirmed.ItemID == "" {
					confirmed.ItemID = itemID
				}
				if confirmed != *candidate {
					return nil, errRealtime
				}
			}
			pending = candidate
		case candidate.CallID == callID:
			otherItem = true
		}
	}
	if pending == nil && !otherItem {
		pending = bare
	}
	return pending, nil
}

// Grok can omit output from response.done. A function call still needs a
// provider item ID so cancellation and history cleanup can target it.
func (g *grokToolEvents) terminalCall(raw []byte, media *realtimeEnvelope) (*calls.Call, error) {
	defer func() { *g = grokToolEvents{} }()
	var event struct {
		Response struct {
			Output []struct {
				Type   string `json:"type"`
				Status string `json:"status"`
				calls.Call
			} `json:"output"`
		} `json:"response"`
	}
	if json.Unmarshal(raw, &event) != nil {
		return nil, errRealtime
	}
	var call *calls.Call
	var functionIndex int
	for i, item := range event.Response.Output {
		if item.Type != "function_call" {
			continue
		}
		if call != nil || (media.Response.Status == "completed" && item.Status != "" && item.Status != "completed") {
			return nil, errRealtime
		}
		call = &item.Call
		functionIndex = i
	}
	if call != nil {
		media.Response.Output = slices.Delete(media.Response.Output, functionIndex, functionIndex+1)
	}
	if media.Response.Status == "cancelled" {
		if call == nil && g.scoped != nil && g.scoped.ItemID != "" {
			cancelled := g.scoped.toolCall()
			call = &cancelled
		}
		return call, nil
	}
	if call == nil {
		if g.scoped == nil {
			return nil, nil
		}
		if event.Response.Output != nil || g.scoped.ItemID == "" {
			return nil, errRealtime
		}
		scoped := g.scoped.toolCall()
		call = &scoped
	}
	pending, err := g.confirmedArguments(call.ItemID, call.CallID)
	if err != nil || pending == nil {
		return nil, errRealtime
	}
	if !validRealtimeID(call.ItemID) || call.CallID != pending.CallID ||
		(pending.ItemID != "" && call.ItemID != pending.ItemID) ||
		(call.Name != "" && call.Name != pending.Name) ||
		(call.Arguments != "" && call.Arguments != pending.Arguments) {
		return nil, errRealtime
	}
	call.Name, call.Arguments = pending.Name, pending.Arguments
	return call, nil
}

func (g *grokResponse) finishDCS(raw []byte, owners map[string]string, pilotItems map[string]struct{}, f *providerFact) error {
	var media realtimeEnvelope
	if json.Unmarshal(raw, &media) != nil {
		return errRealtime
	}
	call, err := g.tools.terminalCall(raw, &media)
	if err != nil {
		return err
	}
	f.tool = call
	if err := g.finishMedia(media, owners, pilotItems, f); err != nil {
		return err
	}
	if g.item != "" {
		f.terminalIDs = append(f.terminalIDs, g.item)
	}
	if call != nil {
		f.terminalIDs = append(f.terminalIDs, call.ItemID)
		if !f.cancelled {
			if g.item != "" && f.part.item == "" {
				return errRealtime
			}
			f.kind = factScopedTool
		}
	}
	return nil
}

func rememberGrokDCSTerminal(items map[string]realtimeDCSItemOwner, inputs map[string]struct{}, fact *providerFact) bool {
	for i, id := range fact.terminalIDs {
		if slices.Contains(fact.terminalIDs[:i], id) {
			return false
		}
		kind := "message"
		if fact.tool != nil && id == fact.tool.ItemID {
			kind = "function_call"
		}
		if !rememberRealtimeDCSItem(items, inputs, id, fact.response, kind) {
			return false
		}
	}
	for id, owner := range items {
		if owner.response != fact.response || slices.Contains(fact.terminalIDs, id) {
			continue
		}
		if !fact.cancelled {
			return false
		}
		fact.terminalIDs = append(fact.terminalIDs, id)
	}
	return true
}
