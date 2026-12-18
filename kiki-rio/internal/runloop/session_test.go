package runloop

import (
	"context"
	"errors"
	"sync"
	"testing"
)

type scriptedSession struct {
	ctx                     context.Context
	workers                 sync.WaitGroup
	release                 chan struct{}
	started, steps, stopped int
	joined                  bool
	failure, closeErr       error
}

func (s *scriptedSession) Start(ctx context.Context) *sync.WaitGroup {
	s.ctx = ctx
	s.started++
	s.workers.Go(func() { <-s.release; s.joined = true })
	return &s.workers
}

func (s *scriptedSession) Next() (any, error) {
	if s.steps == 2 {
		return nil, s.failure
	}
	return s.steps, nil
}

func (s *scriptedSession) Dispatch(event any) { s.steps = event.(int) + 1 }

func (s *scriptedSession) Stop() {
	s.stopped++
	close(s.release)
}

func (s *scriptedSession) CloseError() error {
	if !s.joined || s.ctx.Err() == nil {
		return errors.New("unsettled session")
	}
	return s.closeErr
}

func TestRunJoinsWorkersAndPreservesBothFailures(t *testing.T) {
	s := &scriptedSession{release: make(chan struct{}), failure: errors.New("input"), closeErr: errors.New("close")}
	err := Run(t.Context(), s)
	if s.started != 1 || s.steps != 2 || s.stopped != 1 || !errors.Is(err, s.failure) || !errors.Is(err, s.closeErr) {
		t.Fatalf("starts=%d steps=%d stops=%d error=%v", s.started, s.steps, s.stopped, err)
	}
}
