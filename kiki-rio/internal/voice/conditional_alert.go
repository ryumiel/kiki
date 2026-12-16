package voice

import (
	"github.com/ryumiel/kiki/kiki-rio/internal/conditions"
	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

func (t *dcsTurn) offersConditionAlerts() bool {
	if t == nil || t.commonOnly {
		return false
	}
	if t.catalog != nil {
		return t.catalog.allowConditions
	}
	return t.core.AllowsQualifiedTools()
}

// A legacy publication mixes condition and record notices on one untyped
// channel. Reject the entire publication before it acquires a notice scope.
func legacyConditionPublication(m object) bool {
	for _, key := range []string{"capabilities", "module_capabilities"} {
		list, _ := m[key].([]any)
		for _, raw := range list {
			d, _ := raw.(object)
			if key == "module_capabilities" {
				d, _ = d["capability"].(object)
			}
			id, _ := d["id"].(string)
			tool, _ := d["tool"].(object)
			name, _ := tool["name"].(string)
			if conditions.IsTool(id) || conditions.IsTool(name) {
				return true
			}
		}
	}
	return false
}

type conditionSession struct {
	selected  *providerDispatch
	binding   activityCoreBinding
	revision  uint64
	scope     conditions.Scope
	evaluator *conditions.Evaluator
	store     *worldmodel.Store
	cursor    conditionCursor
	ready     bool
}

// The service loop applies every accepted batch before handling the next
// command. Losing the transport suspends evaluation, not the operation.
func (s *voiceService) syncConditions() {
	op := s.operation
	if op == nil {
		return
	}
	s.settleClaimedCondition()
	selection := s.activities.selection
	c := op.watches
	if c != nil && (selection.Core != c.binding || selection.Revision != c.revision || selection.ID != c.scope.Activity) {
		op.retireConditions()
		c = nil
	}
	if !selection.HasCore() {
		return
	}
	for peer := range s.peers {
		r := peer.coreRelay
		if r == nil || r.binding != selection.Core || !peer.corePublicationReady() || !r.available {
			continue
		}
		d := r.conditionDefinition
		if d == nil || d.Player == "unavailable" {
			op.retireConditions()
			return
		}
		// Core advances player_revision on seat changes. The connection-local
		// context token and publication identity can rotate on reconnect.
		scope := conditions.Scope{
			Owner: r.binding.logicalID, Core: r.state.current.instance, Operation: op.state.id,
			Activity: selection.ID, Mission: d.Mission, Generation: d.Generation, Player: d.Player, Seat: d.Player,
		}
		if c == nil || c.scope != scope {
			op.retireConditions()
			c = &conditionSession{binding: r.binding, revision: selection.Revision, scope: scope, evaluator: conditions.NewWithQueue(scope, op)}
			op.watches = c
		}
		if c.store != r.world || r.conditionDirty {
			r.conditionDirty = false
			c.observe(r.world)
		}
		if c.ready {
			c.evaluator.Resume(c.scope)
		}
		return
	}
	if c != nil && c.store != nil {
		c.observe(nil)
	}
}

func (c *conditionSession) observe(store *worldmodel.Store) {
	c.store = store
	in, ok := readConditionInputs(store, c.cursor, c.evaluator.WatchedDestinations())
	c.ready = ok
	if !ok {
		c.evaluator.Observe(c.scope, nil)
		return
	}
	c.cursor = in.Cursor
	o := conditions.Observation{
		Baseline: in.Baseline, Removed: in.Removed,
		FuelLB:       conditions.Value[float64]{Valid: in.FuelLB.Valid, Value: in.FuelLB.Value},
		Destinations: map[string]conditions.Destination{}, Warnings: map[string]conditions.Warning{},
	}
	if in.Selected.Valid {
		o.Selected = in.Selected.Value
	}
	for id, d := range in.Destinations {
		if d.Name.Valid {
			o.Destinations[id] = conditions.Destination{Label: d.Name.Value, Seconds: conditions.Value[float64]{Valid: d.Seconds.Valid, Value: d.Seconds.Value}}
		}
	}
	for id, w := range in.Warnings {
		o.Warnings[id] = conditions.Warning{Valid: w.Valid, On: w.Value, Break: w.Break}
	}
	c.evaluator.Observe(c.scope, &o)
}

func (s *voiceService) callCondition(g *generation, name string, args object) object {
	denied := object{"result": "unauthorized"}
	if g.dcs == nil || g.dcs.catalog == nil || !g.origin.activityAccess() || !g.origin.capabilityEnrollment.active() {
		return denied
	}
	t := g.dcs.catalog
	selected := s.activities.selection
	current := s.selectedFlightBinding()
	if !t.allowConditions || current == nil || current.owner != t.core || current.publication != t.publication ||
		g.activityCore != t.core || g.activityPublication != t.publication || g.activityRevision != selected.Revision ||
		!t.core.available || t.revision != selected.Revision || t.core.definition.id != selected.ID {
		return denied
	}
	s.syncConditions()
	c := s.operation.watches
	if c == nil {
		return object{"result": "unavailable"}
	}
	if c.store != t.core.world {
		return denied
	}
	return c.invoke(name, args)
}

func (c *conditionSession) invoke(name string, args object) object {
	invalid := object{"result": "invalid"}
	for _, key := range []string{"alert_id", "destination_id"} {
		if value, ok := args[key]; ok && !activityText(value) {
			return invalid
		}
	}
	id, _ := args["alert_id"].(string)
	if name == "cancel_condition_alert" {
		if !fields(args, "alert_id", "") {
			return invalid
		}
		return object{"result": c.evaluator.Cancel(c.scope, true, id)}
	}
	if name != "set_condition_alert" || !fields(args, "kind", "threshold alert_id destination_id") {
		return invalid
	}
	var req conditions.Request
	req.Kind, _ = args["kind"].(string)
	req.Destination, _ = args["destination_id"].(string)
	if value, ok := args["threshold"]; ok {
		threshold, valid := value.(float64)
		if !valid {
			return invalid
		}
		req.Threshold = &threshold
	}
	id, status := c.evaluator.Set(c.scope, true, id, req)
	result := object{"result": status}
	if status == "ok" {
		result["alert_id"] = id
	}
	return result
}
