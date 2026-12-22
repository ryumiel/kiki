package voice

import (
	"encoding/json"
	"math"
	"strings"

	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

// The DCS Activity declares these leaves. A similarly named field from a
// different source or in another unit cannot stand in for this observation.
var dcsConditionFields = map[string]worldmodel.Field{
	"fuel":                 {Kind: "number", Unit: "lb", Source: "DCS Lua"},
	"selected":             {Kind: "string", Unit: "unitless", Source: "DCS-BIOS"},
	"destination.name":     {Kind: "string", Unit: "unitless", Targeted: true, Source: "DCS navigation"},
	"destination.eta":      {Kind: "number", Unit: "min", Targeted: true, Source: "DCS navigation and ownship"},
	"destination.complete": {Kind: "boolean", Unit: "unitless", Targeted: true, Source: "DCS navigation"},
	"warning":              {Kind: "boolean", Unit: "unitless", Targeted: true, Source: "DCS-BIOS"},
}

type conditionValue[T any] struct {
	Value        T
	Valid, Break bool
	Sample       worldmodel.Sample
}
type destinationInput struct {
	Name    conditionValue[string]
	Seconds conditionValue[float64]
}
type conditionCursor struct {
	Publication                 worldmodel.Scope
	Mission, Generation, Player string
	Version                     uint64
}
type conditionInputs struct {
	Cursor              conditionCursor
	SameScope, Baseline bool
	FuelLB              conditionValue[float64]
	FuelSource          string
	Selected            conditionValue[string]
	Destinations        map[string]destinationInput
	Warnings            map[string]conditionValue[bool]
	Removed             map[string]bool
}

func conditionSample[T any](s worldmodel.Sample, since uint64, baseline bool) conditionValue[T] {
	v := conditionValue[T]{Sample: s, Break: baseline || s.Broken > since}
	v.Valid = s.Proof != "unavailable" && s.Value != "" && s.Value != "null" && json.Unmarshal([]byte(s.Value), &v.Value) == nil
	return v
}

// One reader per verified owner and voice operation. Read after each applied
// batch, before another Snapshot can replace membership evidence. On a gap
// retain only the cursor and watched IDs until a fresh cut is available.
func readConditionInputs(store *worldmodel.Store, prev conditionCursor, watched []string) (conditionInputs, bool) {
	if store == nil {
		return conditionInputs{}, false
	}
	v, ready := store.Read(prev.Version)
	// Versions are local to a publication. A replacement can already have
	// deletions below the previous cursor, even for the same pilot and mission.
	if ready && prev.Version != 0 && prev.Publication != v.Scope {
		v, ready = store.Read(0)
	}
	if !ready {
		return conditionInputs{}, false
	}
	d := v.Definition
	if !supportsConditions(&d) {
		return conditionInputs{}, false
	}
	return projectConditions(v, prev, watched), true
}

func supportsConditions(d *worldmodel.Definition) bool {
	for path, want := range dcsConditionFields {
		f := d.Fields[path]
		if f.Kind != want.Kind || f.Unit != want.Unit || f.Targeted != want.Targeted || f.Source != want.Source {
			return false
		}
	}
	return true
}

func projectConditions(v worldmodel.View, prev conditionCursor, watched []string) conditionInputs {
	d := v.Definition
	same := prev.Version != 0 && prev.Publication.Instance == v.Scope.Instance && prev.Publication.Activity == v.Scope.Activity &&
		prev.Mission == d.Mission && prev.Generation == d.Generation && prev.Player == d.Player
	since := uint64(0)
	if same && prev.Publication == v.Scope {
		since = prev.Version
	}
	baseline := v.Baseline > since
	out := conditionInputs{
		Cursor:       conditionCursor{v.Scope, d.Mission, d.Generation, d.Player, v.Version},
		SameScope:    same,
		Baseline:     baseline,
		FuelSource:   d.Fields["fuel"].Source,
		Destinations: map[string]destinationInput{},
		Warnings:     map[string]conditionValue[bool]{},
		Removed:      map[string]bool{},
	}
	for k, s := range v.Rows {
		switch k.Field {
		case "fuel":
			out.FuelLB = conditionSample[float64](s, since, baseline)
			if out.FuelLB.Value < 0 {
				out.FuelLB.Valid = false
			}
		case "selected":
			out.Selected = conditionSample[string](s, since, baseline)
		case "warning":
			out.Warnings[k.Target] = conditionSample[bool](s, since, baseline)
		case "destination.name":
			name := conditionSample[string](s, since, baseline)
			eta := conditionSample[float64](v.Rows[worldmodel.Key{Field: "destination.eta", Target: k.Target}], since, baseline)
			eta.Value *= 60
			if !name.Valid || eta.Value < 0 || math.IsInf(eta.Value, 0) {
				eta.Valid = false
			}
			out.Destinations[k.Target] = destinationInput{name, eta}
		}
	}
	if same {
		for k, version := range v.Deleted {
			if k.Field == "destination.name" && version > since {
				out.Removed[k.Target] = true
			}
		}
		if baseline {
			for _, id := range watched {
				if _, present := out.Destinations[id]; !present && completeDestinationFamily(v, id) {
					out.Removed[id] = true
				}
			}
		}
	}
	return out
}

func completeDestinationFamily(v worldmodel.View, id string) bool {
	prefix, _, _ := strings.Cut(id, ":")
	var family string
	switch prefix {
	case "route":
		family = "ownship_route"
	case "airfield":
		family = "terrain_airfield"
	default:
		return false
	}
	row := v.Rows[worldmodel.Key{Field: "destination.complete", Target: family}]
	return row.Changed == v.Baseline && row.Value == "true" && row.Proof != "unavailable"
}
