package voice

import (
	"fmt"
	"slices"
	"strconv"
	"unicode/utf8"
)

const maxRelayNotices = 64

type relayModuleTool struct {
	discardArgument       string
	discardDigestArgument string
	readContinuation      bool
}

type relayNoticeScope struct {
	id                    string
	publication, activity uint64
	operation             *voiceOperation
	sequence              uint64
}

type relayNotice struct {
	peer                *voiceAttachment
	scope, id, sequence string
}

func validCoreRelayNotice(m object) bool {
	if !operation(m["provider_id"]) || relayPublicationID(m["publication_id"]) == 0 ||
		!operation(m["scope_id"]) || !operation(m["notice_id"]) || !validCapabilityCallID(m["sequence"]) {
		return false
	}
	switch m["op"] {
	case "queue":
		text, ok := m["text"].(string)
		return ok && len(text) > 0 && utf8.RuneCountInString(text) <= 4096 &&
			fields(m, "type provider_id publication_id scope_id sequence op notice_id text", "")
	case "discard":
		return fields(m, "type provider_id publication_id scope_id sequence op notice_id", "")
	default:
		return false
	}
}

func validRelayModuleCapabilities(value any) bool {
	tools, ok := value.([]any)
	if !ok || len(tools) > maxCapabilities {
		return false
	}
	seen := make(map[string]bool, len(tools))
	for _, raw := range tools {
		tool, ok := raw.(object)
		if !ok || !fields(tool, "capability", "notice_discard_argument notice_discard_digest_argument read_continuation") {
			return false
		}
		descriptor, ok := capabilityDescriptor(tool["capability"])
		if !ok {
			if value, present := tool["capability"].(object); present && isCapabilityID(value["id"]) {
				descriptor, ok = structuredRelayDescriptor(value)
			}
		}
		if !ok || descriptor["readOnly"] != false || !fields(descriptor, "id readOnly tool", "") {
			return false
		}
		id := descriptor["id"].(string)
		if seen[id] || descriptor["tool"].(object)["name"] != id {
			return false
		}
		discard, raw := tool["notice_discard_argument"]
		digest, hashed := tool["notice_discard_digest_argument"]
		read, reads := tool["read_continuation"]
		if raw && hashed || reads && (read != true || raw || hashed) {
			return false
		}
		arguments := descriptor["tool"].(object)["parameters"].(object)["properties"].(object)
		if raw && !validNoticeArgument(arguments, discard) || hashed && !validNoticeArgument(arguments, digest) {
			return false
		}
		seen[id] = true
	}
	return true
}

func hasModuleToolMetadata(tools []any) bool {
	return slices.ContainsFunc(tools, func(raw any) bool {
		tool, _ := raw.(object)
		return tool["read_continuation"] != nil || tool["notice_discard_digest_argument"] != nil
	})
}

func validNoticeArgument(arguments object, value any) bool {
	if !isCapabilityID(value) {
		return false
	}
	argument, _ := arguments[value.(string)].(object)
	return argument["type"] == "string"
}

func mergeRelayModuleCapabilities(base *[]object, raw []any) map[string]relayModuleTool {
	seen := make(map[string]bool, len(*base))
	for _, item := range *base {
		seen[item["id"].(string)] = true
		seen[item["tool"].(object)["name"].(string)] = true
	}
	module := make(map[string]relayModuleTool, len(raw))
	for _, rawTool := range raw {
		tool := rawTool.(object)
		descriptor := tool["capability"].(object)
		id := descriptor["id"].(string)
		if !seen[id] {
			discard, _ := tool["notice_discard_argument"].(string)
			digest, _ := tool["notice_discard_digest_argument"].(string)
			module[id] = relayModuleTool{discardArgument: discard,
				discardDigestArgument: digest, readContinuation: tool["read_continuation"] == true}
			seen[id] = true
			*base = append(*base, descriptor)
		}
	}
	return module
}

func (s *voiceService) currentRelayNoticeScope(p *voiceAttachment) bool {
	return s.operation != nil && s.activities.selection.HasCore() &&
		p.corePublicationReady() && p.coreRelay.available &&
		p.coreRelay.binding == s.activities.selection.Core
}

