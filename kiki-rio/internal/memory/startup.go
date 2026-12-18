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
		done := make(chan startupResult, len(targets))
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
					done <- startupResult{s.ID, code, time.Now()}
				}
			}()
		}
		return collectStartup(ctx, done, pending, out)
	}
}

type startupResult struct {
	id, code string
	finished time.Time
}

// Workers send at most once into a channel sized for every source. At
// expiry drain already queued completions without waiting for late workers.
func collectStartup(ctx context.Context, done <-chan startupResult, pending int, out map[string]string) map[string]string {
	deadline, _ := ctx.Deadline()
	for ; pending > 0; pending-- {
		var got startupResult
		select {
		case got = <-done:
		case <-ctx.Done():
			select {
			case got = <-done:
			default:
				return out
			}
		}
		if got.finished.Before(deadline) {
			out[got.id] = got.code
		}
	}
	return out
}

// A transfer hold (including a pending document withdrawal) does not
// necessarily fence unrelated local documents.
func (s *Source) startupHold(ctx context.Context) string {
	if ctx.Err() != nil {
		return "timeout"
	}
	if ref, ok := s.localReference(); ok && s.syncBound() && ref.Valid() {
		return "unverified"
	}
	return "unavailable"
}

// Compare names and object IDs only. An unequal tip says nothing about
// ancestry. Never take the checkout lock or adopt a revision here.
func (s *Source) compareRemote(ctx context.Context, commit string) string {
	if !s.syncBound() {
		return "unavailable"
	}
	ref, ok := s.localReference()
	if !ok || ref.pending != nil && !ref.Valid() {
		return "unavailable"
	}
	c := syncTransfer{Branch: s.Branch, Commit: commit, Generation: ref.generation}
	if ctx.Err() != nil || !c.live(ctx, s) {
		return s.startupHold(ctx)
	}
	dest, err := s.destination(ctx)
	if ctx.Err() != nil || !c.live(ctx, s) {
		return s.startupHold(ctx)
	}
	if err == errNoOrigin {
		return "local_only"
	}
	if err != nil {
		return "unverified"
	}
	head, err := c.remote(ctx, s, dest)
	if ctx.Err() != nil || !c.live(ctx, s) {
		return s.startupHold(ctx)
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
