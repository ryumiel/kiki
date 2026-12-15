package voice

import (
	"context"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/corewire"
)

type observationProof = corewire.Proof
type dcsObservation = corewire.Observation

func decodeObservationProof(value any) (observationProof, bool) {
	return corewire.DecodeProof(value)
}

func (t *dcsTurn) bindCoreDescriptor(call *calls.Call) bool {
	if t.core == nil {
		return true
	}
	_, allowed := t.core.Bind(call.Name)
	return allowed
}

// The immutable turn catalog owns the alias and original publication.
// Model arguments cannot select a descriptor or grant read access.
func (t *dcsTurn) published(name string) *publishedTool {
	if t == nil || t.catalog == nil {
		return nil
	}
	return t.catalog.byName[name]
}

func (t *dcsTurn) readOnly(name string) bool {
	if entry := t.published(name); entry != nil {
		return entry.descriptor["readOnly"] == true
	}
	if t == nil || t.core == nil || t.catalog != nil {
		return false
	}
	descriptor, allowed := t.core.Bind(name)
	return allowed && descriptor["readOnly"] == true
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

func (t *dcsTurn) handle(settlement context.Context, call calls.Call) object {
	var reader corewire.Reader
	if t.route != nil {
		reader = t.route.readJSON
	}
	return t.core.Invoke(t.ctx, reader, providerIOTimeout, t.writePermit(settlement), t.invocation(call))
}

func (t *dcsTurn) currentResult(call calls.Call, result object) object {
	if t.route == nil {
		return result
	}
	return t.core.CurrentResult(t.ctx, t.route.readJSON, t.invocation(call), result)
}

func (t *dcsTurn) hasOwnedRead(call calls.Call) bool {
	if t.core == nil {
		return false
	}
	return t.core.HasRead(t.invocation(call))
}

func (t *dcsTurn) invocation(c calls.Call) corewire.Invocation {
	return corewire.Invocation{Name: c.Name, ID: c.Native().Call, Arguments: c.Arguments, ReadOnly: t.readOnly(c.Name)}
}

func (t *dcsTurn) reservesOutcome(c *calls.Call) bool {
	if entry := t.published(c.Name); entry != nil {
		return !t.readOnly(c.Name) && !entry.readContinuation
	}
	return t != nil && t.core != nil && t.core.RetainsOutcome(c.Name)
}
