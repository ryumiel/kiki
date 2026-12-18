package memory

import (
	"context"
	"maps"
	"time"
)

type startupGateKey struct{}

// Commit preserves the registration lock's fail-fast behavior for external
// writers. Sibling startup workers share that lock path. Queue their short
// publication sections locally, leaving network waits outside the gate.
func (r *Registry) Commit(ctx context.Context, publish func() error) error {
	if gate, ok := ctx.Value(startupGateKey{}).(chan struct{}); ok {
		select {
		case gate <- struct{}{}:
			defer func() { <-gate }()
		case <-ctx.Done():
			return ctx.Err()
		}
	}
	return r.Registry.Commit(ctx, publish)
}

// StartupResults is the immutable process-start report, independent of live
// registrations. A service without a configured Memory registry has no rows.
func (r *Registry) StartupResults() map[string]string {
	if r == nil {
		return nil
	}
	return maps.Clone(r.startup)
}

// checkRemotes runs after recovery and local verification. The shared sync
// implementation owns the grant and deadline checks at each Git effect and
// baseline publication. Returning an outcome never publishes a revision.
func (r *Registry) checkRemotes(parent context.Context, syncSource func(*Source, context.Context, string) string) map[string]string {
	ctx, cancel := context.WithTimeout(parent, 5*time.Second)
	defer cancel()
	ctx = context.WithValue(ctx, startupGateKey{}, make(chan struct{}, 1))
	type result struct{ id, status string }
	// A transport can finish cleanup after the caller has stopped waiting.
	// Only the collector writes the returned snapshot.
	done := make(chan result, len(r.Sources))
	out := make(map[string]string)
	pending := 0
	for _, s := range r.Sources {
		if s.Disabled {
			continue
		}
		if s.unavailable || s.baseline == nil || s.baseline.Load() == nil {
			out[s.ID] = "unavailable"
			continue
		}
		// An unborn Primary can receive a remote commit or a first save,
		// but it has no local content to fall back to on timeout.
		out[s.ID] = "timeout"
		if s.baseline.Load().commit == "" {
			out[s.ID] = "unavailable"
		}
		pending++
		go func() {
			if ctx.Err() != nil {
				return
			}
			status := "unavailable"
			if s.readable() && ctx.Err() == nil {
				status = syncSource(s, ctx, "pull")
				if !s.readable() || s.baseline.Load().commit == "" {
					status = "unavailable"
				}
			}
			if ctx.Err() == nil {
				done <- result{s.ID, status}
			}
		}()
	}
	for pending > 0 {
		select {
		case got := <-done:
			out[got.id] = got.status
			pending--
		case <-ctx.Done():
			if parent.Err() != nil {
				for id, status := range out {
					if status == "timeout" {
						out[id] = "cancelled"
					}
				}
			}
			return out
		}
	}
	return out
}
