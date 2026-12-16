// Package conditions evaluates ordered observations for one verified Rio
// operation. Its owner serializes calls and ends the evaluator on scope change.
package conditions

import (
	"crypto/rand"
	"fmt"
	"maps"
	"math"
	"slices"
	"strings"
)

const (
	maxActive  = 64
	maxPending = 64
)

// Scope identifies a verified operation, independent of transport reconnects.
type Scope struct {
	Owner, Operation, Core, Mission, Generation, Player, Seat, Activity string
}

type Value[T any] struct {
	Valid bool
	Value T
}

type Destination struct {
	Label   string
	Seconds Value[float64]
}

type Warning struct {
	Valid, On bool
	Break     bool // A discontinuity may accompany a valid value.
}

// Observation carries current fuel and destination membership from an applied
// view. Only confirmed removals retire watches. Warning updates may be sparse.
type Observation struct {
	FuelLB       Value[float64]
	Selected     string
	Destinations map[string]Destination
	Removed      map[string]bool
	Warnings     map[string]Warning
	Baseline     bool
}

type Request struct {
	Kind, Destination string
	Threshold         *float64 // pounds or seconds
}

type Notice struct {
	ID, Text string
}

type watch struct {
	id, kind, target string
	threshold        float64
	matched          bool
	held             string // first qualifying report awaiting queue capacity
}

// SpeechQueue reserves a position alongside other operation notices.
// The owner removes the front position before calling Next.
type SpeechQueue interface {
	TryQueueCondition(id string) bool
	// An empty id discards all positions on scope retirement.
	DiscardCondition(id string)
}

type Evaluator struct {
	queue   SpeechQueue
	scope   Scope
	current *Observation
	active  []*watch
	pending []Notice
}

func New(scope Scope) *Evaluator { return &Evaluator{scope: scope} }

func NewWithQueue(scope Scope, queue SpeechQueue) *Evaluator {
	return &Evaluator{scope: scope, queue: queue}
}

func (e *Evaluator) owns(scope Scope) bool {
	return scope == e.scope && scope.Owner != "" && scope.Operation != "" && scope.Core != "" &&
		scope.Mission != "" && scope.Generation != "" && scope.Player != "" && scope.Seat != "" && scope.Activity != ""
}

func (e *Evaluator) End(scope Scope) {
	if e.owns(scope) {
		if e.queue != nil {
			e.queue.DiscardCondition("")
		}
		*e = Evaluator{}
	}
}

// Observe suspends matching on nil. A fresh view can restore thresholds,
// but a change requires two continuous samples of the same warning.
func (e *Evaluator) Observe(scope Scope, view *Observation) {
	if !e.owns(scope) {
		return
	}
	if view == nil {
		e.current = nil
		return
	}
	e.active = slices.DeleteFunc(e.active, func(w *watch) bool {
		return w.kind == "eta" && !w.matched && view.Removed[w.target]
	})
	current := *view
	current.Destinations = maps.Clone(view.Destinations)
	current.Removed = nil
	// All warning watches in this operation compare the same two samples.
	// Registration never replays an edge from before the request.
	current.Warnings = make(map[string]Warning)
	if e.current != nil && !view.Baseline {
		maps.Copy(current.Warnings, e.current.Warnings)
	}
	var raised []string
	for id, s := range view.Warnings {
		previous := current.Warnings[id]
		if !s.Valid {
			delete(current.Warnings, id)
			continue
		}
		if !s.Break && previous.Valid && !previous.On && s.On {
			raised = append(raised, id)
		}
		current.Warnings[id] = s
	}
	slices.Sort(raised)
	e.current = &current
	for _, w := range e.active {
		e.evaluate(w, raised)
	}
}

func valid(n float64) bool { return n >= 0 && !math.IsInf(n, 1) }

func (o *Observation) resolve(target string) (string, string) {
	selected := target == ""
	if selected {
		target = o.Selected
	}
	if target == "" || len(target) > 128 {
		return "", "invalid"
	}
	if _, ok := o.Destinations[target]; ok {
		return target, "ok"
	}
	var match string
	if !selected {
		for id, d := range o.Destinations {
			if strings.TrimSpace(d.Label) != "" && strings.EqualFold(strings.TrimSpace(d.Label), strings.TrimSpace(target)) {
				if match != "" {
					return "", "ambiguous_destination"
				}
				match = id
			}
		}
	}
	if match == "" {
		return "", "unknown_destination"
	}
	return match, "ok"
}

