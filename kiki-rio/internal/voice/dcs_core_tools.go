package voice

import (
	"context"
	"errors"
	"net/http"
	"time"
)

// The binding is returned verbatim to Core. No value supplied by a provider
// participates in the selection of the current mission or player.
type ownedCoreCatalog struct {
	Binding object   `json:"binding"`
	Tools   []object `json:"tools"`
}

func (t *dcsTurn) loadCoreCatalog(ctx context.Context, baseline coreContext) error {
	var catalog ownedCoreCatalog
	for attempt := 0; ; attempt++ {
		err := t.route.readJSON(ctx, "/v1/tools", nil, 128<<10, &catalog)
		if err == nil {
			break
		}
		if !errors.Is(err, coreHTTPStatus(http.StatusServiceUnavailable)) || attempt == 2 {
			return err
		}
		select {
		case <-ctx.Done():
			return ctx.Err()
		case <-time.After(10 * time.Millisecond):
		}
	}
	mission, ok := catalog.Binding["mission"].(map[string]any)
	if !ok || catalog.Binding["instance"] != baseline.Binding.Instance ||
		baseline.Binding.Mission == nil || mission["mission"] != *baseline.Binding.Mission ||
		mission["generation"] != float64(baseline.Binding.Sequence) ||
		mission["player_revision"] != float64(baseline.Binding.Revision) {
		return errors.New("Core tool catalog binding changed")
	}
	names := make(map[string]bool, len(catalog.Tools))
	for _, entry := range catalog.Tools {
		name, valid := entry["id"].(string)
		_, readOnly := entry["readOnly"].(bool)
		tool, hasTool := entry["tool"].(map[string]any)
		if !valid || name == "" || !readOnly || !hasTool || tool["name"] != name || names[name] {
			return errors.New("invalid Core tool catalog")
		}
		names[name] = true
	}
	t.coreTools.Store(&catalog)
	return nil
}

func (t *dcsTurn) bindCoreDescriptor(call *dcsToolCall) bool {
	catalog := t.coreTools.Load()
	if catalog == nil {
		return true
	}
	for _, entry := range catalog.Tools {
		if entry["id"] == call.Name {
			call.coreDescriptor = entry
			return true
		}
	}
	return false
}

// actionLifetime belongs to the peer that proved authority for this turn.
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
	tools := []object{}
	if catalog == nil {
		return tools
	}
	authority := t.actionLifetime()
	allowActions := t.actions && authority != nil && authority.Err() == nil
	for _, entry := range catalog.Tools {
		isRead := entry["readOnly"] == true
		if (readOnly || !allowActions) && !isRead {
			continue
		}
		tool, _ := entry["tool"].(map[string]any)
		tools = append(tools, object(tool))
	}
	return tools
}

func (t *dcsTurn) callCoreTool(ctx, settlement context.Context, call dcsToolCall, args object, baseline coreContext, pending **dcsObservation) object {
	catalog := t.coreTools.Load()
	var definition object
	for _, entry := range catalog.Tools {
		if entry["id"] == call.Name {
			definition = entry
			break
		}
	}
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
	if errors.Is(err, coreHTTPStatus(http.StatusConflict)) {
		var response coreHTTPError
		if errors.As(err, &response) && response.code == "TOOL_REJECTED" {
			return rejected("tool_rejected")
		}
		return rejected("context_changed")
	}
	if errors.Is(err, coreHTTPStatus(http.StatusBadRequest)) {
		return rejected("invalid_arguments")
	}
	if errors.Is(err, coreHTTPStatus(http.StatusUnauthorized)) ||
		errors.Is(err, coreHTTPStatus(http.StatusForbidden)) ||
		errors.Is(err, coreHTTPStatus(http.StatusNotFound)) {
		return rejected("core_authority_unavailable")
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
