package externalmemory

import (
	"context"
	"errors"
	"log"
	"sync"
	"sync/atomic"
	"time"

	bolt "go.etcd.io/bbolt"
)

const (
	refreshInterval = 10 * time.Second
	maxAttempts     = 3
)

// Runtime exposes an immutable snapshot to the voice owner. The configured
// control command shares custody through the local database, outside voice.
type Runtime struct {
	config       Config
	accepted     atomic.Pointer[Snapshot]
	observations chan Observation
}

func New(config Config) (*Runtime, error) {
	status, err := config.Status("")
	if err != nil {
		return nil, err
	}
	r := &Runtime{config: config, observations: make(chan Observation, recentTurnLimit)}
	r.accepted.Store(status.Snapshot)
	return r, nil
}

func (r *Runtime) Snapshot() Snapshot {
	if r != nil {
		if accepted := r.accepted.Load(); accepted != nil {
			return *accepted
		}
	}
	return Snapshot{}
}

// Start owns the single asynchronous worker for this database. The returned
// shutdown waits for any canceled Git subprocess and releases the lock.
func (r *Runtime) Start(ctx context.Context) (func(), error) {
	return r.StartWithSchedule(ctx, nil, nil)
}

// StartWithSchedule runs the same worker with an immediate first cycle.
// A nil ticks channel selects the production interval. When supplied, completed
// receives each cycle result before the worker waits for the next tick.
// Closing ticks ends refreshes. Call stop to drain observations and release the lease.
func (r *Runtime) StartWithSchedule(ctx context.Context, ticks <-chan time.Time, completed chan<- error) (func(), error) {
	lock, err := bolt.Open(r.config.StateFile+".worker", 0600, &bolt.Options{Timeout: 500 * time.Millisecond})
	if err != nil {
		return nil, errors.New("cannot lock external memory state for its worker")
	}
	// The previous worker can confirm a newer revision between New and Start.
	status, err := r.config.Status("")
	if err != nil {
		lock.Close()
		return nil, err
	}
	r.accepted.Store(status.Snapshot)
	ctx, cancel := context.WithCancel(ctx)
	done := make(chan struct{})
	go func() {
		defer close(done)
		defer lock.Close()
		var workers sync.WaitGroup
		workers.Go(func() { r.recordObservations(ctx) })
		r.run(ctx, ticks, completed)
		workers.Wait()
	}()
	return func() {
		cancel()
		<-done
	}, nil
}

func (r *Runtime) run(ctx context.Context, ticks <-chan time.Time, completed chan<- error) {
	var repo *gitRepository
	if ticks == nil {
		ticker := time.NewTicker(refreshInterval)
		defer ticker.Stop()
		ticks = ticker.C
	}
	var lastError string
	for ctx.Err() == nil {
		if repo == nil {
			opened, cleanup, err := openGit(ctx, r.config)
			if err == nil {
				repo = opened
				defer cleanup()
			}
		}
		var push func(context.Context, string, string) error
		if repo != nil {
			push = repo.push
		}
		err := r.cycle(ctx, repo, push)
		if err != nil && ctx.Err() == nil && err.Error() != lastError {
			lastError = err.Error()
			log.Printf("Rio external memory worker: %s", lastError)
		}
		if err == nil {
			lastError = ""
		}
		if completed != nil {
			select {
			case completed <- err:
			case <-ctx.Done():
				return
			}
		}
		select {
		case <-ctx.Done():
		case _, ok := <-ticks:
			if !ok {
				return
			}
		}
	}
}

func (r *Runtime) cycle(ctx context.Context, repo *gitRepository, push func(context.Context, string, string) error) error {
	previous := r.Snapshot()
	var head, markdown string
	var detail Detail
	state := "unavailable"
	var snapshot *Snapshot
	if repo != nil {
		var err error
		head, err = repo.fetch(ctx, previous.Revision)
		if err == nil {
			markdown, err = repo.readMarkdown(ctx, head)
		}
		if err == nil {
			detail, err = parseDetail(markdown)
		}
		switch {
		case err == nil:
			state = "available"
			snapshot = &Snapshot{Path: r.config.Path, Revision: head, Detail: detail, AcceptedAt: time.Now().UTC()}
		case errors.Is(err, errInvalidMemory):
			state = "invalid_snapshot"
		}
	}
	if ctx.Err() != nil {
		return ctx.Err()
	}
	if err := r.config.saveSnapshot(state, snapshot); err != nil {
		return err
	}
	if snapshot != nil {
		r.accepted.Store(snapshot)
	}
	if r.config.Publisher == nil {
		return nil
	}
	candidate, err := r.config.nextCandidate()
	if err != nil || candidate.ID == "" {
		return err
	}
	return r.reconcile(ctx, repo, candidate, head, markdown, detail, state == "invalid_snapshot", push)
}

func (r *Runtime) reconcile(ctx context.Context, repo *gitRepository, c record, head, markdown string, detail Detail, invalid bool, push func(context.Context, string, string) error) error {
	finish := func(state, revision string) error {
		c.State, c.Revision = state, revision
		if state != unavailable && state != heldIDConflict {
			c.UnconfirmedRevision = ""
		}
		return r.config.saveCandidate(c, true)
	}
	retry := func() error {
		if ctx.Err() != nil {
			return ctx.Err()
		}
		if c.Attempts >= maxAttempts {
			return finish(unavailable, "")
		}
		c.Attempts++
		// Keep an explicit retry armed while the previous push is still the
		// only recorded intent and this attempt has yet to dispatch.
		if c.State != queued || c.UnconfirmedRevision == "" {
			c.State = reconciling
		}
		return r.config.saveCandidate(c, false)
	}
	if head == "" {
		return retry()
	}
	revision, err := repo.findReceipt(ctx, head, c.Candidate)
	switch {
	case errors.Is(err, errInvalidReceipt):
		return finish(heldIDConflict, "")
	case err != nil:
		return retry()
	case revision != "":
		return finish(published, revision)
	case head != c.Base:
		return finish(heldStale, head)
	case invalid:
		return finish(heldInvalid, head)
	case detail == "":
		return retry()
	case detail == c.Detail:
		return finish("held_no_change", head)
	case c.Attempts >= maxAttempts || (c.UnconfirmedRevision != "" && c.State != queued):
		return finish(unavailable, "")
	}
	revision, err = repo.commitCandidate(ctx, c.Candidate, markdown, detail)
	if errors.Is(err, errInvalidMemory) {
		return finish(heldInvalid, head)
	}
	if err != nil {
		return retry()
	}
	// Persist uncertainty before Git can affect the remote. A process that
	// stops here recovers by searching accepted history before any new push.
	c.UnconfirmedRevision = revision
	c.State = reconciling
	if err := retry(); err != nil {
		return err
	}
	if err := push(ctx, head, revision); err != nil {
		return nil
	}
	return finish(published, revision)
}
