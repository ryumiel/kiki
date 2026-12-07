package voice

import (
	"context"
	_ "embed"
	"encoding/json"
	"errors"
	"net/http"
	"slices"
	"strings"
)

// Provider parameters project the existing Core context query definitions.
//
//go:embed dcs_query_tools.json
var dcsQueryToolJSON []byte

var ownedDCSReadTools = func() []object {
	var tools []object
	if err := json.Unmarshal(dcsQueryToolJSON, &tools); err != nil {
		panic(err)
	}
	return slices.Concat(dcsReadTools[:1], tools)
}()

type dcsQueryResult struct {
	Version     int         `json:"version"`
	CallID      string      `json:"call_id"`
	Binding     coreBinding `json:"binding"`
	Observation string      `json:"observation_id"`
	Status      string      `json:"status"`
	Data        object      `json:"data"`
	Limitations []string    `json:"limitations"`
	Omitted     int         `json:"omitted_count"`
	NextCursor  *string     `json:"next_cursor"`
}

func ownedDCSQuery(name string, args object, state coreContext) object {
	var query object
	switch name {
	case "query_cockpit":
		if len(args) != 1 || args["select"] == nil || state.Aircraft == nil || state.Aircraft.ID == "" || state.Aircraft.Profile == "" {
			return nil
		}
		return object{"kind": "cockpit", "aircraft_id": state.Aircraft.ID, "profile_revision": state.Aircraft.Profile, "select": args["select"]}
	case "query_navigation":
		if len(args) != 2 || args["select"] == nil || args["reference_ids"] == nil {
			return nil
		}
		return object{"kind": "navigation", "select": args["select"], "reference_ids": args["reference_ids"]}
	case "query_radio_history":
		query = object{"kind": "radio", "scope": object{"current": true}, "sender_id": nil, "receiver_id": nil, "after_sequence": nil, "before_sequence": nil, "cursor": nil}
	case "query_mission":
		section, _ := args["section"].(string)
		cursor, hasCursor := args["cursor"]
		if len(args) != 2 || !hasCursor || !slices.Contains([]string{"summary", "briefing", "details"}, section) {
			return nil
		}
		if cursor != nil {
			value, ok := cursor.(string)
			if !ok || len(value) == 0 || len(value) > 512 || section == "summary" {
				return nil
			}
		}
		return object{"kind": "mission", "section": section, "cursor": cursor}
	default:
		return nil
	}
	for name, value := range args {
		if _, known := query[name]; !known || name == "kind" {
			return nil
		}
		query[name] = value
	}
	return query
}

func (t *dcsTurn) queryOwnedContext(ctx context.Context, call dcsToolCall, args object, state coreContext, pending **dcsObservation) object {
	query := ownedDCSQuery(call.Name, args, state)
	if query == nil {
		return dcsOutcome("rejected", "invalid_arguments")
	}
	var result dcsQueryResult
	err := t.route.readJSON(ctx, "/v1/context/query", object{"version": 1, "call_id": call.CallID, "binding": state.Binding, "query": query}, 32768, &result)
	if errors.Is(err, coreHTTPStatus(http.StatusBadRequest)) {
		return dcsOutcome("rejected", "invalid_arguments")
	}
	if errors.Is(err, coreHTTPStatus(http.StatusConflict)) || (err == nil && !state.Binding.matches(result.Binding)) {
		return dcsOutcome("unavailable", "context_changed")
	}
	if err != nil || result.Version != 1 || result.CallID != call.CallID || result.Observation == "" || !slices.Contains([]string{"ok", "partial", "no_match"}, result.Status) || result.Data["kind"] != query["kind"] {
		return dcsOutcome("unavailable", "core_query_unavailable")
	}
	observation, ok := qualifiedDCSQuery(state, query, result.Data, result.Status)
	if !ok {
		return dcsOutcome("unavailable", "core_query_unavailable")
	}
	*pending = &observation
	return object{"outcome": "observed", "observation_id": result.Observation, "status": result.Status, "data": result.Data,
		"limitations": result.Limitations, "omitted_count": result.Omitted, "next_cursor": result.NextCursor}
}