func (s *voiceService) syncCoreRelayNoticeScopes() {
	for p := range s.peers {
		relay := p.coreRelay
		if relay == nil || !slices.Contains(p.activityFeatures, coreRelayNoticeFeature) {
			continue
		}
		scope := &relay.noticeScope
		active := s.currentRelayNoticeScope(p)
		if active && scope.operation == s.operation && scope.publication == relay.state.current.id &&
			scope.activity == s.activities.selection.Revision {
			continue
		}
		if !active && scope.id == "" {
			continue
		}
		if err := s.retireRelayNoticeScope(p, relay); err != nil {
			s.detach(p)
			continue
		}
		if active {
			*scope = relayNoticeScope{id: newConversationID(), publication: relay.state.current.id,
				activity: s.activities.selection.Revision, operation: s.operation}
			if err := p.send(object{"type": "core_relay_notice_scope", "conversation_id": s.shared.ID(),
				"provider_id": relay.state.provider, "publication_id": fmt.Sprintf("%032x", scope.publication),
				"scope_id": scope.id, "operation_id": s.operation.state.id,
				"activity_revision": strconv.FormatUint(scope.activity, 10)}); err != nil {
				s.detach(p)
			}
		}
	}
}

func (s *voiceService) retireRelayNoticeScope(p *voiceAttachment, relay *attachedCoreRelay) error {
	scope := relay.noticeScope
	if scope.id == "" {
		return nil
	}
	relay.noticeScope = relayNoticeScope{}
	scope.discard("")
	for _, call := range relay.state.pending {
		if call.moduleScope == scope.id && call.state.CompareAndSwap(coreRelayQueued, coreRelayRetired) {
			relay.state.finishRetirement(call, false)
		}
	}
	return p.send(object{"type": "core_relay_notice_scope", "conversation_id": s.shared.ID(),
		"provider_id": relay.state.provider, "publication_id": fmt.Sprintf("%032x", scope.publication),
		"retired_scope_id": scope.id})
}

func (scope relayNoticeScope) discard(id string) {
	op := scope.operation
	op.pendingTimerSpeech = slices.DeleteFunc(op.pendingTimerSpeech, func(event timerExpired) bool {
		notice := event.relayNotice
		return notice != nil && notice.scope == scope.id && (id == "" || notice.id == id)
	})
}

func (s *voiceService) acceptRelayNotice(p *voiceAttachment, m object) error {
	if !slices.Contains(p.activityFeatures, coreRelayNoticeFeature) {
		return errWire
	}
	relay := p.coreRelay
	scope := &relay.noticeScope
	sequence := relayWireID(m["sequence"])
	if !s.currentRelayNoticeScope(p) || scope.id != m["scope_id"] || scope.operation != s.operation ||
		scope.publication != relayPublicationID(m["publication_id"]) ||
		scope.publication != relay.state.current.id || scope.activity != s.activities.selection.Revision ||
		relay.state.provider != m["provider_id"] || sequence <= scope.sequence {
		return nil
	}
	scope.sequence = sequence
	event := &relayNotice{peer: p, scope: scope.id, id: m["notice_id"].(string), sequence: m["sequence"].(string)}
	pending := &s.operation.pendingTimerSpeech
	if m["op"] == "discard" {
		scope.discard(event.id)
		return nil
	}
	count := 0
	for _, e := range *pending {
		if e.relayNotice != nil {
			count++
		}
	}
	if count >= maxRelayNotices {
		return event.reply("full")
	}
	*pending = append(*pending, timerExpired{operation: s.operation, reminder: m["text"].(string), relayNotice: event})
	return nil
}

func (e *relayNotice) reply(status string) error {
	return e.peer.send(object{"type": "core_relay_notice_status", "scope_id": e.scope,
		"notice_id": e.id, "sequence": e.sequence, "status": status})
}

func (s *voiceService) selectRelayNotice(e *relayNotice, media *voiceAttachment) bool {
	if _, attached := s.peers[e.peer]; !attached || !s.currentRelayNoticeScope(e.peer) ||
		e.peer.coreRelay.noticeScope.id != e.scope || e.peer.coreRelay.noticeScope.operation != s.operation ||
		s.current != media {
		return false
	}
	if err := e.reply("selected"); err != nil {
		s.detach(e.peer)
		return false
	}
	return true
}
