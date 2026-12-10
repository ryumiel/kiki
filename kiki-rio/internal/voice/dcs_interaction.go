package voice

import (
	"context"

	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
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

func (t *dcsTurn) interactionContext(first, followup, readFollowup bool) *kikiapp.TurnContext {
	return &kikiapp.TurnContext{
		Instructions: t.instructions(), Tools: t.availableTools(followup, readFollowup),
		First: first, AllowEnd: t.catalog != nil && t.catalog.generalActivity,
		AllowConditions: t.offersConditionAlerts(), AllowProgram: t.relayTools != nil,
	}
}

func (t *dcsTurn) contextUpdate(previous uint64) (uint64, string) {
	if t.missionVersion <= previous {
		return previous, ""
	}
	return t.missionVersion, kikiapp.MissionTransition(t.missionVersion - previous)
}

func (t *dcsTurn) sessionInstructions() (string, bool) {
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
		t.baseline.Store(nil)
	}
	return nil
}

func (t *dcsTurn) resultScope(call dcsToolCall) turnResultScope {
	if t.route == nil && (call.publicationTool == nil || call.publicationTool.device != nil) {
		return unscopedResult
	}
	if call.readOnly() {
		return scopedReadResult
	}
	return scopedActionResult
}

func (t *dcsTurn) canContinue(result object, sequence uint8) bool {
	return kikiapp.AllowReadContinuation(result["reason"], sequence, maxOwnedReadProposals)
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
	return call.readOnly() || call.publicationTool == nil && !t.dispatch.started() && t.ctx.Err() != nil
}

func (t *dcsTurn) bindCall(call *dcsToolCall, includeDirectCatalog bool) bool {
	if t.catalog != nil || !includeDirectCatalog {
		return t.catalog.bind(call)
	}
	return t.bindCoreDescriptor(call)
}

func (t *dcsTurn) classifyCall(call *dcsToolCall) {
	t.bindCoreDescriptor(call)
}

func (t *dcsTurn) isTurnLocalRead(call *dcsToolCall) bool {
	return call.publicationTool != nil && call.readOnly()
}

func (t *dcsTurn) allowsFollowupRead(call *dcsToolCall) bool {
	if t == nil || !call.readOnly() {
		return false
	}
	if t.catalog != nil {
		entry := t.catalog.byName[call.Name]
		return entry != nil && entry == call.publicationTool && entry.device == nil
	}
	return t.route != nil && t.coreTools.Load() != nil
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
				if entry != nil && entry.device == nil && entry.descriptor["readOnly"] == true {
					reads = append(reads, tool)
				}
			}
			return reads
		}
		return t.relayTools
	}
	if t.baseline.Load() == nil {
		return []object{}
	}
	if followup {
		if readFollowup && t.canOfferMoreReads() {
			if t.coreTools.Load() != nil {
				return t.coreCatalogTools(true)
			}
			return []object{}
		}
		return []object{}
	}
	return t.coreCatalogTools(false)
}
