package conditions

import (
	"math"
	"testing"
)

var scope = Scope{"owner", "operation", "core", "mission", "generation", "player", "seat", "activity"}

func number(n float64) Value[float64] { return Value[float64]{true, n} }
func fuel(n float64) Request          { return Request{Kind: "fuel", Threshold: &n} }
func eta(target string) Request {
	return Request{Kind: "eta", Destination: target, Threshold: new(300.0)}
}
func sample(lb float64, on bool) *Observation {
	return &Observation{FuelLB: number(lb), Warnings: map[string]Warning{"W": {Valid: true, On: on}}}
}
func set(t *testing.T, e *Evaluator, r Request) string {
	t.Helper()
	id, result := e.Set(scope, true, "", r)
	if result != "ok" || id == "" {
		t.Fatalf("set: %q %s", id, result)
	}
	return id
}
func next(t *testing.T, e *Evaluator, id, text string) {
	t.Helper()
	n, ok := e.Next(scope)
	if !ok || n != (Notice{id, text}) {
		t.Fatalf("got %+v (%v), want %s %q", n, ok, id, text)
	}
}
func silent(t *testing.T, e *Evaluator) {
	t.Helper()
	if n, ok := e.Next(scope); ok {
		t.Fatalf("unexpected %+v", n)
	}
}

func TestThresholdsAndResolution(t *testing.T) {
	e := New(scope)
	if _, r := e.Set(scope, true, "", fuel(2000)); r != "unavailable" {
		t.Fatal(r)
	}
	v := sample(2000, false)
	v.Selected = "A"
	v.Destinations = map[string]Destination{"A": {"Alpha", number(300)}, "B": {"Bravo", number(100)}}
	e.Observe(scope, v)
	silent(t, e)
	for _, r := range []Request{fuel(-1), fuel(math.NaN()), fuel(math.Inf(1)), {Kind: "fuel"}, {Kind: "warning", Threshold: new(1.0)}} {
		if _, s := e.Set(scope, true, "", r); s != "invalid" {
			t.Fatal(s)
		}
	}
	f := set(t, e, fuel(2000))
	a := set(t, e, eta(""))
	b := set(t, e, eta(" bravo "))
	v.FuelLB = number(1900)
	v.Destinations["A"] = Destination{"Alpha", number(240)}
	e.Observe(scope, v)
	next(t, e, f, "Fuel reached 2000 pounds.")
	next(t, e, a, "Estimated time to Alpha was 300 seconds.")
	next(t, e, b, "Estimated time to Bravo was 100 seconds.")
	silent(t, e)
	v.Destinations["B"] = Destination{"Alpha", number(100)}
	e.Observe(scope, v)
	for target, want := range map[string]string{"Alpha": "ambiguous_destination", "missing": "unknown_destination", "A": "ok"} {
		if _, r := e.Set(scope, true, "", eta(target)); r != want {
			t.Fatal(target, r)
		}
	}
}

func TestDestinationLifetime(t *testing.T) {
	for _, mode := range []string{"unknown", "disconnect", "incomplete", "removed", "merged removal", "earned"} {
		t.Run(mode, func(t *testing.T) {
			e := New(scope)
			v := &Observation{Selected: "A", Destinations: map[string]Destination{"A": {Label: "Alpha"}, "B": {"Bravo", number(100)}}}
			e.Observe(scope, v)
			id := set(t, e, eta(""))
			v.Selected = "B"
			e.Observe(scope, v)
			silent(t, e)
			if mode == "disconnect" || mode == "incomplete" {
				e.Observe(scope, nil)
			}
			if mode == "earned" {
				v.Destinations["A"] = Destination{"Alpha", number(240)}
				e.Observe(scope, v)
			}
			if mode == "removed" || mode == "earned" || mode == "merged removal" {
				v.Removed = map[string]bool{"A": true}
			}
			if mode == "removed" || mode == "earned" || mode == "incomplete" {
				delete(v.Destinations, "A")
				e.Observe(scope, v)
				v.Removed = nil
			}
			v.Destinations["A"] = Destination{"Alpha", number(200)}
			e.Observe(scope, v)
			switch mode {
			case "removed", "merged removal":
				if r := e.Cancel(scope, true, id); r != "not_found" {
					t.Fatal(r)
				}
			case "earned":
				next(t, e, id, "Estimated time to Alpha was 240 seconds.")
			default:
				next(t, e, id, "Estimated time to Alpha was 200 seconds.")
			}
			silent(t, e)
		})
	}
}

