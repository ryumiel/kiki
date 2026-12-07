package voice

import (
	_ "embed"
	"encoding/json"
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
	return slices.Concat([]object{corePublicationFlightTool}, tools)
}()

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
