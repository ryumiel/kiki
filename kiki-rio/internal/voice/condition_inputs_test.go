package voice

import (
	"fmt"
	"maps"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

func conditionRow(field string, target, value any) any {
	return []any{field, target, value, 1.0, "source:1", false}
}

func conditionStore(t testing.TB, player, generation string, coverage any, rows ...any) *worldmodel.Store {
	t.Helper()
	d := worldmodel.Definition{Fields: maps.Clone(dcsConditionFields), Mission: "m", Generation: generation, Player: player}
	s := worldmodel.New(worldmodel.Scope{Provider: player + generation, Instance: "core", Activity: "DCS", Publication: 1}, &d)
	all := []any{conditionRow("fuel", nil, 0.0), conditionRow("selected", nil, nil), conditionRow("destination.complete", "ownship_route", coverage)}
	if s.Apply(object{"type": worldSnapshot, "version": 1.0, "complete": true, "rows": append(all, rows...)}) {
		t.Fatal("snapshot")
	}
	return s
}

func conditionDelta(t testing.TB, s *worldmodel.Store, base float64, deleted []any, rows ...any) {
	t.Helper()
	if s.Apply(object{"type": worldDelta, "base": base, "version": base + 1, "deleted": deleted, "rows": rows}) {
		t.Fatal("delta")
	}
}

func TestConditionInputs(t *testing.T) {
	const a, b = "route:A", "route:B"
	s := conditionStore(t, "seat", "1", true,
		conditionRow("destination.name", a, "Port"), conditionRow("destination.eta", a, 5.125),
		conditionRow("destination.name", b, "Port"), conditionRow("destination.eta", b, nil),
		conditionRow("warning", "W", false), conditionRow("warning", "X", false))
	first, ok := readConditionInputs(s, conditionCursor{}, nil)
	if !ok || first.Selected.Valid || !first.Destinations[b].Name.Valid || first.Destinations[b].Seconds.Valid || first.Destinations[a].Seconds.Value != 307.5 || !first.FuelLB.Valid || first.FuelLB.Value != 0 {
		t.Fatal(first)
	}
	conditionDelta(t, s, 1, nil, conditionRow("warning", "W", nil), conditionRow("selected", nil, a))
	conditionDelta(t, s, 2, nil, conditionRow("warning", "W", true), conditionRow("warning", "X", true),
		conditionRow("selected", nil, b), conditionRow("fuel", nil, nil), conditionRow("destination.eta", b, 3.0))
	next, ok := readConditionInputs(s, first.Cursor, []string{a})
	w, x := next.Warnings["W"], next.Warnings["X"]
	if !ok || !w.Valid || !w.Value || !w.Break || !x.Valid || !x.Value || x.Break || next.FuelLB.Valid ||
		next.Selected.Value != b || next.Destinations[b].Seconds.Value != 180 || next.Destinations[a].Seconds.Sample != first.Destinations[a].Seconds.Sample || len(next.Removed) != 0 {
		t.Fatal(next)
	}
	conditionDelta(t, s, 3, []any{[]any{"destination.name", a}, []any{"destination.eta", a}},
		conditionRow("destination.name", a, "New"), conditionRow("destination.eta", a, 4.0))
	returned, ok := readConditionInputs(s, next.Cursor, []string{a})
	if !ok || !returned.Removed[a] || returned.Destinations[a].Seconds.Value != 240 || returned.Warnings["W"].Break {
		t.Fatal(returned)
	}
	again, _ := readConditionInputs(s, returned.Cursor, []string{a})
	if again.Removed[a] {
		t.Fatal("repeated removal")
	}
	lagging, ok := readConditionInputs(s, first.Cursor, nil)
	if !ok || !lagging.Removed[a] || lagging.Destinations[a].Name.Value != "New" {
		t.Fatal("independent reader missed reinsertion", lagging)
	}
}

func BenchmarkConditionInputsConsumed(b *testing.B) {
	for _, count := range []int{0, 1024} {
		b.Run(fmt.Sprintf("deleted=%d", count), func(b *testing.B) {
			s := conditionStore(b, "seat", "1", true)
			deleted := make([]any, count)
			for i := range deleted {
				deleted[i] = []any{"destination.name", fmt.Sprintf("route:%d", i)}
			}
			conditionDelta(b, s, 1, deleted)
			first, ok := readConditionInputs(s, conditionCursor{}, nil)
			if !ok {
				b.Fatal("initial read")
			}
			for b.Loop() {
				got, ok := readConditionInputs(s, first.Cursor, nil)
				if !ok || len(got.Removed) != 0 {
					b.Fatal("consumed history", got)
				}
			}
		})
	}
}

func TestConditionRecoveryLowerPublicationVersions(t *testing.T) {
	const id = "route:A"
	old := conditionStore(t, "seat", "1", true, conditionRow("destination.name", id, "Port"))
	conditionDelta(t, old, 1, nil)
	conditionDelta(t, old, 2, nil)
	first, ok := readConditionInputs(old, conditionCursor{}, nil)
	if !ok || first.Cursor.Version != 3 {
		t.Fatal(first)
	}
	first.Cursor.Publication.Provider = "prior attachment"
	replacement := conditionStore(t, "seat", "1", false, conditionRow("destination.name", id, "Port"))
	conditionDelta(t, replacement, 1, []any{[]any{"destination.name", id}}, conditionRow("destination.name", id, "New"))
	got, ok := readConditionInputs(replacement, first.Cursor, []string{id})
	if !ok || !got.SameScope || !got.Baseline || !got.Removed[id] || got.Destinations[id].Name.Value != "New" {
		t.Fatal(got)
	}
	again, ok := readConditionInputs(replacement, got.Cursor, []string{id})
	if !ok || again.Baseline || again.Removed[id] {
		t.Fatal(again)
	}
}

func TestConditionRecovery(t *testing.T) {
	const a = "route:A"
	ids := []string{a, "airfield:B", "steer:C"}
	s := conditionStore(t, "seat", "1", true, conditionRow("destination.name", a, "Port"))
	first, _ := readConditionInputs(s, conditionCursor{}, nil)
	if !s.Apply(object{"type": worldDelta, "base": 2.0, "version": 3.0}) {
		t.Fatal("gap")
	}
	if _, ok := readConditionInputs(s, first.Cursor, ids); ok {
		t.Fatal("stale cut")
	}
	for _, tc := range []struct {
		player, generation string
		coverage           any
		same, removed      bool
	}{
		{"seat", "1", true, true, true}, {"seat", "1", nil, true, false}, {"seat", "1", false, true, false},
		{"other", "1", true, false, false}, {"seat", "2", true, false, false},
	} {
		recovered := conditionStore(t, tc.player, tc.generation, tc.coverage)
		cursor := first.Cursor
		cursor.Publication.Provider = "prior attachment"
		got, ok := readConditionInputs(recovered, cursor, ids)
		if !ok || !got.Baseline || got.SameScope != tc.same || got.Removed[a] != tc.removed || got.Removed[ids[1]] || got.Removed[ids[2]] {
			t.Fatal(tc, got)
		}
	}
}

func TestConditionInputsRejectWrongUnits(t *testing.T) {
	fields := maps.Clone(dcsConditionFields)
	f := fields["fuel"]
	f.Unit = "kg"
	fields["fuel"] = f
	s := worldmodel.New(worldmodel.Scope{}, &worldmodel.Definition{Fields: fields})
	if s.Apply(object{"type": worldSnapshot, "version": 1.0, "complete": true, "rows": []any{
		conditionRow("fuel", nil, 10.0), conditionRow("selected", nil, nil),
	}}) {
		t.Fatal("snapshot")
	}
	if _, ok := readConditionInputs(s, conditionCursor{}, nil); ok {
		t.Fatal("interpreted kilograms as pounds")
	}
}
