package worldmodel

import (
	"encoding/json"
	"math"
	"time"
)

// ClockMapping relates this producer instant to the reader's monotonic clock.
// Uncertainty includes any unaccounted queue, transit, drift and rounding.
type ClockMapping struct {
	Scope       Scope
	AtMS        uint64
	Observed    time.Time
	Uncertainty time.Duration
}

// Projection preserves the measurement even when timing evidence cannot support an estimate.
// Usable qualifies Estimate. Bounded qualifies the combined ErrorBound at the stated rate.
type Projection struct {
	Sample         Sample
	Measured       float64
	HasMeasurement bool
	Estimate       float64
	ErrorBound     float64
	Bounded        bool
	Usable         bool
}

// ReadClock requires a ready store. Mapping must refer to the exact observation.
// A missing rate, tolerance or time mapping still permits a measured read.
func (s *Store) ReadClock(key Key, now time.Time, mapping *ClockMapping) Projection {
	s.mu.RLock()
	defer s.mu.RUnlock()
	if !s.ready {
		return Projection{}
	}
	field := s.definition.Fields[key.Field]
	if field.Kind != "clock" {
		return Projection{}
	}
	if !field.Linear {
		mapping = nil
	}
	return project(s.view.Rows[key], s.scope, now, mapping, field.Tolerance)
}

// ProjectClock uses a single immutable cut for compound reads. The reader's
// budget is independent of corrections suppressed by the publisher.
func (v View) ProjectClock(key Key, now time.Time, mapping *ClockMapping, budget float64) Projection {
	field := v.Definition.Fields[key.Field]
	if field.Kind != "clock" || !field.Linear {
		return Projection{}
	}
	return projectWithin(v.Rows[key], v.Scope, now, mapping, field.Tolerance, budget)
}

// Project from the original sample on each read. A timing bound is not a
// measured residual against a subsequent producer capture.
func project(sample Sample, scope Scope, now time.Time, mapping *ClockMapping, tolerance float64) Projection {
	return projectWithin(sample, scope, now, mapping, tolerance, tolerance)
}

func projectWithin(sample Sample, scope Scope, now time.Time, mapping *ClockMapping, tolerance, budget float64) Projection {
	result := Projection{Sample: sample}
	var pair []*float64
	if json.Unmarshal([]byte(sample.Value), &pair) != nil || len(pair) != 2 || pair[0] == nil {
		return result
	}
	result.Measured, result.HasMeasurement = *pair[0], true
	if pair[1] == nil || mapping == nil || mapping.Scope != scope || mapping.AtMS != sample.AtMS || mapping.Observed.IsZero() || mapping.Uncertainty < 0 || now.Before(mapping.Observed) {
		return result
	}
	age := now.Sub(mapping.Observed)
	if age == time.Duration(math.MaxInt64) {
		return result
	}
	rate := *pair[1]
	// The sender may suppress any residual up to and including tolerance.
	// Receipt alone cannot prove a smaller residual at the requested instant.
	timing := math.Abs(rate) * mapping.Uncertainty.Seconds()
	bound := tolerance + timing
	estimate := result.Measured + rate*age.Seconds()
	if math.IsInf(bound, 0) || math.IsInf(estimate, 0) {
		return result
	}
	result.ErrorBound, result.Bounded = bound, true
	if timing <= budget-tolerance && !math.IsInf(budget, 0) {
		result.Estimate, result.Usable = estimate, true
	}
	return result
}

// SameMission compares verified run identity. A seat change replaces the publication even when the mission is unchanged.
// An instance change cannot establish that a mission ended or continued.
func (v View) SameMission(other View) (same, known bool) {
	a, b := v.Definition, other.Definition
	if v.Scope.Instance == "" || v.Scope.Instance != other.Scope.Instance || a.Mission == "" || b.Mission == "" || a.Generation == "" || b.Generation == "" {
		return false, false
	}
	return a.Mission == b.Mission && a.Generation == b.Generation, true
}

// Keep rate continuity separate from the proof breaks used by other readers.
type clockInterval struct {
	rate  float64
	since uint64
}

func (v View) observeClock(key Key, value any) {
	// Store.Apply already validated the measurement and optional rate.
	if value == nil {
		delete(v.clockIntervals, key)
		return
	}
	rate, known := value.([]any)[1].(float64)
	if !known {
		delete(v.clockIntervals, key)
	} else if interval, ok := v.clockIntervals[key]; !ok || interval.rate != rate {
		v.clockIntervals[key] = clockInterval{rate: rate, since: v.Version}
	}
}

// Residual compares two observations in the same producer time domain.
// Every intervening observation must have the same known rate.
// It never uses a reader's delay bound as a measured error.
func (v View) Residual(previous View, key Key) (float64, bool) {
	before, after := previous.Rows[key], v.Rows[key]
	if v.Scope != previous.Scope || v.Baseline != previous.Baseline || v.Definition.Fields[key.Field].Kind != "clock" ||
		before.Changed == 0 || after.Changed <= before.Changed || after.Broken > previous.Version || before.Proof != after.Proof || after.AtMS < before.AtMS ||
		v.clockIntervals[key].since > previous.Version {
		return 0, false
	}
	var a, b []*float64
	if json.Unmarshal([]byte(before.Value), &a) != nil || json.Unmarshal([]byte(after.Value), &b) != nil ||
		len(a) != 2 || len(b) != 2 || a[0] == nil || a[1] == nil || b[0] == nil || b[1] == nil || *a[1] != *b[1] {
		return 0, false
	}
	diff := *b[0] - (*a[0] + *a[1]*(float64(after.AtMS-before.AtMS)/1000))
	if math.IsInf(diff, 0) || math.IsNaN(diff) {
		return 0, false
	}
	return diff, true
}
