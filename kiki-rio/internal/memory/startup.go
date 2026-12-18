package memory

import (
	"context"
	"time"
)

// StartupCheck captures only the initial pins on the session thread. Run the
// returned job once in the background, independently of lookups and Sync.
func (r *Registry) StartupCheck() func(context.Context) map[string]string {
	return r.startupCheck((*Source).compareRemote)
}

func (r *Registry) startupCheck(compare func(*Source, context.Context, string) string) func(context.Context) map[string]string {
	type target struct {
		source *Source
		pin    *memoryBaseline
	}
	var targets []target
	if r != nil {
		for _, s := range r.Sources {
			if s.Disabled {
				continue
			}
			t := target{source: s}
			if !s.unavailable && s.baseline != nil {
				t.pin = s.baseline.Load()
			}
			targets = append(targets, t)
		}
	}
	return func(parent context.Context) map[string]string {
		ctx, cancel := context.WithTimeout(parent, 5*time.Second)
		defer cancel()
		type result struct{ id, code string }
		done := make(chan result, len(targets))
		out := make(map[string]string, len(targets))
		pending := 0
		for _, t := range targets {
			s := t.source
			if t.pin == nil || t.pin.commit == "" && s.Kind != "primary" {
				out[s.ID] = "unavailable"
				continue
			}
			pending++
			out[s.ID] = "timeout"
			if t.pin.commit == "" {
				out[s.ID] = "empty_timeout"
			}
			go func() {
				if ctx.Err() != nil {
					return
				}
				code := compare(s, ctx, t.pin.commit)
				if t.pin.commit == "" && code != "unavailable" {
					code = "empty_" + code
				}
				if ctx.Err() == nil {
					done <- result{s.ID, code}
				}
			}()
		}
		for pending > 0 {
			select {
			case got := <-done:
				if ctx.Err() != nil {
					return out
				}
				out[got.id] = got.code
				pending--
			case <-ctx.Done():
				return out
			}
		}
		return out
	}
}

// Compare names and object IDs only. An unequal tip says nothing about
// ancestry. Never take the checkout lock or adopt a revision here.
func (s *Source) compareRemote(ctx context.Context, commit string) string {
	if !s.syncBound() {
		return "unavailable"
	}
	generation, ok := s.recoveryGeneration()
	if !ok {
		return "unavailable"
	}
	c := syncTransfer{Branch: s.Branch, Commit: commit, Generation: generation}
	if !c.live(ctx, s) {
		return "unavailable"
	}
	dest, err := s.destination(ctx)
	if !c.live(ctx, s) {
		return "unavailable"
	}
	if err == errNoOrigin {
		return "local_only"
	}
	if err != nil {
		return "unverified"
	}
	head, err := c.remote(ctx, s, dest)
	if !c.live(ctx, s) {
		return "unavailable"
	}
	switch {
	case err != nil:
		return "unverified"
	case head == "":
		return "remote_missing"
	case commit == "":
		return "remote_present"
	case head == commit:
		return "matches"
	default:
		return "remote_differs"
	}
}
