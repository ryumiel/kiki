package voiceruntime

import (
	"context"
	"errors"
	"sync"

	"github.com/coder/websocket"
)

type privateTask[Job any] struct {
	ctx context.Context
	job Job
}

// PrivateTaskWorker serializes one optional Realtime connection and one queued
// job. The caller owns the job's identity and decides whether to apply a result.
type PrivateTaskWorker[Job, Result any] struct {
	mu      sync.Mutex
	wake    chan struct{}
	pending *privateTask[Job]
	open    func(context.Context) (*websocket.Conn, error)
	conn    *websocket.Conn
	closed  bool
}

func (w *PrivateTaskWorker[Job, Result]) Install(open func(context.Context) (*websocket.Conn, error)) {
	w.mu.Lock()
	defer w.mu.Unlock()
	if !w.closed {
		w.open = open
	}
}

func (w *PrivateTaskWorker[Job, Result]) signalLocked() chan struct{} {
	if w.wake == nil {
		w.wake = make(chan struct{}, 1)
	}
	return w.wake
}

func (w *PrivateTaskWorker[Job, Result]) Enqueue(ctx context.Context, job Job) bool {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.closed || (w.pending != nil && (w.pending.ctx == nil || w.pending.ctx.Err() == nil)) {
		return false
	}
	w.pending = &privateTask[Job]{ctx: ctx, job: job}
	select {
	case w.signalLocked() <- struct{}{}:
	default:
	}
	return true
}

// HasPending reports whether the worker still holds a queued job.
func (w *PrivateTaskWorker[Job, Result]) HasPending() bool {
	w.mu.Lock()
	defer w.mu.Unlock()
	return w.pending != nil
}

func (w *PrivateTaskWorker[Job, Result]) take() *privateTask[Job] {
	w.mu.Lock()
	defer w.mu.Unlock()
	task := w.pending
	w.pending = nil
	return task
}

func (w *PrivateTaskWorker[Job, Result]) Run(
	ctx context.Context,
	execute func(context.Context, *websocket.Conn, Job) (Result, error),
	deliver func(Job, Result, error) bool,
) {
	w.mu.Lock()
	wake, open := w.signalLocked(), w.open
	w.open = nil
	w.mu.Unlock()

	var conn *websocket.Conn
	if open != nil {
		conn, _ = open(ctx)
	}
	if !w.keepConnection(ctx, ctx, conn) {
		return
	}
	defer func() { w.retireConnection(conn) }()

	recoverable := false
	for {
		select {
		case <-ctx.Done():
			return
		case <-wake:
		}
		task := w.take()
		if task == nil {
			continue
		}
		jobCtx := task.ctx
		if jobCtx == nil {
			jobCtx = ctx
		}
		if jobCtx.Err() != nil {
			continue
		}
		if conn == nil && recoverable && open != nil {
			recoverable = false
			replacement, _ := open(jobCtx)
			if !w.keepConnection(ctx, jobCtx, replacement) {
				if ctx.Err() != nil || jobCtx.Err() == nil {
					return
				}
				recoverable = true
				continue
			}
			conn = replacement
		}
		var result Result
		err := errors.New("private task connection unavailable")
		if conn != nil {
			result, err = execute(jobCtx, conn, task.job)
			if err != nil {
				w.retireConnection(conn)
				conn = nil
				recoverable = jobCtx.Err() != nil && ctx.Err() == nil
			}
		}
		if ctx.Err() != nil {
			return
		}
		if jobCtx.Err() == nil && !deliver(task.job, result, err) {
			return
		}
	}
}

// A dial can finish concurrently with cancellation or provider closure.
func (w *PrivateTaskWorker[Job, Result]) keepConnection(ctx, jobCtx context.Context, conn *websocket.Conn) bool {
	w.mu.Lock()
	if !w.closed && ctx.Err() == nil && jobCtx.Err() == nil {
		w.conn = conn
		w.mu.Unlock()
		return true
	}
	w.mu.Unlock()
	if conn != nil {
		conn.CloseNow()
	}
	return false
}

func (w *PrivateTaskWorker[Job, Result]) retireConnection(conn *websocket.Conn) {
	if conn != nil {
		conn.CloseNow()
	}
	w.mu.Lock()
	w.conn = nil
	w.mu.Unlock()
}

func (w *PrivateTaskWorker[Job, Result]) Close() {
	w.mu.Lock()
	w.closed = true
	conn, open := w.conn, w.open
	w.conn, w.open, w.pending = nil, nil, nil
	w.mu.Unlock()
	if conn != nil {
		conn.CloseNow()
	}
	if open != nil {
		ctx, cancel := context.WithCancel(context.Background())
		cancel()
		open(ctx)
	}
}