func TestContinuity(t *testing.T) {
	for _, mode := range []string{"initial on", "omitted", "merged away", "disconnect", "invalid", "break", "baseline"} {
		t.Run(mode, func(t *testing.T) {
			e := New(scope)
			e.Observe(scope, sample(2100, mode == "initial on"))
			w := set(t, e, Request{Kind: "warning"})
			f := set(t, e, fuel(2000))
			v := sample(1900, true)
			switch mode {
			case "omitted":
				e.Observe(scope, &Observation{})
			case "merged away":
				v = sample(2100, false)
			case "disconnect":
				e.Observe(scope, nil)
			case "invalid":
				e.Observe(scope, &Observation{Warnings: map[string]Warning{"W": {}}})
			case "break":
				v.Warnings["W"] = Warning{Valid: true, On: true, Break: true}
			case "baseline":
				v.Baseline = true
			}
			e.Observe(scope, v)
			if mode == "omitted" {
				next(t, e, w, "Warning activated: W.")
			}
			if mode != "merged away" {
				next(t, e, f, "Fuel reached 1900 pounds.")
			}
			silent(t, e)
			e.Observe(scope, sample(2100, false))
			e.Observe(scope, sample(2100, true))
			e.Observe(scope, sample(2100, true))
			next(t, e, w, "Warning activated: W.")
			silent(t, e)
		})
	}
}

func TestOperationAndAuthority(t *testing.T) {
	e := New(scope)
	e.Observe(scope, sample(2100, false))
	id := set(t, e, fuel(2000))
	session, activity := scope, scope
	session.Operation = "other"
	activity.Activity = "other"
	for _, other := range []Scope{session, activity} {
		if _, s := e.Set(other, true, id, fuel(1000)); s != "unauthorized" {
			t.Fatal(s)
		}
		e.Observe(other, sample(1700, true))
		if s := e.Cancel(other, true, id); s != "unauthorized" {
			t.Fatal(s)
		}
	}
	silent(t, e)
	if _, s := e.Set(scope, false, "", fuel(3000)); s != "unauthorized" {
		t.Fatal(s)
	}
	if _, s := e.Set(scope, false, id, fuel(1000)); s != "unauthorized" {
		t.Fatal(s)
	}
	if s := e.Cancel(scope, false, id); s != "unauthorized" {
		t.Fatal(s)
	}
	e.Observe(scope, nil)
	if _, s := e.Set(scope, true, id, fuel(1500)); s != "unavailable" {
		t.Fatal(s)
	}
	e.Observe(scope, sample(1900, true))
	next(t, e, id, "Fuel reached 1900 pounds.")
	id = set(t, e, fuel(2000))
	set(t, e, Request{Kind: "warning"})
	e.Observe(scope, nil)
	if s := e.Cancel(scope, true, id); s != "ok" {
		t.Fatal(s)
	}
	e.Observe(scope, sample(1800, false))
	silent(t, e)
	set(t, e, fuel(2000))
	e.End(scope)
	e.Observe(scope, sample(1900, true))
	silent(t, e)
	fresh := New(scope)
	fresh.Observe(scope, sample(1900, true))
	if s := fresh.Cancel(scope, true, id); s != "not_found" {
		t.Fatal(s)
	}
	set(t, fresh, Request{Kind: "warning"})
	silent(t, fresh)
}

func TestCapacity(t *testing.T) {
	e := New(scope)
	e.Observe(scope, sample(1900, false))
	for range 64 {
		set(t, e, fuel(2000))
	}
	if _, s := e.Set(scope, true, "", fuel(2000)); s != "capacity" {
		t.Fatal(s)
	}
	id := e.pending[0].ID
	if got, s := e.Set(scope, true, id, fuel(1500)); s != "ok" || got != id {
		t.Fatal(got, s)
	}
	for range 63 {
		if n, ok := e.Next(scope); !ok || n.ID == id {
			t.Fatal(n)
		}
	}
	silent(t, e)
	e.Observe(scope, sample(1400, false))
	next(t, e, id, "Fuel reached 1400 pounds.")
}

