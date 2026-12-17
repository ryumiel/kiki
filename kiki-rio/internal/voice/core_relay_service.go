package voice

import (
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"maps"
	"net"
	"slices"
	"strconv"
	"sync/atomic"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/corewire"
	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

type coreRelayGrant struct{ coreRef, name, host string }

type coreRelayReadSpeech struct {
	device      *capabilityPublication
	relay       *attachedCoreRelay
	publication uint64
}

type relayProofNode struct {
	proof    relayProof
	previous *relayProofNode
}

func (proof *relayProofNode) matches(binding relayAdmission, validity map[string]string) bool {
	for current := proof; current != nil; current = current.previous {
		if !current.proof.matches(binding, validity) {
			return false
		}
	}
	return true
}

type attachedCoreRelay struct {
	source net.Conn
	world  *worldmodel.Store
	// Only a trusted monotonic mapping can enable projection. Live sockets
	// currently provide none. Receipt time is not an observation instant.
	clockMapping            missionClockReader
	conditionDefinition     *worldmodel.Definition
	conditionDirty          bool
	payload                 relayPayloadPolicy
	grant                   coreRelayGrant
	binding                 activityCoreBinding
	state                   *coreRelayState
	scope                   string
	transition, observation uint64
	available               bool
	validity                map[string]string
	definition              activityDefinition
	context                 object
	capabilities            []object
	moduleTools             map[string]relayModuleTool
	ownsFlightRecords       bool
	rioTimers               bool
	worldUpdates            uint64
	noticeScope             relayNoticeScope
	calls                   map[coreRelayCallRef]relayCompletion
	receipt                 *coreRelayReceipt
	revoked                 <-chan struct{}
	admit                   func(func() bool) bool
	stopWatching            chan struct{}
	retired                 func()
}

type relayCompletion struct {
	timer  *time.Timer
	finish func(string, object)
}

type coreRelayDelivery struct {
	relay *attachedCoreRelay
	call  *coreRelayCall
	frame object
	admit func(func() bool) bool
}

func (d *coreRelayDelivery) beginWrite() bool {
	if d.admit != nil {
		return d.admit(d.call.beginWrite)
	}
	return d.call.beginWrite()
}

type coreRelayReceipt struct {
	frame    object
	delivery atomic.Uint32
	waiting  *command // owned by the voice loop
}

const (
	coreReceiptQueued uint32 = iota
	coreReceiptWriting
	coreReceiptWritten
)

type coreRelayReceiptWritten struct {
	peer    *voiceAttachment
	receipt *coreRelayReceipt
}
type coreRelayExpired struct {
	relay *attachedCoreRelay
	call  coreRelayCallRef
}

type coreRelayRevoked struct {
	peer  *voiceAttachment
	relay *attachedCoreRelay
}

func relayRevoked(signal <-chan struct{}) bool {
	select {
	case <-signal:
		return true
	default:
		return false
	}
}

func (p *voiceAttachment) relayAccess() bool {
	return p.attachment != nil && p.hello && p.coreRelay != nil && !relayRevoked(p.coreRelay.revoked) && p.capabilityEnrollment.active() && !pairingRevoked(p.conn)
}

// The verified local Integration has one supervised slot. Its random
// enrollment remains connection-local and still owns execution authority.
func (p *voiceAttachment) designationOwner() string {
	if _, local := p.conn.(*supervisedRelayConn); local {
		return "supervised"
	}
	return "relay:" + p.coreRelay.binding.logicalID
}

func (p *voiceAttachment) corePublicationReady() bool {
	return p.relayAccess() && p.coreRelay.state.current.id != 0
}

func (s *voiceService) admitCoreRelay(p *voiceAttachment) {
	if !p.capabilityEnrollment.active() {
		return
	}
	var grant coreRelayGrant
	var revoked <-chan struct{}
	var admit func(func() bool) bool
	var retired func()
	if lookup := s.config.coreRelayGrant; lookup != nil {
		var ok bool
		if grant, ok = lookup(p.capabilityEnrollment); !ok {
			return
		}
	} else if source, ok := p.conn.(interface {
		ClaimCoreRelay() (string, string, <-chan struct{}, func(func() bool) bool, func())
	}); ok {
		grant.coreRef, grant.name, revoked, admit, retired = source.ClaimCoreRelay()
	}
	attached := false
	defer func() {
		if !attached && retired != nil {
			retired()
		}
	}()
	if !operation(grant.coreRef) || !activityText(grant.name) || grant.host != "" && !activityText(grant.host) || relayRevoked(revoked) {
		return
	}
	binding := activityCoreBinding{logicalID: grant.coreRef, enrollment: p.capabilityEnrollment.revoked}
	for other := range s.peers {
		if relay := other.coreRelay; relay != nil && relay.binding.logicalID == grant.coreRef {
			if relay.binding != binding {
				return
			}
			s.detachCoreRelay(other)
		}
	}
	relay := &attachedCoreRelay{source: p.conn, payload: s.config.relayPayload, grant: grant, binding: binding, calls: make(map[coreRelayCallRef]relayCompletion), revoked: revoked, admit: admit, retired: retired}
	relay.state = newCoreRelayState(newConversationID(), func(settlement coreRelaySettlement) {
		result := "rejected"
		if settlement.unknown {
			result = "unknown"
		}
		relay.finish(settlement.ref, result, nil)
	})
	p.coreRelay = relay
	p.activityFeatures = append(p.activityFeatures, coreRelayFeature)
	attached = true
	if revoked != nil {
		relay.stopWatching = make(chan struct{})
		go func() {
			select {
			case <-revoked:
				s.post(s.ctx, coreRelayRevoked{p, relay})
			case <-relay.stopWatching:
			case <-s.ctx.Done():
			}
		}()
	}
}

func (s *voiceService) detachCoreRelay(p *voiceAttachment) {
	if relay := p.coreRelay; relay != nil {
		if s.operation != nil && s.activities.selection.HasCore() && s.activities.selection.Core == relay.binding {
			s.operation.reconcileApplication(nil, true)
		}
		_ = s.retireRelayNoticeScope(p, relay)
		relay.world.Retire()
		p.coreRelay = nil
		s.retireCoreRelayReadSpeech(relay, relay.state.current.id)
		if receipt := relay.receipt; receipt != nil && receipt.waiting != nil {
			_ = p.replyCoreRelayUnavailable(*receipt.waiting)
			receipt.waiting = nil
		}
		if relay.stopWatching != nil {
			close(relay.stopWatching)
		}
		relay.state.close()
		if !p.capabilityEnrollment.active() {
			s.revokeActivityEnrollment(relay.binding.enrollment)
		}
		s.broadcastActivity()
		if relay.retired != nil {
			relay.retired()
		}
	}
}

func (op *voiceOperation) observeSharedFlight(current *relayAdmission) {
	if prior := op.lastSharedFlight; prior != nil && current != nil && (prior.owner != current.owner || prior.source != current.source || prior.transition != current.transition) {
		op.dcsMissionVersion++
	}
	op.lastSharedFlight = current
}

func (p *voiceAttachment) replyCoreRelayUnavailable(c command) error {
	switch c.kind {
	case coreRelayPublish:
		return p.send(object{"type": "core_relay_publish_reply", "request_id": c.data["request_id"], "result": "unavailable"})
	case coreRelayWithdraw:
		return p.send(object{"type": "core_relay_withdraw_reply", "request_id": c.data["request_id"], "result": "unavailable",
			"provider_id": c.data["provider_id"], "publication_id": c.data["publication_id"]})
	default:
		return nil
	}
}

func (s *voiceService) handleCoreRelay(p *voiceAttachment, c command) error {
	relay, m := p.coreRelay, c.data
	switch c.kind {
	case worldSnapshot, worldDelta:
		relay.conditionDirty = true
		relay.worldUpdates++
		return s.applyTurnObservations(relay, p, m)
	case coreRelayNotice:
		return s.acceptRelayNotice(p, m)
	case coreRelayObservationValidity:
		if relay.state.current.id != relayPublicationID(m["publication_id"]) || relay.state.provider != m["provider_id"] {
			return nil
		}
		if !s.observeRelay(relay, m) {
			return errWire
		}
		return nil
	case coreRelayAlertObservation, coreRelayTimerElapsed:
		return errWire
	case coreRelayPublish:
		definition, hasDefinition := m["activity_definition"].(object)
		moduleTools, hasModuleTools := m["module_capabilities"].([]any)
		activity := relay.payload.DefaultActivity
		if hasDefinition {
			activity, _ = definition["activity_id"].(string)
		}
		selected := s.activities.selection
		if c.invalidCapabilityBody || activity == "" || legacyConditionPublication(m) ||
			c.world != nil && !slices.Contains(p.activityFeatures, worldFeature) ||
			selected.HasCore() && selected.Core == relay.binding && selected.ID != activity ||
			hasModuleTools && !slices.Contains(p.activityFeatures, coreRelayNoticeFeature) ||
			hasDefinition != slices.Contains(p.activityFeatures, coreActivityFeature) ||
			hasModuleToolMetadata(moduleTools) && !relay.ownsFlightRecords {
			return p.send(object{"type": "core_relay_publish_reply", "request_id": m["request_id"], "result": "invalid"})
		}
		if selected.HasCore() && selected.Core == relay.binding {
			proposed, _ := decodeDefinition(definition, 8192)
			if !s.sameInstructions(proposed.refs) {
				return p.send(object{"type": "core_relay_publish_reply", "request_id": m["request_id"], "result": "invalid"})
			}
		}
		previous := relayPublicationID(m["previous_publication_id"])
		if relay.state.current.id != 0 && relay.state.current.instance == m["source_instance_id"] && !relay.acceptsTransition(m) {
			return p.send(object{"type": "core_relay_publish_reply", "request_id": m["request_id"], "result": "stale"})
		}
		if previous != 0 && previous == relay.state.retired.id {
			receipt := relay.receipt
			if receipt != nil && receipt.waiting == nil && receipt.delivery.Load() == coreReceiptWriting {
				// The peer can see the complete receipt before Conn.Write returns.
				receipt.waiting = &c
				return nil
			}
			if receipt == nil || receipt.waiting != nil || receipt.delivery.Load() != coreReceiptWritten {
				return p.send(object{"type": "core_relay_publish_reply", "request_id": m["request_id"], "result": "withdraw_required"})
			}
		}
		id, status := relay.state.publish(m["source_instance_id"].(string), previous)
		reply := object{"type": "core_relay_publish_reply", "request_id": m["request_id"], "result": relayChangeStatus(status)}
		if status == coreRelayAccepted {
			relay.world.Retire()
			relay.world = nil
			relay.clockMapping = nil
			relay.conditionDefinition = nil
			relay.receipt = nil
			if !hasDefinition {
				relay.definition.id = relay.payload.DefaultActivity
			} else {
				relay.definition, _ = decodeDefinition(definition, 8192)
				if err := s.memory.DesignateFor(p.designationOwner(), relay.definition.id, relay.definition.refs); err != nil {
					return err
				}
			}
			relay.context, _ = m["context"].(object)
			relay.capabilities, _ = relay.payload.descriptors(m["capabilities"].([]any), true)
			relay.moduleTools = mergeRelayModuleCapabilities(&relay.capabilities, moduleTools)
			relay.filterMissionTimers(activity, c.world)
			relay.scope = m["context_scope_id"].(string)
			if c.world != nil {
				scope := worldmodel.Scope{Provider: relay.state.provider, Instance: relay.state.current.instance, Activity: relay.definition.id, Context: relay.scope, Revision: relay.definition.revision, Publication: id}
				relay.world = worldmodel.New(scope, c.world)
				// A missing default or sample must not fall back to the display label.
				if _, defined := c.world.Fields["aircraft"]; activity == "dcs" && defined {
					relay.context = maps.Clone(relay.context)
					delete(relay.context, "aircraft")
				}
				if s.config.mapMissionClock != nil {
					relay.clockMapping = s.config.mapMissionClock(scope)
				}
				if activity == "dcs" && hasDefinition && supportsConditions(c.world) {
					relay.conditionDefinition = c.world
				}
			}
			relay.available = m["availability"] == "available"
			relay.transition = relayWireID(m["transition_revision"])
			relay.observation = relayWireID(m["observation_revision"])
			relay.validity = relayObservationValidity(m["observation_validity"])
			if s.operation != nil && selected.HasCore() && selected.Core == relay.binding {
				s.operation.observeSharedFlight(relay.marker())
			}
			s.retireCoreRelayReadSpeech(relay, previous)
			reply["core_ref"], reply["provider_id"], reply["publication_id"] = relay.binding.logicalID, relay.state.provider, fmt.Sprintf("%032x", id)
		}
		if _, attached := s.peers[p]; !attached {
			return net.ErrClosed
		}
		if !p.relayAccess() {
			return p.replyCoreRelayUnavailable(c)
		}
		err := p.send(reply)
		if status == coreRelayAccepted {
			s.broadcastActivity()
		}
		return err
	case coreRelayWithdraw:
		publication := relayPublicationID(m["publication_id"])
		status := relay.state.withdraw(m["provider_id"].(string), publication)
		result := relayChangeStatus(status)
		if status == coreRelayAccepted {
			result = "settled"
			relay.world.Retire()
			relay.world = nil
			relay.conditionDefinition = nil
			relay.available, relay.capabilities, relay.context = false, nil, nil
			relay.definition = activityDefinition{}
			relay.validity = nil
			if s.operation != nil && s.activities.selection.HasCore() && s.activities.selection.Core == relay.binding {
				s.operation.reconcileApplication(nil, true)
			}
			s.retireCoreRelayReadSpeech(relay, publication)
			s.broadcastActivity()
		}
		if _, attached := s.peers[p]; !attached {
			return net.ErrClosed
		}
		if !p.relayAccess() {
			return p.replyCoreRelayUnavailable(c)
		}
		frame := object{"type": "core_relay_withdraw_reply", "request_id": m["request_id"],
			"provider_id": m["provider_id"], "publication_id": m["publication_id"], "result": result}
		if status != coreRelayAccepted {
			return p.send(frame)
		}
		relay.receipt = &coreRelayReceipt{frame: frame}
		return p.enqueue(deliveryItem{coreReceipt: relay.receipt})
	case coreRelayResult:
		ref := coreRelayCallRef{provider: m["provider_id"].(string), conversation: m["conversation_id"].(string),
			publication: relayPublicationID(m["publication_id"]), call: relayWireID(m["call_id"])}
		call := relay.state.pending[ref.call]
		discard, discardsNotice := m["notice_discard_id"].(string)
		original := call != nil && call.owner != nil && call.owner.Conversation() == ref.conversation
		if (ref.conversation == s.shared.ID() || original) && relay.state.acceptResult(ref) {
			if ref.conversation != s.shared.ID() {
				// Exact original connection and writing call only. No observation,
				// notice or timer from the old conversation may update the new one.
				output, _ := m["output"].(object)
				relay.finish(ref, m["result"].(string), output)
				return nil
			}
			scope := relay.noticeScope
			if discardsNotice && call.noticeDiscardID == discard && scope.id == call.moduleScope && s.currentRelayNoticeScope(p) &&
				scope.operation == s.operation && scope.publication == ref.publication &&
				scope.activity == s.activities.selection.Revision {
				scope.discard(discard)
			}
			output, _ := m["output"].(object)
			if call.moduleScope != "" && scope.id != call.moduleScope && output["timer_authorized"] == true {
				output = nil
			}
			if call.readOnly && m["result"] == "executed" {
				proof, valid := decodeRelayProof(output["observation"])
				admitted := relay.admission()
				if !valid || admitted == nil || !proof.matches(*admitted, relayObservationValidity(m["observation_validity"])) || !s.observeRelay(relay, m) {
					delete(output, "observation")
				}
			}
			relay.finish(ref, m["result"].(string), output)
		}
	}
	return nil
}

func (s *voiceService) retireCoreRelayReadSpeech(relay *attachedCoreRelay, publication uint64) {
	if publication != 0 {
		if in := s.input; in != nil && in.dcs != nil && in.dcs.catalog != nil {
			c := in.dcs.catalog
			if c.observations && c.core == relay && c.publication == publication {
				s.retireInput(in.origin, true)
			}
		}
		s.retirePublishedReadSpeech(coreRelayReadSpeech{relay: relay, publication: publication})
	}
}

func (s *voiceService) retirePublishedReadSpeech(key coreRelayReadSpeech) {
	p := s.current
	if _, attached := s.peers[p]; !attached || s.operation == nil || key == (coreRelayReadSpeech{}) {
		return
	}
	if d := p.playingDelivery(); s.generation.readSpeechMatches(p, key) || d.readSpeechMatches(key) {
		s.withdrawDCSOutput(p)
	}
}

func (s *voiceService) retireInvalidCoreRelayReadSpeech(relay *attachedCoreRelay) {
	p := s.current
	if p == nil || s.operation == nil {
		return
	}
	binding := relay.admission()
	current := func(proof *relayProofNode) bool {
		return proof != nil && (binding == nil || !proof.matches(*binding, relay.validity))
	}
	if g := s.generation; g != nil && !g.retired && g.origin == p && g.epoch == p.epoch && g.activityCore == relay && current(g.relayProofs) {
		s.withdrawDCSOutput(p)
		return
	}
	if d := p.playingDelivery(); d != nil && d.coreRelaySpeech.relay == relay && current(d.relayProofs) {
		s.withdrawDCSOutput(p)
		return
	}
	if correction := s.operation.interrupt.current; correction != nil && correction.origin == p && !correction.consumed &&
		correction.delivery != nil && correction.delivery.coreRelaySpeech.relay == relay &&
		current(correction.delivery.relayProofs) {
		s.withdrawDCSOutput(p)
	}
}

func (s *voiceService) finishCoreRelayReceipt(e coreRelayReceiptWritten) {
	p, receipt := e.peer, e.receipt
	if p.coreRelay == nil || p.coreRelay.receipt != receipt || receipt.waiting == nil {
		return
	}
	publish := *receipt.waiting
	receipt.waiting = nil
	if err := s.handleActivityCommand(p, publish); err != nil {
		s.detach(p)
	}
}

func relayChangeStatus(status coreRelayChange) string {
	switch status {
	case coreRelayAccepted:
		return "ok"
	case coreRelayInvalid:
		return "invalid"
	case coreRelayStale:
		return "stale"
	case coreRelayWithdrawRequired:
		return "withdraw_required"
	default:
		return "unavailable"
	}
}

func (relay *attachedCoreRelay) finish(ref coreRelayCallRef, result string, output object) {
	if call, ok := relay.calls[ref]; ok {
		delete(relay.calls, ref)
		call.timer.Stop()
		call.finish(result, output)
	}
}

func (relay *attachedCoreRelay) expire(ref coreRelayCallRef) {
	if call := relay.state.pending[ref.call]; call != nil && call.ref == ref {
		relay.state.retire(call)
	}
}

func (relay *attachedCoreRelay) retireQueuedConversation(id string) {
	for _, call := range relay.state.pending {
		if call.ref.conversation == id && call.state.CompareAndSwap(coreRelayQueued, coreRelayRetired) {
			relay.state.finishRetirement(call, false)
		}
	}
}

// An Activity end or explicit restart also retires writing calls that
// survived an earlier General renewal on this same relay.
func (relay *attachedCoreRelay) retireCalls() {
	for _, call := range relay.state.pending {
		relay.state.retire(call)
	}
}

// Calls originate at Rio's selected DCS route. No peer can request that Rio
// forward a call, and selecting a Core never exposes a separate Rio credential.
func (s *voiceService) invokeSelectedCore(bound *attachedCoreRelay, publication uint64, name string, args object, readOnly bool, finish func(string, object)) bool {
	selection := s.activities.selection
	if !selection.HasCore() || args == nil {
		return false
	}
	for p := range s.peers {
		if relay := p.coreRelay; p.relayAccess() && relay == bound && relay.state.current.id == publication && relay.binding == selection.Core && relay.available {
			for _, descriptor := range relay.capabilities {
				tool := descriptor["tool"].(object)
				shape := descriptor
				if descriptor["purpose"] != nil {
					shape = maps.Clone(descriptor)
					delete(shape, "purpose")
				}
				_, primitive := capabilityDescriptor(shape)
				valid := primitive && validCapabilityArguments(shape, args) ||
					!primitive && validCoreArguments(shape, args)
				if tool["name"] == name && descriptor["readOnly"] == readOnly && valid {
					if readOnly && descriptor["id"] == clockQuery && len(args) == 0 && (s.generation == nil || !s.generation.publishedActionSettled) {
						var now time.Time
						var mapping *worldmodel.ClockMapping
						if relay.clockMapping != nil {
							now, mapping = relay.clockMapping()
						}
						if output := relay.localClock(descriptor, now, mapping, 1); output != nil {
							if !p.relayAccess() {
								return false
							}
							finish("executed", output)
							return true
						}
					}
					return s.queueCoreRelay(p, relay, descriptor["id"].(string), args, readOnly, finish)
				}
			}
		}
	}
	return false
}

func (s *voiceService) bindActivityGeneration(g *generation, p *voiceAttachment) {
	if !p.shared || !(p.activityAccess() || p.capabilityEnrollment.active() || s.activities.selection.Revision != 0) {
		return
	}
	g.activityBound = true
	g.activityRevision = s.activities.selection.Revision
	if !s.activities.selection.HasCore() {
		return
	}
	for peer := range s.peers {
		if relay := peer.coreRelay; peer.relayAccess() && relay.binding == s.activities.selection.Core {
			g.activityCore, g.activityPublication = relay, relay.state.current.id
			return
		}
	}
}

func (s *voiceService) dispatchPublishedTool(g *generation, op *voiceOperation, call *calls.Call, reserved bool) {
	registered := g.dcs.published(call.Name)
	trace := newConversationID()
	var args object
	finish := func(result string, output object) {
		if !g.tools.Settle(call) {
			return
		}
		// A relay permit alone is not a timer mutation. Only the originating
		// request can commit one locally, even if its call was already sent.
		if registered != nil && registered.device == nil && isMissionTimer(registered.descriptor["id"]) && result == "executed" && !s.currentRequest(g) {
			result, output = "rejected", nil
		}
		if owner := g.tools.Owner; owner != nil && owner.Conversation() != "" && owner.Conversation() != s.shared.ID() {
			defer op.finishApplicationTool(g.applicationCall)
			wire := dcsOutcome(result, "core_relay_"+result)
			if registered != nil && registered.device == nil {
				wire["trace_id"], wire["intent"] = trace, registered.descriptor["id"]
				if !g.dcs.readOnly(call.Name) {
					projectRelayEffect(wire, output)
				}
			}
			s.settleDCSOutcome(dcsToolResult{operation: op, generation: g, call: call, result: wire, reserved: reserved})
			return
		}
		if registered != nil && registered.device == nil && isMissionTimer(registered.descriptor["id"]) && result == "executed" {
			output = s.commitMissionTimer(op, g, registered.descriptor["id"], args, output, trace)
			if output == nil {
				result = "rejected"
			}
		}
		if g.dcs.reservesOutcome(call) && (result == "executed" || result == "unknown") {
			g.publishedActionSettled = true
		}
		family := "core_relay_"
		if registered != nil && registered.device != nil {
			family = "device_"
		}
		wire := dcsOutcome(result, family+result)
		if registered != nil && registered.device == nil {
			wire["trace_id"], wire["intent"] = trace, registered.descriptor["id"]
		}
		if output != nil {
			if registered != nil && registered.device == nil && g.dcs.readOnly(call.Name) {
				proof, validProof := decodeRelayProof(output["observation"])
				var binding *relayAdmission
				if g.activityCore != nil {
					binding = g.activityCore.admission()
				}
				data, valid := output["data"].(object)
				if !validProof || binding == nil || !valid || !corewire.ValidQueryResult(registered.descriptor, data) ||
					!proof.matches(*binding, g.activityCore.validity) ||
					g.relayProofs != nil && !g.relayProofs.matches(*binding, g.activityCore.validity) {
					result, wire, output = "unavailable", dcsOutcome("unavailable", "context_changed"), nil
				} else {
					g.relayProofs = &relayProofNode{proof: proof, previous: g.relayProofs}
					output = data
				}
			}
			if output != nil && registered != nil && registered.device == nil && g.activityCore != nil {
				if project := g.activityCore.payload.Result; project != nil {
					output = project(registered.descriptor, wire, output)
				} else if !g.dcs.readOnly(call.Name) {
					projectRelayEffect(wire, output)
				}
			}
			if output != nil {
				wire["data"] = output
			}
		}
		event := dcsToolResult{operation: op, generation: g, call: call, result: wire, reserved: reserved}
		_, originAttached := s.peers[g.origin]
		publicationRetired := registered != nil && (registered.device != nil && registered.device.peer.publication != registered.device || registered.device == nil && g.activityCore != nil && g.activityCore.state.current.id != g.activityPublication)
		if !originAttached || publicationRetired || g.activityRevision != s.activities.selection.Revision {
			op.finishApplicationTool(g.applicationCall)
			s.settleDCSOutcome(event)
			if s.operation == op && s.generation == g {
				s.finishGeneration()
			}
			return
		}
		s.applyDCSToolResult(event)
	}

	if registered == nil || s.current != g.origin || g.origin.epoch != g.epoch || g.activityRevision != s.activities.selection.Revision || !uniqueCapabilityFields([]byte(call.Arguments)) || json.Unmarshal([]byte(call.Arguments), &args) != nil {
		finish("rejected", nil)
		return
	}
	if registered.device != nil {
		// A spatial read is pinned to the capturing peer. The object name
		// in the transcript must not select a different device.
		id := registered.descriptor["id"]
		routeByName := id != deviceClockCapability && id != spatialCapability
		if id == spatialCapability && (s.generation != g || registered.device.peer != g.origin ||
			g.spatialUtterance <= 0 || len(args) != 0 || g.base != nil && !g.base.author.active()) {
			finish("rejected", nil)
			return
		}
		if routeByName && (s.pilot == nil || !s.pilot.published) && g.deviceReadTimer == nil {
			g.tools.WaitForPilot()
			g.deviceReadTimer = time.AfterFunc(time.Second, func() { s.post(s.ctx, deviceReadExpired{g, call}) })
			return
		}
		if !g.origin.capabilityAccess() || (routeByName && !s.deviceReadDestination(g, registered.device)) || !s.invokeCapability(capabilitySelection{registered.device, registered.descriptor}, s.shared.ID(), s.state.id, args, finish) {
			finish("rejected", nil)
		}
		return
	}
	if registered.descriptor["id"] == clockQuery && (s.generation != g || s.operation != op || pairingRevoked(g.origin.conn)) {
		finish("rejected", nil)
		return
	}
	registeredName := registered.descriptor["tool"].(object)["name"].(string)
	if (!g.dcs.readOnly(call.Name) && (!g.origin.activityAccess() || !g.origin.capabilityEnrollment.active())) ||
		!s.invokeSelectedCore(g.activityCore, g.activityPublication, registeredName, args, g.dcs.readOnly(call.Name), finish) {
		finish("rejected", nil)
	}
}

func projectRelayEffect(receipt, output object) {
	switch output["outcome"] {
	case "blocked", "queued", "executed":
		receipt["outcome"] = output["outcome"]
		if reason, ok := output["blocked_reason"].(string); ok {
			receipt["reason"] = reason
		}
		if trace, ok := output["trace_id"].(string); ok && trace != "" {
			receipt["trace_id"] = trace
		}
	}
}

func (s *voiceService) queueCoreRelay(p *voiceAttachment, relay *attachedCoreRelay, capabilityID string, args object, readOnly bool, finish func(string, object)) bool {
	if isMissionTimer(capabilityID) {
		if _, scoped := relay.moduleTools[capabilityID]; !scoped || !relay.rioTimers {
			return false
		}
	}
	call := relay.state.queue(s.shared.ID(), relay.state.current.id)
	if call == nil {
		return false
	}
	if g := s.generation; g != nil {
		call.owner = g.tools.Owner
	}
	call.readOnly = readOnly
	ref := call.ref
	frame := object{"type": "core_relay_invoke", "conversation_id": ref.conversation, "provider_id": ref.provider,
		"publication_id": fmt.Sprintf("%032x", ref.publication), "call_id": strconv.FormatUint(ref.call, 10),
		"capability_id": capabilityID, "arguments": args, "read_only": readOnly}
	metadata, module := relay.moduleTools[capabilityID]
	if module {
		if relay.noticeScope.operation != s.operation || relay.noticeScope.publication != ref.publication || relay.noticeScope.id == "" {
			relay.state.retire(call)
			return false
		}
		call.moduleScope = relay.noticeScope.id
		if argument := args[metadata.discardArgument]; operation(argument) {
			call.noticeDiscardID = argument.(string)
		}
		if argument, ok := args[metadata.discardDigestArgument].(string); ok && argument != "" {
			digest := sha256.Sum256([]byte(argument))
			call.noticeDiscardID = fmt.Sprintf("%x", digest[:16])
		}
		frame["scope_id"] = call.moduleScope
	}
	encoded, err := json.Marshal(frame)
	if err != nil || len(encoded)+1 > maxLine || p.enqueue(deliveryItem{coreRelay: &coreRelayDelivery{relay: relay, call: call, frame: frame, admit: relay.admit}}) != nil {
		relay.state.retire(call)
		return false
	}
	relay.calls[ref] = relayCompletion{finish: finish, timer: time.AfterFunc(capabilityTimeout, func() {
		s.post(s.ctx, coreRelayExpired{relay, ref})
	})}
	return true
}
