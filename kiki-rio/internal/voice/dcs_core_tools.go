package voice

import (
	"context"

	"github.com/ryumiel/kiki/kiki-rio/internal/corewire"
)

type observationProof = corewire.Proof
type dcsObservation = corewire.Observation

func decodeObservationProof(value any) (observationProof, bool) {
	return corewire.DecodeProof(value)
}

func (t *dcsTurn) bindCoreDescriptor(call *dcsToolCall) bool {
	if t.core == nil {
		return true
	}
	descriptor, allowed := t.core.Bind(call.Name)
	if descriptor != nil {
		call.coreDescriptor = descriptor
	}
	return allowed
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

func (t *dcsTurn) writePermit(settlement context.Context) corewire.WritePermit {
	permit := corewire.WritePermit{Granted: t.actions, Authority: t.actionLifetime(), Claim: t.dispatch.start}
	if t.attachment != nil {
		permit.Settlement = func() (context.Context, context.CancelFunc) {
			ctx := context.WithValue(settlement, coreAttachmentContextKey{}, t.attachment)
			ctx, cancel := context.WithCancel(ctx)
			stop := context.AfterFunc(t.attachment.ctx, cancel)
			return ctx, func() {
				stop()
				cancel()
			}
		}
	}
	return permit
}

func (t *dcsTurn) handle(settlement context.Context, call dcsToolCall) object {
	t.bindCoreDescriptor(&call)
	var reader corewire.Reader
	if t.route != nil {
		reader = t.route.readJSON
	}
	return t.core.Invoke(t.ctx, reader, providerIOTimeout, t.writePermit(settlement), call.invocation())
}

func (t *dcsTurn) currentResult(call dcsToolCall, result object) object {
	if t.route == nil {
		return result
	}
	t.bindCoreDescriptor(&call)
	return t.core.CurrentResult(t.ctx, t.route.readJSON, call.invocation(), result)
}

func (t *dcsTurn) hasOwnedRead(call dcsToolCall) bool {
	if t.core == nil {
		return false
	}
	t.bindCoreDescriptor(&call)
	return t.core.HasRead(call.invocation())
}

func (c dcsToolCall) invocation() corewire.Invocation {
	return corewire.Invocation{Name: c.Name, ID: c.CallID, Arguments: c.Arguments, ReadOnly: c.readOnly()}
}

func (c dcsToolCall) reservesOutcome(t *dcsTurn) bool {
	if c.publicationTool != nil {
		return !c.readOnly() && !c.publicationTool.readContinuation
	}
	return t != nil && t.core != nil && t.core.RetainsOutcome(c.Name)
}