func TestSaturation(t *testing.T) {
	for _, mode := range []string{"deliver", "cancel", "replace", "end"} {
		t.Run(mode, func(t *testing.T) {
			e := New(scope)
			e.Observe(scope, sample(2100, false))
			w := set(t, e, Request{Kind: "warning"})
			f := set(t, e, fuel(2000))
			for range 64 {
				e.Observe(scope, sample(2100, true))
				e.Observe(scope, sample(2100, false))
			}
			e.Observe(scope, sample(1900, false))
			e.Observe(scope, sample(1800, false))
			e.Observe(scope, nil)
			e.Observe(scope, sample(1900, false))
			e.Observe(scope, &Observation{Warnings: map[string]Warning{"X": {Valid: true}}})
			e.Observe(scope, &Observation{Warnings: map[string]Warning{"X": {Valid: true, On: true}}})
			if len(e.pending) != 64 {
				t.Fatal(len(e.pending))
			}
			switch mode {
			case "cancel":
				if s := e.Cancel(scope, true, f); s != "ok" {
					t.Fatal(s)
				}
			case "replace":
				if _, s := e.Set(scope, true, f, fuel(1500)); s != "ok" {
					t.Fatal(s)
				}
			case "end":
				e.End(scope)
			}
			e.Observe(scope, sample(1900, false))
			if mode != "end" {
				for range 63 {
					next(t, e, w, "Warning activated: W.")
				}
				next(t, e, w, "Warning activated: X.")
			}
			if mode == "deliver" {
				next(t, e, f, "Fuel reached 1900 pounds.")
			}
			silent(t, e)
		})
	}
}

func TestIndependentWarningBreaks(t *testing.T) {
	e := New(scope)
	e.Observe(scope, &Observation{Warnings: map[string]Warning{"A": {Valid: true}, "B": {Valid: true}}})
	id := set(t, e, Request{Kind: "warning"})
	e.Observe(scope, &Observation{Warnings: map[string]Warning{"A": {Valid: true, On: true, Break: true}, "B": {Valid: true, On: true}}})
	set(t, e, Request{Kind: "warning"})
	next(t, e, id, "Warning activated: B.")
	silent(t, e)
}

func TestQueuedWarningReplacement(t *testing.T) {
	e := New(scope)
	e.Observe(scope, sample(2100, false))
	id := set(t, e, Request{Kind: "warning"})
	e.Observe(scope, sample(1900, true))
	if _, r := e.Set(scope, true, id, eta("missing")); r != "unknown_destination" {
		t.Fatal(r)
	}
	if _, r := e.Set(scope, true, id, fuel(2000)); r != "ok" {
		t.Fatal(r)
	}
	next(t, e, id, "Fuel reached 1900 pounds.")
	e.Observe(scope, sample(2100, false))
	e.Observe(scope, sample(1900, true))
	silent(t, e)
}

func TestRestartDoesNotCarryOperationState(t *testing.T) {
	old := New(scope)
	old.Observe(scope, sample(2100, false))
	pending := set(t, old, fuel(2200))
	armed := set(t, old, fuel(2000))
	warning := set(t, old, Request{Kind: "warning"})
	fresh := New(scope)
	fresh.Observe(scope, sample(1900, true))
	for _, id := range []string{pending, armed, warning} {
		if result := fresh.Cancel(scope, true, id); result != "not_found" {
			t.Fatal(result)
		}
	}
	id := set(t, fresh, Request{Kind: "warning"})
	fresh.Observe(scope, sample(1900, true))
	silent(t, fresh)
	fresh.Observe(scope, sample(1900, false))
	fresh.Observe(scope, sample(1900, true))
	next(t, fresh, id, "Warning activated: W.")
	silent(t, fresh)
	next(t, old, pending, "Fuel reached 2100 pounds.")
}

func TestFuelRecoversBeforeSpeech(t *testing.T) {
	e := New(scope)
	e.Observe(scope, sample(2100, false))
	id := set(t, e, fuel(2000))
	e.Observe(scope, sample(1900, false))
	e.Observe(scope, sample(2100, false))
	next(t, e, id, "Fuel reached 1900 pounds.")
	silent(t, e)
}
