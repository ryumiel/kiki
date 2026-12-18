package worldmodel

import (
	"encoding/json"
	"math"
	"os"
	"sync"
	"testing"
)

func fixtures(t *testing.T) map[string]object {
	t.Helper()
	data, err := os.ReadFile("../../../contracts/fixtures/rio-shared-conversation-v1.json")
	if err != nil {
		t.Fatal(err)
	}
	var f struct {
		Cases []struct {
			ID      string
			Message object
		} `json:"wire_cases"`
	}
	if err := json.Unmarshal(data, &f); err != nil {
		t.Fatal(err)
	}
	out := map[string]object{}
	for _, c := range f.Cases {
		out[c.ID] = c.Message
	}
	return out
}

func TestNormalize(t *testing.T) {
	raw := fixtures(t)["world_definition"]["world_model"].(object)
	for _, hz := range []any{nil, 0., -1., math.NaN(), math.Inf(1)} {
		raw["max_delta_hz"] = hz
		if Normalize(raw) != nil {
			t.Fatal(hz)
		}
	}
	delete(raw, "max_delta_hz")
	if Normalize(raw) != nil {
		t.Fatal("missing rate")
	}
	raw["max_delta_hz"] = 5.
	delete(raw, "context")
	delete(raw, "channel_roster")
	leaf := object{"name": "altitude", "kind": "number", "unit": "ft", "description": "Planned altitude", "targeted": false}
	route := object{"name": "route", "children": []any{leaf}}
	flight := raw["fields"].([]any)[4]
	for _, nodes := range [][]any{{flight, route}, {route, flight}} {
		raw["fields"] = nodes
		d := Normalize(raw)
		if d == nil || len(d.Fields) != 2 || d.Fields["flight.altitude"] != (Field{Kind: "number", Unit: "ft", Description: "Current altitude"}) || d.Fields["route.altitude"].Description != "Planned altitude" {
			t.Fatal(d)
		}
	}
	for _, nodes := range [][]any{{flight, flight}, {object{"name": "a.b", "children": []any{leaf}}}, {object{"name": "", "children": []any{leaf}}}, {object{"name": "group", "kind": "number", "children": []any{leaf}}}} {
		raw["fields"] = nodes
		if Normalize(raw) != nil {
			t.Fatal(nodes)
		}
	}
}
func TestChannelRosterReplacement(t *testing.T) {
	f := fixtures(t)
	d := Normalize(f["world_definition"]["world_model"])
	a, b := New(Scope{Provider: "a"}, d), New(Scope{Provider: "b"}, d)
	initial, delta := f["world_snapshot"], f["world_delta"]
	if a.Apply(initial) || b.Apply(initial) || a.Apply(delta) {
		t.Fatal("invalid fixture")
	}
	one, two := Key{"radio.recipients", "1"}, Key{"radio.recipients", "2"}
	before, _ := b.Read(0)
	changed, _ := a.Read(0)
	if before.Rows[one].Value != `[["A","tower"],["B","crew"]]` || changed.Rows[one].Value != `[["B","crew"],["C","tower"]]` || changed.Rows[two] != before.Rows[two] {
		t.Fatal("channel or publication leaked")
	}
	for i, value := range []any{[]any{}, nil} {
		delta["base"], delta["version"] = float64(12+i), float64(13+i)
		delta["rows"] = []any{[]any{one.Field, one.Target, value, 50., "panel", true}}
		if a.Apply(delta) {
			t.Fatal("rejected observation")
		}
		v, _ := a.Read(0)
		if v.Rows[one].Value != []string{"[]", "null"}[i] || v.Rows[two] != before.Rows[two] {
			t.Fatal(v)
		}
	}
	delta["base"], delta["version"] = 14., 15.
	delta["rows"] = []any{}
	delta["deleted"] = []any{[]any{one.Field, one.Target}}
	if a.Apply(delta) {
		t.Fatal("deletion")
	}
	v, _ := a.Read(0)
	if _, ok := v.Rows[one]; ok || v.Deleted[one] != 15 || v.Rows[two] != before.Rows[two] {
		t.Fatal(v)
	}
	initial["version"] = 16.
	if a.Apply(initial) {
		t.Fatal("recovery")
	}
	v, _ = a.Read(0)
	if v.Rows[one].Value != before.Rows[one].Value || len(v.Deleted) != 0 {
		t.Fatal(v)
	}
}

