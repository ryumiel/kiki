package worldmodel

import (
	"testing"
	"time"
)

func TestClockBudgetIncludesSuppressedResidual(t *testing.T) {
	scope := Scope{Instance: "core", Publication: 1}
	origin := time.Unix(100, 0)
	mapping := ClockMapping{Scope: scope, Observed: origin, Uncertainty: 100 * time.Millisecond}
	// A true observation of 101 at one second needs no correction from [100,2].
	// An origin 100ms early would give 102.2, outside the combined budget.
	got := project(Sample{Value: "[100,2]"}, scope, origin.Add(1100*time.Millisecond), &mapping, 1)
	if got.Usable || !got.Bounded || got.ErrorBound != 1.2 {
		t.Fatal(got)
	}
}

func TestProjectionUsesProducerInstant(t *testing.T) {
	scope := Scope{Instance: "core", Publication: 3}
	sample := Sample{Value: "[3600,2]", AtMS: 7000, Proof: "clock"}
	mapped := time.Unix(500, 0)
	now := mapped.Add(3 * time.Second)
	m := ClockMapping{scope, sample.AtMS, mapped, 0}
	first := project(sample, scope, now, &m, 1)
	if !first.Usable || first.Estimate != 3606 || first.ErrorBound != 1 || first.Sample != sample || first.Measured != 3600 {
		t.Fatal(first)
	}
	m.Uncertainty = 600 * time.Millisecond
	delayed := project(sample, scope, now, &m, 1)
	if delayed.Usable || !delayed.Bounded || delayed.ErrorBound != 2.2 || delayed.Estimate != 0 {
		t.Fatal(delayed)
	}
	for _, mapping := range []*ClockMapping{nil, {Scope{}, sample.AtMS, mapped, 0}, {scope, 8, mapped, 0}, {scope, sample.AtMS, now.Add(time.Second), 0}, {scope, sample.AtMS, mapped, -1}} {
		got := project(sample, scope, now, mapping, 1)
		if got.Bounded || got.Usable || !got.HasMeasurement {
			t.Fatal(got)
		}
	}
	sample.Value = "[3606,0]"
	if paused := project(sample, scope, now, &m, 1); !paused.Usable || paused.Estimate != 3606 {
		t.Fatal(paused)
	}
	sample.Value = "null"
	if lost := project(sample, scope, now, &m, 1); lost.HasMeasurement || lost.Usable {
		t.Fatal(lost)
	}
}

func TestClockScopeReplacement(t *testing.T) {
	f := fixtures(t)
	d := Normalize(f["world_definition"]["world_model"])
	scope := Scope{Instance: "C", Publication: 1}
	store := New(scope, d)
	if store.Apply(f["world_snapshot"]) {
		t.Fatal("snapshot")
	}
	first, ok := store.Read(0)
	if !ok {
		t.Fatal("missing sample")
	}
	key := Key{Field: "mission.elapsed_s"}
	at := time.Unix(12345, 0)
	mapping := ClockMapping{scope, first.Rows[key].AtMS, at, 0}
	read := func() Projection {
		return store.ReadClock(key, at.Add(time.Second), &mapping)
	}
	a, b := read(), read()
	if a != b || !a.Usable || a.Estimate != 3602 || a.Sample.AtMS != 0 {
		t.Fatal(a, b)
	}
	store.Retire()
	if read().Usable {
		t.Fatal("retired")
	}
	for _, tc := range []struct {
		name, instance, generation string
		same, known                bool
	}{
		{"seat", "C", d.Generation, true, true},
		{"same name new generation", "C", d.Generation + "2", false, true},
		{"restart", "D", d.Generation, false, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			next := *d
			next.Generation = tc.generation
			next.Player = "replacement"
			store = New(Scope{Instance: tc.instance, Publication: 2}, &next)
			if read().Usable || store.Apply(f["world_snapshot"]) {
				t.Fatal("replacement baseline")
			}
			v, _ := store.Read(0)
			if same, known := first.SameMission(v); same != tc.same || known != tc.known {
				t.Fatal(same, known)
			}
			if read().Usable {
				t.Fatal("inherited mapping")
			}
		})
	}
}

