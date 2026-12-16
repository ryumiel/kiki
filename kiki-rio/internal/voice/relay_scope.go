package voice

import "maps"

// Admission pins the authenticated attachment and publication as well as the
// opaque context. Identical strings from another owner confer no authority.
type relayAdmission struct {
	owner         *attachedCoreRelay
	publication   uint64
	source, scope string
	transition    uint64
}

func (relay *attachedCoreRelay) admission() *relayAdmission {
	if !relay.available || relay.state.current.id == 0 {
		return nil
	}
	return relay.marker()
}
func (relay *attachedCoreRelay) marker() *relayAdmission {
	if relay.state.current.id == 0 {
		return nil
	}
	return &relayAdmission{relay, relay.state.current.id, relay.state.current.instance, relay.scope, relay.transition}
}

type relayProof struct {
	scope        string
	dependencies map[string]string
}

func decodeRelayProof(value any) (relayProof, bool) {
	m, ok := value.(object)
	if !ok || !fields(m, "context_scope_id dependencies", "") || !activityText(m["context_scope_id"]) {
		return relayProof{}, false
	}
	deps := relayObservationValidity(m["dependencies"])
	return relayProof{m["context_scope_id"].(string), deps}, len(deps) > 0
}

func (p relayProof) matches(binding relayAdmission, validity map[string]string) bool {
	if p.scope != binding.scope || len(p.dependencies) == 0 {
		return false
	}
	for id, token := range p.dependencies {
		if validity[id] != token {
			return false
		}
	}
	return true
}

func positiveRevision(value any) bool { return validVoiceRevision(value) && value != "0" }

func validStamp(m object) bool {
	return activityText(m["context_scope_id"]) && positiveRevision(m["observation_revision"]) && validRelayObservationValidity(m["observation_validity"])
}

// Compare stamps only inside the publication that issued them. Older reads
// still get to prove their dependencies against the current validity map.
func (s *voiceService) observeRelay(relay *attachedCoreRelay, m object) bool {
	if relay.state.current.id != relayPublicationID(m["publication_id"]) || relay.state.provider != m["provider_id"] || m["context_scope_id"] != relay.scope || !validStamp(m) {
		return false
	}
	revision := relayWireID(m["observation_revision"])
	if revision < relay.observation {
		return true
	}
	next := relayObservationValidity(m["observation_validity"])
	if revision == relay.observation {
		return maps.Equal(next, relay.validity)
	}
	if next["mission_clock"] != relay.validity["mission_clock"] {
		relay.worldUpdates++
	}
	relay.observation, relay.validity = revision, next
	s.retireInvalidCoreRelayReadSpeech(relay)
	return true
}

func (relay *attachedCoreRelay) acceptsTransition(m object) bool {
	revision := relayWireID(m["transition_revision"])
	if revision < relay.transition {
		return false
	}
	if revision == relay.transition {
		return relay.scope == m["context_scope_id"] && relay.available == (m["availability"] == "available")
	}
	return relay.scope != m["context_scope_id"]
}