func TestScopedReplay(t *testing.T) {
	f := fixtures(t)
	d := Normalize(f["world_definition"]["world_model"])
	a, b := New(Scope{}, d), New(Scope{}, d)
	base, delta := f["world_snapshot"], f["world_delta"]
	for _, s := range []*Store{a, b} {
		if s.Apply(base) {
			t.Fatal("baseline")
		}
	}
	first, ok := a.Read(0)
	if !ok || len(first.Rows) != len(base["rows"].([]any)) {
		t.Fatal(first)
	}
	eta := Key{"destination.eta", "A"}
	name := Key{"destination.name", "A"}
	if a.Apply(delta) || a.Apply(delta) || a.Apply(base) {
		t.Fatal("reordered replay")
	}
	after, _ := a.Read(10)
	if after.Rows[eta] != first.Rows[eta] || after.Rows[Key{"fuel", ""}].Value != "null" || after.Rows[Key{"destination.eta", "B"}].Value != "6" {
		t.Fatal(after)
	}
	delta["version"] = 14.
	delta["base"] = 13.
	if !a.Apply(delta) {
		t.Fatal("gap")
	}
	delta["base"] = 12.
	a.Apply(delta)
	if _, ok := a.Read(0); ok {
		t.Fatal("late repair")
	}
	base["version"] = 15.
	base["complete"] = false
	if !a.Apply(base) {
		t.Fatal("truncated")
	}
	base["complete"] = true
	if a.Apply(base) {
		t.Fatal("recovery")
	}
	delta["base"] = 15.
	delta["version"] = 16.
	delta["deleted"] = []any{[]any{name.Field, name.Target}}
	delta["rows"] = []any{[]any{name.Field, name.Target, "Port", 90., "nav1", true}, []any{eta.Field, eta.Target, 4., 90., "nav1", true}}
	if a.Apply(delta) {
		t.Fatal("coalesced recovery")
	}
	for range 2 {
		view, ok := a.Read(15)
		if !ok || view.Deleted[name] != 16 || view.Deleted[eta] != 0 || view.Rows[eta].Broken != 16 || view.Rows[name].Value != first.Rows[name].Value {
			t.Fatal(view)
		}
		delete(view.Rows, name)
	}
	base["version"] = 17.
	var subset []any
	for _, r := range base["rows"].([]any) {
		if r.([]any)[1] != "A" {
			subset = append(subset, r)
		}
	}
	base["rows"] = subset
	if a.Apply(base) {
		t.Fatal("complete replacement")
	}
	view, _ := a.Read(16)
	other, _ := b.Read(0)
	if view.Rows[eta].Changed != 0 || other.Rows[eta] != first.Rows[eta] || first.Rows[eta].AtMS != 0 {
		t.Fatal("scope leak")
	}
	delta["base"] = 17.
	delta["version"] = 18.
	delta["rows"] = []any{[]any{"flight.altitude", nil, "950", 90., "lua1", false}}
	if !a.Apply(delta) {
		t.Fatal("type mismatch")
	}
	if _, ok := a.Read(0); ok {
		t.Fatal("invalid batch still usable")
	}
	b.Retire()
	b.Apply(base)
	if _, ok := b.Read(0); ok {
		t.Fatal("retired")
	}
}

func TestConditionObservationChanges(t *testing.T) {
	f := fixtures(t)
	d := Normalize(f["world_definition"]["world_model"])
	s := New(Scope{}, d)
	for _, id := range []string{"world_snapshot", "world_delta", "world_unconfirmed_rate"} {
		if s.Apply(f[id]) {
			t.Fatal(id)
		}
	}
	before, ok := s.Read(0)
	fuel := Key{"fuel", ""}
	if !ok || before.Rows[fuel].Value != "null" || d.Fields["fuel"].Unit != "lb" || d.Fields["destination.eta"].Unit != "min" {
		t.Fatal(before)
	}
	if s.Apply(f["world_condition_changes"]) {
		t.Fatal("unexpected resync")
	}
	v, ok := s.Read(before.Version)
	if !ok || v.Rows[fuel] != (Sample{"0", 600, "lua3", 14, 14}) ||
		v.Rows[Key{"warning", "W"}] != (Sample{"true", 600, "panel2", 14, 14}) {
		t.Fatal(v)
	}
	etaB := Key{"destination.eta", "B"}
	if v.Rows[Key{"selected", ""}].Value != `"B"` || v.Rows[Key{"destination.eta", "A"}].Value != "null" ||
		v.Rows[etaB] != before.Rows[etaB] || len(v.Deleted) != 0 {
		t.Fatal(v)
	}
	for _, id := range []string{"A", "B"} {
		name := Key{"destination.name", id}
		if v.Rows[name].Value != `"Port"` || v.Rows[name] != before.Rows[name] {
			t.Fatal(v.Rows[name])
		}
	}
}

func TestIndependentReaders(t *testing.T) {
	f := fixtures(t)
	s := New(Scope{}, Normalize(f["world_definition"]["world_model"]))
	s.Apply(f["world_snapshot"])
	var wg sync.WaitGroup
	for range 2 {
		wg.Go(func() {
			for range 500 {
				v, ok := s.Read(0)
				r := v.Rows[Key{"flight.altitude", ""}]
				if !ok || r.Changed != v.Version || r.Changed > 10 && r.AtMS != v.Version {
					t.Error("mixed sample")
					return
				}
			}
		})
	}
	delta := f["world_delta"]
	for n := 11.; n <= 200.; n++ {
		delta["base"] = n - 1
		delta["version"] = n
		delta["rows"] = []any{[]any{"flight.altitude", nil, n, n, "lua1", false}}
		if s.Apply(delta) {
			t.Fatal(n)
		}
	}
	wg.Wait()
}
