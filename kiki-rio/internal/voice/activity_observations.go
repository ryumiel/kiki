package voice

import (
	"encoding/json"
	"maps"
	"strconv"
	"sync"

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
	// Deltas. Keep only the keys and values actually selected for this turn.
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
	cut := observationProjection(view, in.routing)
	if len(cut.keys) == 0 {
		c.instructions += cut.text
		return
	}
	c.captured = cut
	c.observations = true
}

// The service owner only removes keys. The writer locks the resulting text
// through its individual delivery claim, never through socket I/O.
type turnObservations struct {
	mu      sync.Mutex
	version uint64
	keys    map[worldmodel.Key]worldmodel.Sample
	prefix  string
	data    object
	fields  []worldmodel.Key
	text    string
}

func observationProjection(view worldmodel.View, routing object) *turnObservations {
	cut := &turnObservations{keys: make(map[worldmodel.Key]worldmodel.Sample), version: view.Version}
	var roster worldmodel.Key
	data := object{}
	var values []object
	for _, id := range view.Definition.Context {
		sample := view.Rows[worldmodel.Key{Field: id}]
		if sample.Value == "" || sample.Value == "null" {
			continue
		}
		key := worldmodel.Key{Field: id}
		cut.keys[key] = sample
		cut.fields = append(cut.fields, key)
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
			roster = worldmodel.Key{Field: id, Target: strconv.FormatUint(uint64(index)+1, 10)}
			row := view.Rows[roster]
			if row.Value != "" && row.Value != "null" {
				// The roster identifies a radio position, not a tuning. Never
				// attach the press frequency to an independently sampled list.
				channel := maps.Clone(ch)
				delete(channel, "frequency_mhz")
				hints["ptt_channel"] = channel
				data["candidates"] = json.RawMessage(row.Value)
				cut.keys[roster] = row
			}
		}
	}
	if len(data) == 0 {
		return cut
	}
	cut.prefix, cut.data = prefix, data
	if text, ok := boundedObservation(prefix, data); ok {
		cut.text = text
		return cut
	}
	if _, present := data["candidates"]; present {
		delete(data, "candidates")
		delete(cut.keys, roster)
		data["limitation"] = "Input context exceeds the size limit. Candidate list unavailable."
		if text, ok := boundedObservation(prefix, data); ok {
			cut.text = text
			return cut
		}
	}
	return &turnObservations{text: "\nActivity observations unavailable due to size limit."}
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

// A replacement value alone does not revise a turn. Missing rows, a
// deletion followed by reinsertion, and discontinuous proofs lose only
// the affected evidence. A later recovery cannot refill the old turn.
func (c *turnObservations) prune(v worldmodel.View) {
	before := len(c.keys)
	for k, original := range c.keys {
		current := v.Rows[k]
		if current.Value == "" || current.Value == "null" || current.Proof != original.Proof || current.Broken > c.version || v.Deleted[k] > c.version {
			delete(c.keys, k)
			if k.Target != "" {
				delete(c.data, "candidates")
			}
		}
	}
	if before == len(c.keys) {
		return
	}
	values, _ := c.data["observations"].([]object)
	retained := values[:0]
	fields := c.fields[:0]
	for i, k := range c.fields {
		if _, ok := c.keys[k]; ok {
			retained = append(retained, values[i])
			fields = append(fields, k)
		}
	}
	c.fields = fields
	if len(retained) == 0 {
		delete(c.data, "observations")
	} else {
		c.data["observations"] = retained
	}
	c.text = ""
	if len(c.data) != 0 {
		c.text, _ = boundedObservation(c.prefix, c.data)
	}
}

func (t *dcsTurn) selectedObservations(r *attachedCoreRelay) *turnObservations {
	if t == nil || t.catalog == nil || t.catalog.core != r || t.catalog.publication != r.state.current.id {
		return nil
	}
	return t.catalog.captured
}

// Serialize application and exclusion with the last check before each
// provider write. A staged input and the previous response can overlap.
func (s *voiceService) applyTurnObservations(r *attachedCoreRelay, p *voiceAttachment, m object) error {
	var input, answer *turnObservations
	if s.input != nil {
		input = s.input.dcs.selectedObservations(r)
	}
	if s.generation != nil {
		answer = s.generation.dcs.selectedObservations(r)
	}
	if input != nil {
		input.mu.Lock()
		defer input.mu.Unlock()
	}
	if answer != nil && answer != input {
		answer.mu.Lock()
		defer answer.mu.Unlock()
	}
	err := r.receiveWorld(p, m)
	if r.world != nil && (input != nil || answer != nil) {
		view, _ := r.world.Read(0)
		if input != nil {
			input.prune(view)
		}
		if answer != nil && answer != input {
			answer.prune(view)
		}
	}
	return err
}
