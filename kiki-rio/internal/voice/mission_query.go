package voice

import (
	"encoding/json"
	"math"
	"strings"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/corewire"
	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

// A trusted clock binds the invocation instant and observation to one time domain.
type missionClockReader func() (time.Time, *worldmodel.ClockMapping)

const clockQuery = "query_mission_time"
const clockPrefix = clockQuery + "."

// A supervised provider already arbitrates writes on its own transport.
// Reentering its grant would lock the same mutex twice. For a separate
// source, retain its exact connection as well as its enrollment grant.
func (r *attachedCoreRelay) clockResultGate(owner *integrationDCSConn) func(func() bool) bool {
	source, admit, revoked, enrollment := r.source, r.admit, r.revoked, r.binding.enrollment
	if owner != nil && supervisedVoiceOwner(source) == owner {
		return nil
	}
	return func(write func() bool) bool {
		release := func() bool {
			return !pairingRevoked(source) && !relayRevoked(revoked) && !relayRevoked(enrollment) && write()
		}
		if admit == nil {
			return release()
		}
		return admit(release)
	}
}

// Registration declares one closed, read-only projection. A tool alias never
// selects a field. Only the capability id from this publication can do that.
var clockFields = [...]struct{ key, kind, unit, source string }{
	{"elapsed", "clock", "s", "mission.elapsed_s"},
	{"local", "string", "HH:MM:SS", "mission.local.time"},
	{"local_date", "string", "YYYY-MM-DD", "mission.local.date"},
	{"zulu", "string", "HH:MM:SS", "mission.utc.time"},
	{"zulu_date", "string", "YYYY-MM-DD", "mission.utc.date"},
	{"phase", "number", "s", "mission.local.time"},
	{"coverage", "string", "unitless", "mission_clock"},
}

func validClockRegistration(def *worldmodel.Definition, body object) bool {
	count := 0
	for name := range def.Fields {
		if strings.HasPrefix(name, clockPrefix) {
			count++
		}
	}
	if count == 0 {
		return true
	}
	activity, _ := body["activity_definition"].(object)
	if count != len(clockFields) || activity["activity_id"] != "dcs" {
		return false
	}
	for _, spec := range clockFields {
		field := def.Fields[clockPrefix+spec.key]
		if field.Targeted || field.Kind != spec.kind || field.Unit != spec.unit || field.Source != spec.source || spec.kind == "clock" && !field.Linear {
			return false
		}
	}
	tools, _ := body["capabilities"].([]any)
	for _, raw := range tools {
		d, _ := raw.(object)
		if d["id"] == clockQuery {
			tool, _ := d["tool"].(object)
			params, _ := tool["parameters"].(object)
			props, ok := params["properties"].(object)
			return ok && len(props) == 0 && d["readOnly"] == true && (d["purpose"] == nil || d["purpose"] == "mission_time")
		}
	}
	return false
}

// Core expires measurements after two seconds (SOURCE_STALE_AFTER_SECS).
// A matching proof cannot extend that interval across a silent connection.
const clockSourceLifetime = 2 * time.Second

func (r *attachedCoreRelay) localClock(d object, now time.Time, mapping *worldmodel.ClockMapping, budget float64) object {
	if r.world == nil || d["id"] != clockQuery || d["readOnly"] != true || d["purpose"] != nil && d["purpose"] != "mission_time" {
		return nil
	}
	v, ok := r.world.Read(0)
	if !ok || v.Scope != (worldmodel.Scope{Provider: r.state.provider, Instance: r.state.current.instance, Activity: "dcs", Context: r.scope, Revision: r.definition.revision, Publication: r.state.current.id}) {
		return nil
	}
	key := worldmodel.Key{Field: clockPrefix + "elapsed"}
	anchor := v.Rows[key]
	if anchor.Changed == 0 || anchor.Proof != r.validity["mission_clock"] {
		return nil
	}
	var coverage string
	if json.Unmarshal([]byte(v.Rows[worldmodel.Key{Field: clockPrefix + "coverage"}].Value), &coverage) != nil || len(coverage) != 5 {
		return nil
	}
	data := object{}
	var phase *float64
	for i, spec := range clockFields {
		row := v.Rows[worldmodel.Key{Field: clockPrefix + spec.key}]
		if row.Changed != anchor.Changed || row.AtMS != anchor.AtMS || row.Proof != anchor.Proof {
			return nil
		}
		switch spec.key {
		case "coverage":
			continue
		case "phase":
			if json.Unmarshal([]byte(row.Value), &phase) != nil {
				return nil
			}
			continue
		}
		if row.Value == "null" {
			if coverage[i] != '-' && coverage != "xxxxx" {
				return nil
			}
			continue
		}
		if coverage[i] != '+' {
			return nil
		}
		if spec.key != "elapsed" {
			var value string
			if json.Unmarshal([]byte(row.Value), &value) != nil {
				return nil
			}
			data[spec.key] = value
		}
	}
	status := "partial"
	switch coverage {
	case "xxxxx":
		status = "stale"
	case "-----":
		status = "unavailable"
	case "+++++":
		status = "current"
	}
	if coverage[0] == '+' {
		if mapping == nil || mapping.Scope != v.Scope || mapping.AtMS != anchor.AtMS ||
			mapping.Observed.IsZero() || now.Before(mapping.Observed) || mapping.Uncertainty < 0 ||
			now.Sub(mapping.Observed) > clockSourceLifetime-mapping.Uncertainty {
			return nil
		}
		projection := v.ProjectClock(key, now, mapping, budget)
		if !projection.HasMeasurement {
			return nil
		}
		data["elapsed"] = projection.Measured
		var pair []*float64
		if json.Unmarshal([]byte(anchor.Value), &pair) != nil || len(pair) != 2 {
			return nil
		}
		if pair[1] != nil {
			if !projection.Usable || !advanceCalendar(data, phase, projection.Estimate-projection.Measured, projection.ErrorBound) {
				return nil
			}
			data["elapsed"] = projection.Estimate
		}
	} else if len(data) > 0 {
		return nil
	}
	result := object{"status": status, "data": data}
	if !corewire.ValidQueryResult(d, result) {
		return nil
	}
	return object{"data": result, "observation": object{"context_scope_id": v.Scope.Context, "dependencies": object{"mission_clock": anchor.Proof}}}
}

// Shift Core-qualified bases independently. A missing date stays missing.
func advanceCalendar(data object, phase *float64, delta, bound float64) bool {
	for _, zone := range []string{"local", "zulu"} {
		value, ok := data[zone].(string)
		date, dated := data[zone+"_date"].(string)
		if !ok {
			if dated {
				return false
			}
			continue
		}
		if phase == nil || *phase < 0 || *phase >= 1 || math.Abs(delta)+bound > float64(math.MaxInt64/int64(time.Second)) {
			return false
		}
		layout := "15:04:05"
		if dated {
			layout = time.DateOnly + " " + layout
			value = date + " " + value
		}
		base, err := time.Parse(layout, value)
		if err != nil {
			return false
		}
		shift := func(offset float64) time.Time {
			return base.Add(time.Duration(math.Floor(*phase+delta+offset)) * time.Second)
		}
		if dated {
			if shift(-bound).Format(time.DateOnly) != shift(bound).Format(time.DateOnly) {
				return false
			}
			data[zone+"_date"] = shift(0).Format(time.DateOnly)
		}
		data[zone] = shift(0).Format(time.TimeOnly)
	}
	return true
}
