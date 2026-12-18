package runloop

import (
	"context"
	"errors"
	"sync"
)

// Handler supplies one event at a time. Next must unblock on cancellation.
// Once accepted, a step runs to completion, even if cancellation races it.
// A nil event terminates the session. Device departures are ordinary steps.
type Handler interface {
	Start(context.Context) *sync.WaitGroup
	Next() (event any, err error)
	Dispatch(event any)
	Stop()
	CloseError() error
}

// Run serializes all transitions on the caller. Stop releases blocking I/O
// before the join, so no worker can report an error after CloseError.
func Run(parent context.Context, h Handler) (result error) {
	ctx, cancel := context.WithCancel(parent)
	defer cancel()
	workers := h.Start(ctx)
	defer func() {
		cancel()
		h.Stop()
		workers.Wait()
		if err := h.CloseError(); err != nil {
			result = errors.Join(result, err)
		}
	}()
	for ctx.Err() == nil {
		event, err := h.Next()
		if event == nil || err != nil {
			return err
		}
		h.Dispatch(event)
	}
	return nil
}