func (e *Evaluator) index(id string) int {
	return slices.IndexFunc(e.active, func(w *watch) bool { return w.id == id })
}

// Set creates a watch for an empty ID. Check current call authority and
// validate the replacement before discarding any previous match.
func (e *Evaluator) Set(scope Scope, authorized bool, id string, r Request) (string, string) {
	if !authorized || !e.owns(scope) {
		return "", "unauthorized"
	}
	if e.current == nil {
		return "", "unavailable"
	}
	w := &watch{id: id, kind: r.Kind}
	switch r.Kind {
	case "fuel", "eta":
		if r.Threshold == nil || !valid(*r.Threshold) {
			return "", "invalid"
		}
		w.threshold = *r.Threshold
		if r.Kind == "eta" {
			target, result := e.current.resolve(r.Destination)
			if result != "ok" {
				return "", result
			}
			w.target = target
		} else if r.Destination != "" {
			return "", "invalid"
		}
	case "warning":
		if r.Threshold != nil || r.Destination != "" {
			return "", "invalid"
		}
	default:
		return "", "invalid"
	}
	if id != "" {
		if result := e.Cancel(scope, authorized, id); result != "ok" {
			return "", result
		}
	} else {
		if len(e.active) >= maxActive {
			return "", "capacity"
		}
		w.id = rand.Text()
	}
	e.active = append(e.active, w)
	e.evaluate(w, nil)
	return w.id, "ok"
}

func (e *Evaluator) Cancel(scope Scope, authorized bool, id string) string {
	if !authorized || !e.owns(scope) {
		return "unauthorized"
	}
	i := e.index(id)
	if i < 0 {
		return "not_found"
	}
	e.active = slices.Delete(e.active, i, i+1)
	if e.queue != nil {
		e.queue.DiscardCondition(id)
	}
	e.pending = slices.DeleteFunc(e.pending, func(n Notice) bool { return n.ID == id })
	e.refill()
	return "ok"
}

func (e *Evaluator) evaluate(w *watch, raised []string) {
	if w.matched {
		return
	}
	o := e.current
	var text string
	switch w.kind {
	case "fuel":
		f := o.FuelLB
		if !f.Valid || !valid(f.Value) || f.Value > w.threshold {
			return
		}
		text = fmt.Sprintf("Fuel reached %g pounds.", f.Value)
	case "eta":
		d := o.Destinations[w.target]
		t := d.Seconds
		if !t.Valid || !valid(t.Value) || t.Value > w.threshold {
			return
		}
		label := d.Label
		if label == "" {
			label = w.target
		}
		text = fmt.Sprintf("Estimated time to %s was %g seconds.", label, t.Value)
	case "warning":
		if len(raised) == 0 {
			return
		}
		text = "Warning activated: " + strings.Join(raised, ", ") + "."
	}
	w.matched = w.kind != "warning"
	if e.reserve(w.id) {
		e.pending = append(e.pending, Notice{w.id, text})
	} else if w.matched {
		w.held = text
	} else {
		// At capacity replace only the latest queued recurrence for this watch.
		for i := len(e.pending) - 1; i >= 0; i-- {
			if e.pending[i].ID == w.id {
				e.pending[i].Text = text
				break
			}
		}
	}
}

func (e *Evaluator) reserve(id string) bool {
	return len(e.pending) < maxPending && (e.queue == nil || e.queue.TryQueueCondition(id))
}

// Resume admits retained one-shots after other notices release capacity.
func (e *Evaluator) Resume(scope Scope) {
	if e.owns(scope) {
		e.refill()
	}
}

func (e *Evaluator) refill() {
	for _, w := range e.active {
		if w.held != "" {
			if !e.reserve(w.id) {
				return
			}
			e.pending = append(e.pending, Notice{w.id, w.held})
			w.held = ""
		}
	}
}

// Next selects one notice when output is ready, completing a one-shot.
func (e *Evaluator) Next(scope Scope) (Notice, bool) {
	if !e.owns(scope) || len(e.pending) == 0 {
		return Notice{}, false
	}
	n := e.pending[0]
	e.pending = slices.Delete(e.pending, 0, 1)
	i := e.index(n.ID)
	if e.active[i].matched {
		e.active = slices.Delete(e.active, i, i+1)
	}
	e.refill()
	return n, true
}
