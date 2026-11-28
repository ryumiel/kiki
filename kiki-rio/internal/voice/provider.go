package voice

import (
	"bytes"
	"context"
	"errors"
	"sync/atomic"
	"time"
)

type assistantPart struct {
	item  string
	index int
}

type providerFact struct {
	kind     providerFactKind
	token    uint64
	response string
	part     assistantPart
	pcm      []byte
	action   providerActionID
	item     string
	text     string
}

type providerFactKind uint8

const (
	factCreated providerFactKind = iota + 1
	factPCM
	factPartDone
	factTerminal
	factInvalid
	factCommitted
	factCleared
	factInputError
	factPilotFinal
)

type voiceProvider interface {
	run(context.Context, func(providerFact) bool) error
	close()
}

type providerActionKind uint8

const (
	providerAppend providerActionKind = iota + 1
	providerCommit
	providerClear
	providerCreate
)

type providerActionID struct {
	kind        providerActionKind
	turn        uint64
	appendIndex int
}

type providerAction struct {
	providerActionID
	pcm      []byte
	dispatch *providerDispatch
	cutoff   inputCutoff
}

type inputCutoff struct {
	at  time.Time
	now func() time.Time
}

func (c inputCutoff) expired() bool {
	return !c.at.IsZero() && !c.now().Before(c.at)
}

type providerDispatch struct {
	state atomic.Uint32
}

const (
	dispatchStarted  = 1
	dispatchCanceled = 2
)

// Starting a write and retiring its eligibility have one arbitration point.
// Beyond that point the command may have reached the provider.
func (d *providerDispatch) start() bool {
	return d.state.CompareAndSwap(0, dispatchStarted)
}

func (d *providerDispatch) cancel() bool {
	return d.state.CompareAndSwap(0, dispatchCanceled) || d.state.Load() == dispatchCanceled
}

func (d *providerDispatch) started() bool {
	return d != nil && d.state.Load() == dispatchStarted
}

type streamingProvider interface {
	voiceProvider
	writeAction(context.Context, providerAction) error
}

type responderProvider struct {
	respond Responder
	// Older Responder implementations may reuse their returned PCM. Both
	// cancellation and Start can occur while a previous invocation unwinds.
	slot chan struct{}
}

func (*responderProvider) run(ctx context.Context, _ func(providerFact) bool) error {
	<-ctx.Done()
	return ctx.Err()
}

func (p *responderProvider) create(ctx context.Context, token uint64, input []byte, emit func(providerFact) bool) error {
	select {
	case p.slot <- struct{}{}:
	case <-ctx.Done():
		return ctx.Err()
	}
	if ctx.Err() != nil {
		<-p.slot
		return ctx.Err()
	}
	pcm, err := p.respond(ctx, input)
	if err == nil {
		pcm = bytes.Clone(pcm)
	}
	<-p.slot
	if err != nil {
		return errors.New("provider response failed")
	}
	if len(pcm) == 0 || len(pcm)%2 != 0 || len(pcm)/2 > maxID {
		return errors.New("invalid provider PCM")
	}
	if ctx.Err() != nil {
		return ctx.Err()
	}
	part := assistantPart{item: "deterministic"}
	for _, f := range []providerFact{
		{kind: factCreated, token: token, response: "deterministic"},
		{kind: factPCM, token: token, response: "deterministic", part: part, pcm: pcm},
		{kind: factPartDone, token: token, response: "deterministic", part: part},
		{kind: factTerminal, token: token, response: "deterministic", part: part},
	} {
		if !emit(f) {
			return ctx.Err()
		}
	}
	return nil
}

func (*responderProvider) close() {}
