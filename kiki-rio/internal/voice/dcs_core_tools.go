package voice

import (
	"context"

	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
)

type ownedCoreCatalog = coremodule.Catalog

func (t *dcsTurn) loadCoreCatalog(ctx context.Context, baseline coreContext) error {
	catalog, err := coremodule.LoadCatalog(ctx, t.route.readJSON, coremodule.Binding(baseline.Binding))
	if err != nil {
		return err
	}
	t.coreTools.Store(catalog)
	return nil
}

func (t *dcsTurn) bindCoreDescriptor(call *dcsToolCall) bool {
	catalog := t.coreTools.Load()
	if catalog == nil {
		return true
	}
	call.coreDescriptor = catalog.Descriptor(call.Name)
	return call.coreDescriptor != nil
}

func (t *dcsTurn) actionLifetime() context.Context {
	if t.attachment != nil {
		return t.attachment.ctx
	}
	return t.manualAuthority
}

func (t *dcsTurn) actionAuthorityRevoked() bool {
	lifetime := t.actionLifetime()
	return lifetime != nil && lifetime.Err() != nil
}

func (t *dcsTurn) coreCatalogTools(readOnly bool) []object {
	catalog := t.coreTools.Load()
	if catalog == nil {
		return []object{}
	}
	authority := t.actionLifetime()
	allowActions := t.actions && authority != nil && authority.Err() == nil
	return catalog.AvailableTools(readOnly || !allowActions)
}

func (t *dcsTurn) callCoreTool(ctx, settlement context.Context, call dcsToolCall, args object, baseline coreContext, pending **dcsObservation) object {
	catalog := t.coreTools.Load()
	definition := catalog.Descriptor(call.Name)
	if definition == nil || definition["readOnly"] != call.readOnly() {
		return dcsOutcome("rejected", "unsupported_tool")
	}
	authority := t.actionLifetime()
	if !call.readOnly() && (!t.actions || authority == nil) {
		return dcsOutcome("rejected", "client_action_unavailable")
	}
	var trace string
	if !call.readOnly() {
		var err error
		trace, err = coreTrace()
		if err != nil {
			return dcsOutcome("rejected", "request_not_sent")
		}
		if authority.Err() != nil || ctx.Err() != nil || !t.dispatch.start() {
			return dcsOutcome("rejected", "request_not_sent")
		}
		if t.attachment == nil {
			// The manual grant is a child of the service context. It outlives
			// turn retirement but is synchronously revoked on peer disconnect.
			settlement = authority
		} else {
			var cancel context.CancelFunc
			settlement = context.WithValue(settlement, coreAttachmentContextKey{}, t.attachment)
			settlement, cancel = context.WithCancel(settlement)
			defer cancel()
			stop := context.AfterFunc(authority, cancel)
			defer stop()
		}
		deadline, hasDeadline := ctx.Deadline()
		if hasDeadline {
			var stopDeadline context.CancelFunc
			ctx, stopDeadline = context.WithDeadline(settlement, deadline)
			defer stopDeadline()
		} else {
			ctx = settlement
		}
	}
	request := object{
		"name": call.Name, "arguments": args, "binding": catalog.Binding,
	}
	if trace != "" {
		request["trace_id"] = trace
	}
	if call.readOnly() {
		request["include_observation"] = true
	}
	var result object
	err := t.route.readJSON(ctx, "/v1/tools/call", request, 128<<10, &result)
	rejected := func(reason string) object {
		result := dcsOutcome("rejected", reason)
		if trace != "" {
			result["trace_id"] = trace
		}
		return result
	}
	if reason := coremodule.Rejection(err); reason != "" {
		return rejected(reason)
	}
	if err != nil {
		if !call.readOnly() {
			return object{"outcome": "unknown", "reason": "core_response_unconfirmed", "trace_id": trace}
		}
		return dcsOutcome("unavailable", "core_query_unavailable")
	}
	if !call.readOnly() {
		executed, valid := result["executed"].(bool)
		outcome, _ := result["outcome"].(string)
		if result["trace_id"] != trace || !valid ||
			(outcome != "blocked" && outcome != "queued" && outcome != "executed") ||
			(outcome == "blocked" && executed) || (outcome != "blocked" && !executed) {
			return object{"outcome": "unknown", "reason": "core_response_unconfirmed", "trace_id": trace}
		}
	}

	if call.readOnly() {
		proof, proofOK := decodeObservationProof(result["observation"])
		data, dataOK := result["data"].(map[string]any)
		if !proofOK || !dataOK {
			return dcsOutcome("unavailable", "core_observation_unavailable")
		}
		if !proof.Binding.matches(baseline.Binding) {
			return dcsOutcome("unavailable", "context_changed")
		}
		*pending = &dcsObservation{proof: proof}
		return object(data)
	}
	return result
}
