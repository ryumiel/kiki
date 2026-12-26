package voice

import (
	"strconv"
	"strings"
	"unicode/utf8"
)

const (
	worldFeature                 = "world-model/2"
	worldSnapshot                = "world_snapshot"
	worldDelta                   = "world_delta"
	activityFeature              = "activity-selection/2"
	coreRelayFeature             = "scoped-relay/1"
	coreActivityFeature          = "core-activity-registration/1"
	activityRequest              = "activity_request"
	coreRelayPublish             = "core_relay_publish_v2"
	coreRelayWithdraw            = "core_relay_withdraw"
	coreRelayResult              = "core_relay_result"
	coreRelayTimerElapsed        = "core_relay_timer_elapsed"
	coreRelayAlertObservation    = "core_relay_alert_observation"
	coreRelayObservationValidity = "core_relay_observation_validity"
	coreRelayNoticeFeature       = "core-relay-notices/1"
	coreRelayRecordsFeature      = "core-relay-records/2"
	coreRelayNotice              = "core_relay_notice"
)

func isActivityCommand(kind string) bool {
	switch kind {
	case clientActivityRequest, activityRequest, coreRelayPublish, coreRelayWithdraw, coreRelayResult, coreRelayObservationValidity, coreRelayNotice, worldSnapshot, worldDelta:
		return true
	}
	return false
}

func (d relayPayloadPolicy) decodeActivityCommand(line []byte, m object, kind string, shared bool) (command, error) {
	if !shared {
		return command{}, errWire
	}
	if kind == coreRelayPublish {
		return d.decodeCapabilityPublication(line, shared)
	}
	if !uniqueCapabilityFields(line) {
		return command{}, errWire
	}
	if kind == worldSnapshot || kind == worldDelta {
		if !validWorldFrame(m, kind) {
			return command{}, errWire
		}
		return command{kind: kind, data: m}, nil
	}
	if kind != coreRelayResult && kind != coreRelayTimerElapsed && kind != coreRelayAlertObservation && kind != coreRelayObservationValidity && kind != coreRelayNotice && !integer(m["request_id"], 1, maxID) {
		return command{}, errWire
	}
	valid := false
	switch kind {
	case clientActivityRequest:
		valid = validClientActivityRequest(m)
	case activityRequest:
		valid = validActivityRequest(m)
	case coreRelayWithdraw:
		valid = fields(m, "type request_id provider_id publication_id", "") && operation(m["provider_id"]) && relayPublicationID(m["publication_id"]) != 0
	case coreRelayResult:
		valid = validCoreRelayResult(m)
	case coreRelayTimerElapsed:
		valid = fields(m, "type provider_id publication_id timer_id", "") && operation(m["provider_id"]) &&
			relayPublicationID(m["publication_id"]) != 0 && activityText(m["timer_id"])
	case coreRelayObservationValidity:
		valid = fields(m, "type provider_id publication_id context_scope_id observation_revision observation_validity", "") && operation(m["provider_id"]) &&
			relayPublicationID(m["publication_id"]) != 0 && validStamp(m)
	case coreRelayNotice:
		valid = validCoreRelayNotice(m)
	case coreRelayAlertObservation:
		valid = fields(m, "type provider_id publication_id observation", "") && operation(m["provider_id"]) &&
			relayPublicationID(m["publication_id"]) != 0 && d.ValidObservation != nil && d.ValidObservation(m["observation"])
	}
	if !valid {
		return command{}, errWire
	}
	return command{kind: kind, data: m}, nil
}

func validActivityRequest(m object) bool {
	if !operation(m["conversation_id"]) {
		return false
	}
	const required = "type request_id conversation_id op"
	if m["op"] == "list" {
		return fields(m, required, "")
	}
	if m["op"] != "start" && m["op"] != "end" || !validVoiceRevision(m["activity_revision"]) {
		return false
	}
	id, ok := m["activity"].(string)
	if !ok || !isCapabilityID(id) {
		return false
	}
	const mutation = required + " activity_revision activity"
	if m["op"] == "start" && id != ReservedTrainingActivity {
		_, byRef := m["target_core_ref"]
		_, byName := m["target_name"]
		return fields(m, mutation, "target_core_ref target_name") && !(byRef && byName) &&
			(!byRef || operation(m["target_core_ref"])) && (!byName || activityText(m["target_name"]))
	}
	return fields(m, mutation, "")
}

func activityText(v any) bool {
	s, ok := v.(string)
	return ok && s != "" && utf8.RuneCountInString(s) <= 128 && !strings.ContainsRune(s, 0)
}

func (d relayPayloadPolicy) validCoreRelayPublication(m object) bool {
	if !fields(m, "type request_id source_instance_id capabilities availability context context_scope_id transition_revision observation_revision observation_validity", "previous_publication_id activity_definition module_capabilities world_model") || !activityText(m["source_instance_id"]) || !validStamp(m) || !positiveRevision(m["transition_revision"]) {
		return false
	}
	if value, present := m["activity_definition"]; present {
		definition, ok := value.(object)
		_, valid := decodeDefinition(definition, 8192)
		if !ok || !valid || definition["activity_id"] == ReservedTrainingActivity || definition["execution_profile"] != coreRelayFeature || !fields(definition, "activity_id definition_revision instructions execution_profile", "instruction_refs") {
			return false
		}
	}
	if value, present := m["module_capabilities"]; present {
		if !validRelayModuleCapabilities(value) {
			return false
		}
	}
	if ref, present := m["previous_publication_id"]; present && relayPublicationID(ref) == 0 {
		return false
	}
	items, ok := m["capabilities"].([]any)
	if !ok {
		return false
	}
	if _, ok := d.descriptors(items, true); !ok || !validPublicationContext(m["context"]) {
		return false
	}
	return m["availability"] == "available" || m["availability"] == "unavailable" && len(items) == 0 && len(m["context"].(object)) == 0 && m["module_capabilities"] == nil
}

func validRelayObservationValidity(value any) bool {
	values, ok := value.(object)
	if !ok || len(values) > 64 {
		return false
	}
	for key, value := range values {
		if !activityText(key) || !activityText(value) {
			return false
		}
	}
	return true
}

func relayObservationValidity(value any) map[string]string {
	values, ok := value.(object)
	if !ok || !validRelayObservationValidity(value) {
		return nil
	}
	result := make(map[string]string, len(values))
	for key, value := range values {
		result[key] = value.(string)
	}
	return result
}

func validCoreRelayResult(m object) bool {
	required := "type provider_id conversation_id publication_id call_id result"
	if m["result"] == "executed" {
		if _, ok := m["output"].(object); !ok {
			return false
		}
		required += " output"
	} else if m["result"] != "rejected" {
		return false
	}
	_, present := m["observation_validity"]
	if present {
		required += " context_scope_id observation_revision observation_validity"
	}
	discard, hasDiscard := m["notice_discard_id"]
	return fields(m, required, "notice_discard_id") && (!present || validStamp(m)) &&
		(!hasDiscard || m["result"] == "executed" && !present && operation(discard)) &&
		operation(m["provider_id"]) && operation(m["conversation_id"]) &&
		relayPublicationID(m["publication_id"]) != 0 && validCapabilityCallID(m["call_id"])
}

func relayPublicationID(v any) uint64 {
	if !operation(v) {
		return 0
	}
	n, err := strconv.ParseUint(v.(string), 16, 64)
	if err != nil {
		return 0
	}
	return n
}

func relayWireID(v any) uint64 {
	text, _ := v.(string)
	n, _ := strconv.ParseUint(text, 10, 64)
	return n
}
