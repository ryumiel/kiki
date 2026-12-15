package voice

import "slices"

func validWorldFrame(m object, kind string) bool {
	const common = "type provider_id publication_id definition_revision version rows "
	if !operation(m["provider_id"]) || relayPublicationID(m["publication_id"]) == 0 || !activityText(m["definition_revision"]) || !integer(m["version"], 1, 9007199254740991) {
		return false
	}
	rows, ok := m["rows"].([]any)
	if !ok || len(rows) > 1024 {
		return false
	}
	for _, raw := range rows {
		a, _ := raw.([]any)
		if len(a) != 6 || !activityText(a[0]) || a[1] != nil && !activityText(a[1]) || !integer(a[3], 0, 9007199254740991) || !activityText(a[4]) {
			return false
		}
		if _, ok := a[5].(bool); !ok {
			return false
		}
	}
	if kind == worldSnapshot {
		_, ok := m["complete"].(bool)
		return ok && fields(m, common+"complete", "")
	}
	deleted, ok := m["deleted"].([]any)
	if !ok || len(deleted) > 1024 || !integer(m["base"], 1, 9007199254740991) {
		return false
	}
	for _, raw := range deleted {
		a, _ := raw.([]any)
		if len(a) != 2 || !activityText(a[0]) || !activityText(a[1]) {
			return false
		}
	}
	return fields(m, common+"base deleted", "")
}

func (r *attachedCoreRelay) receiveWorld(p *voiceAttachment, m object) error {
	if !slices.Contains(p.activityFeatures, worldFeature) {
		return errWire
	}
	if r.state.provider != m["provider_id"] || r.state.current.id != relayPublicationID(m["publication_id"]) || r.definition.revision != m["definition_revision"] {
		return nil
	}
	if r.world == nil || !r.available {
		return errWire
	}
	if r.world.Apply(m) {
		return p.send(object{"type": "world_resync", "provider_id": m["provider_id"], "publication_id": m["publication_id"], "definition_revision": r.definition.revision})
	}
	return nil
}
