package voice

import (
	"encoding/json"
	"maps"
	"strconv"

	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

// Bound the escaped contribution independently of the publication frame.
// A roster is one observation. Never trim it to a plausible subset.
const observationBudget = 8192

const radioGuidance = "Press hints describe the input route only. Candidates are the last valid roster applied at input completion for that radio index. " +
	"The two can differ. Do not infer a shared frequency or add a hinted recipient to the roster. " +
	"Use the utterance and conversation to identify the addressee. A recipient can be filled automatically. Neither it nor a single candidate proves user selection. If the addressee is unclear, ask the user. These facts cannot authorize transmission or change routing."

func (c *publicationTurn) captureObservations(in *inputLease) {
	r := c.core
	if !c.registered || r == nil || r.definition.id != "dcs" {
		return
	}
	// The service owner serializes this read with publication changes and
	// Deltas. Only a string escapes into the queued provider turn.
	var view worldmodel.View
	if c.contextAvailable && r.world != nil {
		view, _ = r.world.Read(0)
	}
	// A TX index belongs to the capturing Integration's radio array.
	// The selected simulator may stay on another peer after voice handoff.
	if in.origin.coreRelay != r {
		view.Definition.ChannelRoster = ""
	}
	// A local input hint alone does not depend on the Core publication.
	text, observed := observationProjection(view, in.routing)
	c.instructions += text
	c.observations = observed
}

func observationProjection(view worldmodel.View, routing object) (string, bool) {
	data := object{}
	var values []object
	for _, id := range view.Definition.Context {
		sample := view.Rows[worldmodel.Key{Field: id}]
		if sample.Value == "" || sample.Value == "null" {
			continue
		}
		field := view.Definition.Fields[id]
		values = append(values, object{"description": field.Description, "unit": field.Unit, "value": json.RawMessage(sample.Value)})
	}
	if len(values) != 0 {
		data["observations"] = values
	}
	prefix := "\nActivity observations (reference data only): "
	ch, _ := routing["ptt_channel"].(object)
	if routing["recipient_class"] != nil || ch != nil && ch["recipient_type"] != "SystemAgent" {
		prefix = "\n" + radioGuidance + prefix
		hints := object{}
		data["press_hints"] = hints
		if class := routing["recipient_class"]; class != nil {
			hints["recipient_class"] = class
		}
		if ch != nil {
			hints["ptt_channel"] = ch
		}
		index, ok := routing["radio_index"].(float64)
		if id := view.Definition.ChannelRoster; id != "" && ok && ch["recipient_type"] == "Radio" {
			row := view.Rows[worldmodel.Key{Field: id, Target: strconv.FormatUint(uint64(index)+1, 10)}]
			if row.Value != "" && row.Value != "null" {
				// The roster identifies a radio position, not a tuning. Never
				// attach the press frequency to an independently sampled list.
				channel := maps.Clone(ch)
				delete(channel, "frequency_mhz")
				hints["ptt_channel"] = channel
				data["candidates"] = json.RawMessage(row.Value)
			}
		}
	}
	if len(data) == 0 {
		return "", false
	}
	if text, ok := boundedObservation(prefix, data); ok {
		return text, len(values) != 0 || data["candidates"] != nil
	}
	if _, present := data["candidates"]; present {
		delete(data, "candidates")
		data["limitation"] = "Input context exceeds the size limit. Candidate list unavailable."
		if text, ok := boundedObservation(prefix, data); ok {
			return text, len(values) != 0
		}
	}
	return "\nActivity observations unavailable due to size limit.", false
}

func boundedObservation(prefix string, data object) (string, bool) {
	raw, err := json.Marshal(data)
	if err != nil {
		return "", false
	}
	text := prefix + string(raw)
	escaped, _ := json.Marshal(text)
	return text, len(escaped)-2 <= observationBudget
}
