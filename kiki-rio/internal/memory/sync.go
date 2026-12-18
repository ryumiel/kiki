package memory

import (
	"context"
	"errors"
)

var (
	errDetachedHead = errors.New("detached HEAD")
	errNotAncestor  = errors.New("not an ancestor")
	errNoOrigin     = errors.New("no origin configured")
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
		results[s.ID] = s.syncRegistration(ctx, action)
	}
	return results
}

func (s *Source) syncRegistration(ctx context.Context, action string) string {
	if !s.syncBound() {
		return Held
	}
	generation, ok := s.recoveryGeneration()
	if !ok {
		return Held
	}
	// Explicit sync gives each source a separate budget. At startup the
	// parent's shared deadline always expires first.
	work, cancel := context.WithTimeout(ctx, operationTimeout)
	defer cancel()
	return s.synchronize(work, action, "", generation)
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

// Keep local refusals distinct from errors returned by Git.
type syncBlock string

func (b syncBlock) Error() string { return string(b) }

func syncFailure(err error, fallback string) string {
	if reason, ok := err.(syncBlock); ok {
		return string(reason)
	}
	return fallback
}

func (s *Source) finishSync(commit, result string) string {
	if s.adopt(commit) {
		return result
	}
	// A local pin failure cannot undo a completed Git update.
	if result == "pulled" || result == "pushed" {
		return result + "_pin_unavailable"
	}
	return Held
}

// Preserve the preflight refusal when the registry lock or policy prevents
// dispatch. Once Git starts, its own error determines the operation result.
func (s *Source) withCheckout(ctx context.Context, base string, check func() bool, run func() error) error {
	s.primary.observe("dispatch")
	started := false
	err := s.registry.Commit(ctx, func() error {
		if !check() {
			return syncBlock(Held)
		}
		if err := s.checkCheckout(ctx, base); err != nil {
			return err
		}
		// Status can take time, and the registered tip alone cannot
		// distinguish a switch to another branch at the same commit.
		if issue := s.branchIssue(ctx); issue != "" {
			return syncBlock(issue)
		}
		if ctx.Err() != nil || !s.Active() {
			return syncBlock(Held)
		}
		started = true
		return run()
	})
	if !started {
		return syncBlock(syncFailure(err, Held))
	}
	return err
}
