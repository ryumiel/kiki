package voice

import (
	"context"
	"slices"
	"strconv"

	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

func (t *dcsTurn) providerRoute() realtimeTurnRoute {
	if t == nil {
		return nil
	}
	return t
}

func (t *dcsTurn) turnContext() context.Context {
	return t.ctx
}

func (t *dcsTurn) interactionContext(first, followup, readFollowup bool) *interaction.TurnContext {
	if t.base != nil {
		definition := t.base.definition
		if !first || followup {
			definition.Tools, definition.LocalProposals = []object{}, nil
		} else if t.catalog != nil {
			definition.Tools = slices.Concat(definition.Tools, t.catalog.tools)
		}
		return &interaction.TurnContext{
			Registered: true, Definition: definition, First: first && !followup,
			AllowApplicationOffers: t.base.general,
			AllowEnd:               t.base.general && t.base.primitives[endConversationToolName] == "",
			AllowProgram:           t.base.general && t.base.primitives[savedProgramToolName] == "",
		}
	}
	tools := t.availableTools(followup, readFollowup)
	if t.catalog != nil && t.catalog.registered {
		instructions := t.catalog.instructions
		return &interaction.TurnContext{
			Registered: true, AllowApplicationOffers: true,
			Definition: interaction.Definition{Revision: t.catalog.definitionRevision, Instructions: instructions, Tools: tools},
			First:      first, AllowProgram: true,
			SuppressLocalConditions: t.catalog.moduleOwnsConditions, SuppressLocalNotes: t.catalog.moduleOwnsNotes,
		}
	}
	return &interaction.TurnContext{
		Definition: interaction.Definition{Instructions: t.instructions(), Tools: tools},
		First:      first, AllowEnd: t.catalog != nil && t.catalog.generalActivity,
		AllowConditions: t.offersConditionAlerts(), AllowProgram: t.relayTools != nil,
	}
}

func (t *dcsTurn) contextUpdate(previous uint64) (uint64, string) {
	if t.catalog != nil && t.catalog.registered {
		if t.missionVersion <= previous {
			return previous, ""
		}
		return t.missionVersion, "Activity context transitions (data): " + strconv.FormatUint(t.missionVersion-previous, 10)
	}
	if t.core == nil {
		if t.missionVersion <= previous || t.integration.ContextTransition == nil {
			return previous, ""
		}
		return t.missionVersion, t.integration.ContextTransition(t.missionVersion - previous)
	}
	return t.core.ContextUpdate(t.missionVersion, previous)
}

func (t *dcsTurn) sessionInstructions() (string, bool) {
	if t.base != nil {
		return t.base.definition.Instructions, true
	}
	if t.catalog != nil {
		return "", false
	}
	return t.instructions(), true
}

func (t *dcsTurn) prepareWrite() error {
	current, err := t.verifyBinding()
	if err != nil {
		return dcsWriterContextChange{current: current}
	}
	// Verification can revoke release-time authority. A later observation
	// with the same binding cannot replace it.
	if current == nil {
		t.withdrawBaseline()
	}
	return nil
}

func (t *dcsTurn) resultScope(call dcsToolCall) turnResultScope {
	if t.route == nil && (call.publicationTool == nil || call.publicationTool.device != nil) {
		return unscopedResult
	}
	if call.readOnly() || t.isTurnLocalRead(&call) {
		return scopedReadResult
	}
	return scopedActionResult
}

func (t *dcsTurn) canContinue(result object, sequence uint8) bool {
	if allowed := t.integration.ContinueRead; allowed != nil {
		return allowed(result["reason"], sequence, maxOwnedReadProposals)
	}
	return result["reason"] != "read_budget_exceeded" && sequence < maxOwnedReadProposals
}

func (t *dcsTurn) prepareResult(call dcsToolCall, result object) (object, error) {
	result = t.currentResult(call, result)
	switch result["reason"] {
	case "context_changed":
		return nil, dcsWriterContextChange{}
	case "observation_withdrawn":
		return nil, dcsWriterContextChange{withdrawn: true}
	}
	return result, nil
}

func (t *dcsTurn) claimResult() bool {
	return t.resultDispatch.start()
}

func (t *dcsTurn) discardResultHistory(call dcsToolCall) bool {
	return call.readOnly() || t.isTurnLocalRead(&call) || call.publicationTool == nil && !t.dispatch.started() && t.ctx.Err() != nil
}

func (t *dcsTurn) bindCall(call *dcsToolCall) bool {
	if t.base != nil {
		return t.base.general && t.catalog != nil && t.base.author.active() && t.baseSpeakerActive() && t.catalog.bind(call)
	}
	if t.catalog != nil {
		return t.catalog.bind(call)
	}
	return t.deferDirectBind || t.bindCoreDescriptor(call)
}

func (t *dcsTurn) classifyCall(call *dcsToolCall) {
	t.bindCoreDescriptor(call)
}

func (t *dcsTurn) isTurnLocalRead(call *dcsToolCall) bool {
	return call.publicationTool != nil && (call.readOnly() || call.publicationTool.readContinuation)
}

func (t *dcsTurn) allowsFollowupRead(call *dcsToolCall) bool {
	if t == nil {
		return false
	}
	if t.catalog != nil {
		entry := t.catalog.byName[call.Name]
		return entry != nil && entry == call.publicationTool && entry.device == nil &&
			(call.readOnly() || entry.readContinuation)
	}
	return call.readOnly() && t.route != nil && t.core.AllowsFollowupRead()
}

func (t *dcsTurn) availableTools(followup, readFollowup bool) []object {
	if t.relayTools != nil {
		if followup {
			if !readFollowup || t.catalog == nil {
				return []object{}
			}
			reads := []object{}
			for _, tool := range t.relayTools {
				name, _ := tool["name"].(string)
				entry := t.catalog.byName[name]
				if entry != nil && entry.device == nil && (entry.descriptor["readOnly"] == true || entry.readContinuation) {
					reads = append(reads, tool)
				}
			}
			return reads
		}
		return t.relayTools
	}
	return t.core.Tools(followup, readFollowup, t.writePermit(nil))
}
