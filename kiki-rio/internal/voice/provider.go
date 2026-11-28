package voice

import (
	"bytes"
	"context"
	"errors"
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
}

type providerFactKind uint8

const (
	factCreated providerFactKind = iota + 1
	factPCM
	factPartDone
	factTerminal
	factInvalid
)

type voiceProvider interface {
	run(context.Context, func(providerFact) bool) error
	create(context.Context, uint64, []byte, func(providerFact) bool) error
	close()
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