func TestMeasuredResidualRequiresContinuousObservations(t *testing.T) {
	f := fixtures(t)
	store := New(Scope{Instance: "C", Publication: 1}, Normalize(f["world_definition"]["world_model"]))
	if store.Apply(f["world_snapshot"]) {
		t.Fatal("baseline")
	}
	prev, _ := store.Read(0)
	key := Key{Field: "mission.elapsed_s"}
	for i, c := range []struct {
		elapsed, rate, want float64
		broken, known       bool
	}{
		{3603.25, 2, 1.25, false, true},
		{3604, 2, -1.25, false, true},
		{3606, 0, 0, false, false},
		{3606, 0, 0, true, false},
	} {
		row := []any{key.Field, nil, []any{c.elapsed, c.rate}, float64(i+1) * 1000, "clock1", c.broken}
		if store.Apply(object{"type": "world_delta", "base": float64(prev.Version), "version": float64(prev.Version + 1), "rows": []any{row}, "deleted": []any{}}) {
			t.Fatal("delta")
		}
		next, _ := store.Read(prev.Version)
		if diff, ok := next.Residual(prev, key); ok != c.known || diff != c.want {
			t.Fatal(i, diff, ok)
		}
		prev = next
	}
}

func TestResidualAcrossSkippedClockObservations(t *testing.T) {
	for _, tc := range []struct {
		name   string
		middle any
		known  bool
	}{
		{"pause", 0., false},
		{"speed change", 2., false},
		{"unknown rate", nil, false},
		{"constant rate", 1., true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := fixtures(t)
			store := New(Scope{Instance: "C", Publication: 1}, Normalize(f["world_definition"]["world_model"]))
			if store.Apply(f["world_snapshot"]) {
				t.Fatal("snapshot")
			}
			key := Key{Field: "mission.elapsed_s"}
			base := f["world_snapshot"]["version"].(float64)
			observe := func(ms, elapsed float64, rate any) {
				t.Helper()
				row := []any{key.Field, nil, []any{elapsed, rate}, ms, "clock1", false}
				if store.Apply(object{"type": "world_delta", "base": base, "version": base + 1, "rows": []any{row}, "deleted": []any{}}) {
					t.Fatal("delta", ms)
				}
				base++
			}
			observe(1000, 3601, 1.)
			first, _ := store.Read(0)
			observe(2000, 3602, tc.middle)
			observe(3000, 3604, 1.)
			third, _ := store.Read(first.Version)
			if diff, ok := third.Residual(first, key); ok != tc.known || ok && diff != 1 {
				t.Fatalf("skipped observation: got (%v, %v)", diff, ok)
			}
			observe(4000, 3604.5, 1.)
			last, _ := store.Read(third.Version)
			if diff, ok := last.Residual(third, key); !ok || diff != -0.5 {
				t.Fatalf("after re-anchoring: got (%v, %v)", diff, ok)
			}
			if _, ok := last.Residual(first, key); ok != tc.known {
				t.Fatalf("comparison from first anchor: known = %v", ok)
			}
		})
	}
}

func TestClockDefinitionAndMeasuredOnly(t *testing.T) {
	f := fixtures(t)
	raw := f["world_definition"]["world_model"].(object)
	var leaf object
	for _, node := range raw["fields"].([]any) {
		group := node.(object)
		if group["name"] == "mission" {
			leaf = group["children"].([]any)[0].(object)
		}
	}
	for _, bad := range []any{nil, -1.0, "1"} {
		leaf["tolerance"] = bad
		if Normalize(raw) != nil {
			t.Fatal(bad)
		}
	}
	delete(leaf, "tolerance")
	d := Normalize(raw)
	if d == nil {
		t.Fatal("missing optional tolerance")
	}
	store := New(Scope{Instance: "C"}, d)
	if store.Apply(f["world_snapshot"]) {
		t.Fatal("baseline")
	}
	key := Key{Field: "mission.elapsed_s"}
	now := time.Unix(500, 0)
	mapping := ClockMapping{Scope: store.scope, Observed: now}
	if got := store.ReadClock(key, now, &mapping); got.Usable || !got.HasMeasurement {
		t.Fatal(got)
	}
	if store.Apply(f["world_delta"]) || store.Apply(f["world_unconfirmed_rate"]) {
		t.Fatal("unknown rate rejected")
	}
	if got := store.ReadClock(key, now, nil); got.Measured != 3601 || got.Usable || !got.HasMeasurement {
		t.Fatal(got)
	}
	if !store.Apply(object{"type": "world_delta", "version": 15., "base": 14.}) || store.ReadClock(key, now, nil).HasMeasurement {
		t.Fatal("gap retained clock")
	}
}
