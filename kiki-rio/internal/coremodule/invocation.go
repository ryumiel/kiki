package coremodule

import (
	"context"
	"crypto/rand"
	"fmt"

	"github.com/ryumiel/kiki/kiki-rio/internal/corewire"
)

func coreTrace() (string, error) {
	var id [16]byte
	if _, err := rand.Read(id[:]); err != nil {
		return "", err
	}
	id[6] = id[6]&0x0f | 0x40
	id[8] = id[8]&0x3f | 0x80
	return fmt.Sprintf("%x-%x-%x-%x-%x", id[:4], id[4:6], id[6:8], id[8:10], id[10:]), nil
}

func (t *Turn) Call(ctx context.Context, read Reader, permit WritePermit, call Invocation, args object, baseline Snapshot, pending **Observation) object {
	catalog := t.Catalog.Load()
	definition := catalog.Descriptor(call.Name)
	if definition == nil || definition["readOnly"] != call.ReadOnly {
		return outcome("rejected", "unsupported_tool")
	}
	authority := permit.Authority
	if !call.ReadOnly && (!permit.Granted || authority == nil) {
		return outcome("rejected", "client_action_unavailable")
	}
	var trace string
	if !call.ReadOnly {
		var err error
		trace, err = coreTrace()
		if err != nil {
			return outcome("rejected", "request_not_sent")
		}
		if authority.Err() != nil || ctx.Err() != nil || permit.Claim == nil || !permit.Claim() {
			return outcome("rejected", "request_not_sent")
		}
		settlement := authority
		if permit.Settlement != nil {
			var stop context.CancelFunc
			settlement, stop = permit.Settlement()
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
	if call.ReadOnly {
		request["include_observation"] = true
	}
	var result object
	err := read(ctx, "/v1/tools/call", request, 128<<10, &result)
	rejected := func(reason string) object {
		result := outcome("rejected", reason)
		if trace != "" {
			result["trace_id"] = trace
		}
		return result
	}
	if reason := Rejection(err); reason != "" {
		return rejected(reason)
	}
	if err != nil {
		if !call.ReadOnly {
			return object{"outcome": "unknown", "reason": "core_response_unconfirmed", "trace_id": trace}
		}
		return outcome("unavailable", "core_query_unavailable")
	}
	if !call.ReadOnly {
		executed, valid := result["executed"].(bool)
		outcome, _ := result["outcome"].(string)
		if result["trace_id"] != trace || !valid ||
			(outcome != "blocked" && outcome != "queued" && outcome != "executed") ||
			(outcome == "blocked" && executed) || (outcome != "blocked" && !executed) {
			return object{"outcome": "unknown", "reason": "core_response_unconfirmed", "trace_id": trace}
		}
	}

	if call.ReadOnly {
		proof, proofOK := corewire.DecodeProof(result["observation"])
		data, dataOK := result["data"].(map[string]any)
		if !proofOK || !dataOK {
			return outcome("unavailable", "core_observation_unavailable")
		}
		if !proof.Binding.Matches(baseline.Binding) {
			return outcome("unavailable", "context_changed")
		}
		if !corewire.ValidQueryResult(definition, data) {
			return outcome("unavailable", "core_observation_unavailable")
		}
		*pending = &Observation{Proof: proof}
		return object(data)
	}
	return result
}