func qualifiedDCSQuery(state coreContext, query, result object, status string) (dcsObservation, bool) {
	observed := dcsObservation{ctx: state}
	switch query["kind"] {
	case "cockpit":
		observed.profile = true
		if readings, _ := result["readings"].([]any); len(readings) != 0 {
			observed.sources = append(observed.sources, "dcs_bios")
		}
	case "mission":
		observed.mission = true
		if result["mission_id"] != *state.Binding.Mission || result["reference_revision"] != float64(state.ReferenceRevision) {
			return observed, false
		}
	case "navigation":
		observed.references = query["select"] != "ownship"
		observed.lua = result["ownship"] != nil
		rows, _ := result["references"].([]any)
		ids := make(map[string]struct{}, len(rows))
		for _, value := range rows {
			row, ok := value.(map[string]any)
			if !ok || row["reference_revision"] != float64(state.ReferenceRevision) {
				return observed, false
			}
			source, _ := row["provenance"].(string)
			if !state.fresh(source) {
				return observed, false
			}
			if !slices.Contains(observed.sources, source) {
				observed.sources = append(observed.sources, source)
			}
			if id, ok := row["id"].(string); ok {
				ids[id] = struct{}{}
			}
		}
		geometry, _ := result["geometry"].([]any)
		for _, value := range geometry {
			row, _ := value.(map[string]any)
			id, _ := row["reference_id"].(string)
			if _, known := ids[id]; !known {
				return observed, false
			}
		}
		if observed.references && status == "no_match" && len(rows) == 0 && len(geometry) == 0 {
			requested, _ := query["reference_ids"].([]any)
			for _, family := range []struct{ prefix, source string }{
				{"route:", "ownship_route"}, {"bullseye:", "own_coalition_bullseye"}, {"airfield:", "terrain_airfield"},
			} {
				if len(requested) == 0 || slices.ContainsFunc(requested, func(id any) bool {
					text, _ := id.(string)
					return strings.HasPrefix(text, family.prefix)
				}) {
					observed.sources = append(observed.sources, family.source)
				}
			}
		}
	}
	return observed, observed.matches(state)
}

func qualifyRadioCoverage(result, page object, context coreContext) {
	if context.fresh("vaicom_events") {
		return
	}
	coverage, _ := page["coverage"].([]any)
	if !slices.Contains(coverage, any("source_unavailable")) {
		page["coverage"] = append(coverage, "source_unavailable")
	}
	result["status"] = "partial"
}

func qualifyOwnedRadio(result object, context coreContext) object {
	page, ok := result["data"].(object)
	if !ok {
		return dcsOutcome("unavailable", "core_query_unavailable")
	}
	limits, _ := result["limitations"].([]string)
	result["limitations"] = slices.Concat(limits[:min(len(limits), 4)], []string{
		"Captured text is historical. It does not establish current clearance, aircraft state, heard audio, or acknowledgement.",
		"Source association may be uncertain. Earlier-seat or unknown audiences do not establish current-pilot clearance.",
		"No match can also reflect incomplete capture.",
	})
	qualifyRadioCoverage(result, page, context)
	records, _ := page["records"].([]any)
	trimmed := false
	for len(records) != 0 {
		encoded, _ := json.Marshal(result)
		if len(encoded) <= 8192 {
			break
		}
		if !trimmed {
			limits := result["limitations"].([]string)
			if len(limits) < 8 {
				result["limitations"] = append(limits, "Whole records omitted. Narrow filters to retrieve them; later cursor pages may skip them.")
			}
			trimmed = true
		}
		records = records[:len(records)-1]
		page["records"] = records
		omitted, _ := result["omitted_count"].(int)
		result["omitted_count"] = omitted + 1
		result["status"] = "partial"
	}
	return result
}
