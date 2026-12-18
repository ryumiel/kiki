package memory

import (
	"context"
	"errors"
)

var (
	errNotAncestor = errors.New("not an ancestor")
	errNoOrigin    = errors.New("no origin configured")
)

// Sync targets are registrations, independent of Activity document visibility.
func (r *Registry) CanSync() bool {
	if !r.IsCurrent() {
		return false
	}
	for _, s := range r.Sources {
		if !s.Disabled && !s.unavailable && s.baseline != nil {
			return true
		}
	}
	return false
}

// Sync applies one direction to each selected registration. An empty ID
// means all enabled sources. An unknown ID never falls back to all.
func (r *Registry) Sync(ctx context.Context, action, id string) map[string]string {
	results := make(map[string]string)
	if r == nil || action != "pull" && action != "push" && action != "sync" {
		return results
	}
	for _, s := range r.Sources {
		if s.Disabled || id != "" && s.ID != id {
			continue
		}
		results[s.ID] = Held
		if !s.syncBound() {
			continue
		}
		if generation, ok := s.recoveryGeneration(); ok {
			// Only the caller can cancel the whole request. A stalled origin
			// consumes its own operation budget and leaves later sources live.
			work, cancel := context.WithTimeout(ctx, operationTimeout)
			status := s.synchronize(work, action, "", generation)
			if work.Err() == context.DeadlineExceeded {
				status = "sync_failed"
			}
			cancel()
			results[s.ID] = status
		}
	}
	return results
}

func (s *Source) syncBound() bool {
	return s.baseline != nil && s.readable() && s.rootBound() && s.checkoutBound() && !insideFeedback(s.Root) && s.Active()
}

// Transport authority never grants permission to publish a document edit.
type syncTransfer struct {
	Branch, Generation, Base, Commit, Repository string
}

func (c *syncTransfer) live(ctx context.Context, s *Source) bool {
	gen, ok := s.recoveryGeneration()
	return ok && gen == c.Generation && c.Branch == s.Branch && s.unblocked() && s.syncBound() && ctx.Err() == nil
}

func (c *syncTransfer) authorized(ctx context.Context, s *Source, dest string) bool {
	current, err := s.destination(ctx)
	return err == nil && current == dest && c.Repository == s.repositoryKey(dest) && c.live(ctx, s)
}

func (c *syncTransfer) ready(ctx context.Context, s *Source, dest string) bool {
	tip, err := s.localTip(ctx)
	if err != nil || tip != c.Base || !c.authorized(ctx, s, dest) {
		return false
	}
	tip, err = s.localTip(ctx)
	return err == nil && tip == c.Base && c.live(ctx, s)
}

func (c *syncTransfer) writable(ctx context.Context, s *Source, dest string) bool {
	return s.writable(false) && c.ready(ctx, s, dest) && s.writable(false)
}

func (s *Source) ancestor(ctx context.Context, a, b string) (bool, error) {
	if a == "" || b == "" {
		return a == "", nil
	}
	_, err := s.git(ctx, 128, "merge-base", "--is-ancestor", a, b)
	if err == errNotAncestor {
		return false, nil
	}
	return err == nil, err
}
