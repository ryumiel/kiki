package voice

import (
	"bytes"
	"cmp"
	"encoding/json"
	"maps"
	"net"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"sync/atomic"
	"time"
	"unicode"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/runloop"
)

const (
	capabilityFeature      = "device-capabilities/2"
	capabilityPublish      = "capability_publish_v2"
	capabilityResult       = "capability_result"
	maxCapabilities        = 16
	maxCapabilityArguments = 16
	maxCapabilityCallID    = 9_999_999_999_999_999_999
	capabilityTimeout      = 5 * time.Second
)

var capabilityID = regexp.MustCompile(`^[A-Za-z0-9_-]{1,64}$`)

func uniqueCapabilityFields(line []byte) bool {
	decoder := json.NewDecoder(bytes.NewReader(line))
	var visit func() bool
	visit = func() bool {
		token, err := decoder.Token()
		if err != nil {
			return false
		}
		switch token {
		case json.Delim('{'):
			seen := make(map[string]struct{})
			for decoder.More() {
				key, err := decoder.Token()
				name, ok := key.(string)
				if err != nil || !ok {
					return false
				}
				if _, duplicate := seen[name]; duplicate || !visit() {
					return false
				}
				seen[name] = struct{}{}
			}
		case json.Delim('['):
			for decoder.More() {
				if !visit() {
					return false
				}
			}
		default:
			return true
		}
		_, err = decoder.Token()
		return err == nil
	}
	return visit()
}

func validCapabilityCallID(value any) bool {
	id, ok := value.(string)
	if !ok {
		return false
	}
	n, err := strconv.ParseUint(id, 10, 64)
	return err == nil && n != 0 && n <= maxCapabilityCallID && strconv.FormatUint(n, 10) == id
}

// The signal is created per enrollment, shared by its attachments, and closed
// on confirmed revocation. The device identity is used only for routing.
type capabilityEnrollment struct {
	device  [16]byte
	revoked <-chan struct{}
}

func (e capabilityEnrollment) active() bool {
	if e.revoked == nil {
		return false
	}
	select {
	case <-e.revoked:
		return false
	default:
		return true
	}
}

type capabilityPairing interface {
	PairingCapabilityEnrollment() ([16]byte, <-chan struct{})
}

type savedProgramAttachmentClaim interface {
	ClaimSavedProgramAttachment(claim func() bool) bool
}

func (s *voiceService) negotiateCapabilities(p *voiceAttachment, c command) {
	features, _ := c.data["optional_features"].([]any)
	if !p.capabilityEnrollment.active() || !slices.Contains(features, any(capabilityFeature)) {
		return
	}
	p.capabilityNegotiated = true
	p.capabilitiesAdvertised = true
	p.savedPrograms = !p.activityObserver && s.config.mode == "general" && slices.Contains(features, any(savedProgramsFeature))
	p.savedCatalogRefresh = p.savedPrograms && slices.Contains(features, any(savedCatalogRefreshFeature))
	p.savedShortcuts = p.savedPrograms && slices.Contains(features, any(savedShortcutsFeature))
	p.programAuthority.Store(p.savedPrograms)
	p.capabilityProvider = newConversationID()
	for prior := range s.peers {
		if prior != p && prior.activityObserver == p.activityObserver &&
			prior.capabilityEnrollment.revoked == p.capabilityEnrollment.revoked {
			prior.withdrawProgramAuthority()
			prior.capabilityProvider = ""
			s.detachCapabilities(prior)
		}
	}
}

type capabilityPublication struct {
	peer        *voiceAttachment
	revision    string
	descriptors []object
	context     object
}

type capabilitySelection struct {
	publication *capabilityPublication
	definition  object
}

type capabilityCall struct {
	owner         *runloop.Request
	selection     capabilitySelection
	conversation  string
	operation     string
	id            string
	frame         object
	state         atomic.Uint32
	timer         *time.Timer
	settle        func(string, string, object)
	authorization *capabilityAuthorization
	activity      *clientActivityCall
}

type capabilityAuthorization struct {
	baseAuthor      *baseAuthor
	clock           *generation
	origin          *voiceAttachment
	operation       *voiceOperation
	epoch           *deliveryEpoch
	expires         time.Time
	claimWithPolicy func(func() bool) bool
}

func (call *capabilityCall) claimWriting(provider *voiceAttachment) bool {
	claim := func() bool {
		return provider.capabilityEnrollment.active() && !pairingRevoked(provider.conn) &&
			call.owner.Claim(func() bool { return call.state.CompareAndSwap(capabilityQueued, capabilityWriting) })
	}
	if call.activity != nil {
		return call.activity.turn.claim(claim)
	}
	if authorization := call.authorization; authorization != nil {
		if authorization.baseAuthor != nil && !authorization.baseAuthor.active() {
			return false
		}
		origin := authorization.origin
		if authorization.operation == nil || authorization.epoch == nil {
			return false
		}
		revocation := &authorization.epoch.revoked
		if authorization.clock != nil {
			revocation.claimMu.Lock()
			defer revocation.claimMu.Unlock()
			return !revocation.Load() && !authorization.operation.programRetired.Load() &&
				authorization.baseAuthor.active() && claim()
		}
		if call.state.Load() != capabilityQueued || revocation.Load() || authorization.operation.programRetired.Load() ||
			!origin.programAuthority.Load() || !provider.programAuthority.Load() {
			return false
		}
		// Pairing holds the host and original listener locks before this epoch
		// lock. The writer does transport I/O after all locks are released.
		claimOrigin := func() bool {
			revocation.claimMu.Lock()
			defer revocation.claimMu.Unlock()
			return !revocation.Load() && !authorization.operation.programRetired.Load() &&
				(authorization.baseAuthor == nil || authorization.baseAuthor.active()) && origin.programAuthority.Load() && origin.capabilityEnrollment.active() &&
				provider.programAuthority.Load() && time.Now().Before(authorization.expires) && claim()
		}
		if authorization.claimWithPolicy != nil {
			return authorization.claimWithPolicy(claimOrigin)
		}
		originClaim, ok := origin.conn.(savedProgramAttachmentClaim)
		return ok && originClaim.ClaimSavedProgramAttachment(claimOrigin)
	}
	return claim()
}

func (p *voiceAttachment) withdrawProgramAuthority() {
	if p.epoch == nil {
		p.programAuthority.Store(false)
		return
	}
	revocation := &p.epoch.revoked
	revocation.claimMu.Lock()
	p.programAuthority.Store(false)
	revocation.claimMu.Unlock()
}

const (
	capabilityQueued uint32 = iota
	capabilityWriting
	capabilityRetired
)

func capabilityDescriptor(value any) (object, bool) {
	descriptor, ok := value.(object)
	if !ok || !fields(descriptor, "id readOnly tool", "saved_program activity_scoped") || !isCapabilityID(descriptor["id"]) {
		return nil, false
	}
	if _, ok := descriptor["readOnly"].(bool); !ok {
		return nil, false
	}
	if scoped, exists := descriptor["activity_scoped"]; exists &&
		(scoped != true || descriptor["readOnly"] != true || descriptor["saved_program"] != nil || descriptor["id"] == deviceClockCapability) {
		return nil, false
	}
	if value, exists := descriptor["saved_program"]; exists {
		if descriptor["readOnly"] != false || descriptor["id"] == deviceClockCapability || !validSavedProgramPolicy(value) {
			return nil, false
		}
	}
	tool, ok := descriptor["tool"].(object)
	if !ok || !fields(tool, "type name description parameters", "") ||
		tool["type"] != "function" || !isCapabilityID(tool["name"]) {
		return nil, false
	}
	description, ok := tool["description"].(string)
	if !ok || description == "" || utf8.RuneCountInString(description) > 512 {
		return nil, false
	}
	params, ok := tool["parameters"].(object)
	if !ok || !fields(params, "type properties required additionalProperties", "") ||
		params["type"] != "object" || params["additionalProperties"] != false {
		return nil, false
	}
	properties, ok := params["properties"].(object)
	if !ok || len(properties) > maxCapabilityArguments || isSavedShortcut(descriptor) && len(properties) != 0 {
		return nil, false
	}
	for name, value := range properties {
		schema, ok := value.(object)
		if !ok || !isCapabilityID(name) || !fields(schema, "type", "") {
			return nil, false
		}
		switch schema["type"] {
		case "string", "boolean", "number", "integer":
		default:
			return nil, false
		}
	}
	required, ok := params["required"].([]any)
	if !ok || len(required) > len(properties) {
		return nil, false
	}
	seen := make(map[string]bool, len(required))
	for _, key := range required {
		name, ok := key.(string)
		if !ok || properties[name] == nil || seen[name] {
			return nil, false
		}
		seen[name] = true
	}
	return descriptor, true
}

func isSavedShortcut(definition object) bool {
	policy, _ := definition["saved_program"].(object)
	return policy["success"] == "dispatched"
}

func capabilityVisible(definition object, programs, shortcuts bool) bool {
	return definition["saved_program"] == nil || programs && (!isSavedShortcut(definition) || shortcuts)
}

func isCapabilityID(value any) bool {
	id, ok := value.(string)
	return ok && capabilityID.MatchString(id)
}

func validCapabilityArguments(definition, args object) bool {
	params := definition["tool"].(object)["parameters"].(object)
	properties := params["properties"].(object)
	for _, required := range params["required"].([]any) {
		if _, exists := args[required.(string)]; !exists {
			return false
		}
	}
	for name, value := range args {
		property, ok := properties[name].(object)
		if !ok {
			return false
		}
		switch property["type"] {
		case "string":
			_, ok = value.(string)
		case "boolean":
			_, ok = value.(bool)
		case "number":
			_, ok = value.(float64)
		case "integer":
			ok = integer(value, -maxID, maxID)
		}
		if !ok {
			return false
		}
	}
	return true
}

// Verified module descriptors can publish structured arguments. Device
// publications use the primitive capabilityDescriptor contract above.
// Core revalidates argument types and nested selectors against its own
// contract. Admission here checks the outer argument names and requirements.
func validCoreArguments(definition, args object) bool {
	tool, ok := definition["tool"].(object)
	if !ok || args == nil {
		return false
	}
	params, ok := tool["parameters"].(object)
	if !ok {
		return false
	}
	properties, ok := params["properties"].(object)
	if !ok {
		return false
	}
	required, ok := params["required"].([]any)
	if !ok {
		return false
	}
	for _, key := range required {
		name, ok := key.(string)
		if !ok {
			return false
		}
		if _, exists := args[name]; !exists {
			return false
		}
	}
	for name := range args {
		if _, ok := properties[name]; !ok {
			return false
		}
	}
	return true
}

func validPublicationContext(v any) bool {
	ctx, ok := v.(object)
	if !ok || ctx == nil || len(ctx) > 8 {
		return false
	}
	for key, value := range ctx {
		s, ok := value.(string)
		if !isCapabilityID(key) || !ok || s == "" || utf8.RuneCountInString(s) > 128 || strings.IndexFunc(s, unicode.IsControl) >= 0 {
			return false
		}
	}
	return true
}

func capabilityDescriptors(raw []any) ([]object, bool) {
	return (relayPayloadPolicy{}).descriptors(raw, false)
}

func (d relayPayloadPolicy) descriptors(raw []any, core bool) ([]object, bool) {
	if len(raw) > maxCapabilities {
		return nil, false
	}
	items := make([]object, 0, len(raw))
	seen := make(map[string]bool, len(raw))
	for _, value := range raw {
		definition, ok := value.(object)
		if !ok {
			return nil, false
		}
		if core {
			_, savedProgram := definition["saved_program"]
			_, activityScoped := definition["activity_scoped"]
			if savedProgram || activityScoped {
				return nil, false
			}
			if purpose, exists := definition["purpose"]; exists {
				if d.Purpose == nil {
					return nil, false
				}
				markerName, valid := d.Purpose(purpose)
				if !valid || definition["readOnly"] != true {
					return nil, false
				}
				marker := "purpose:" + markerName
				if seen[marker] {
					return nil, false
				}
				seen[marker] = true
				definition = maps.Clone(definition)
				delete(definition, "purpose")
			}
		}
		descriptor, ok := capabilityDescriptor(definition)
		if !ok && core {
			descriptor, ok = d.structured(definition)
		}
		if !ok {
			return nil, false
		}
		id := descriptor["id"].(string)
		name := "tool:" + descriptor["tool"].(object)["name"].(string)
		if seen[id] || seen[name] {
			return nil, false
		}
		seen[id] = true
		seen[name] = true
		items = append(items, value.(object))
	}
	return items, true
}

func (s *voiceService) publishCapabilities(p *voiceAttachment, cmd command) error {
	reply := object{"type": "capability_publish_reply", "request_id": cmd.data["request_id"], "result": "invalid"}
	if p.capabilityProvider == "" {
		reply["result"] = "unavailable"
		return p.send(reply)
	}
	if cmd.invalidCapabilityBody {
		return p.send(reply)
	}
	items, ok := capabilityDescriptors(cmd.data["capabilities"].([]any))
	publicationContext := cmd.data["context"].(object)
	// An activity observer publishes only the identity that owns its activity.
	// It cannot expose device tools or overwrite its enrollment's device label.
	if !ok || (p.activityObserver && (len(items) != 0 || len(publicationContext) != 0)) || slices.ContainsFunc(items, func(d object) bool {
		return !capabilityVisible(d, p.savedPrograms, p.savedShortcuts) || d["activity_scoped"] == true && !p.clientActivityAccess()
	}) {
		return p.send(reply)
	}
	next := &capabilityPublication{peer: p, revision: newConversationID(), descriptors: items, context: publicationContext}
	encoded, err := json.Marshal(s.capabilityAvailability(p, next, true, true))
	if err != nil || len(encoded)+1 > maxLine {
		return p.send(reply)
	}
	var unsent []*capabilityCall
	for _, call := range s.capabilityCalls {
		if call.selection.publication.peer == p && call.state.CompareAndSwap(capabilityQueued, capabilityRetired) {
			unsent = append(unsent, call)
		}
	}
	previous := p.publication
	p.publication = next
	p.clientActivity = nil
	s.retireClientActivityOwner(p, true)
	if _, attached := s.peers[p]; !attached {
		return net.ErrClosed
	}
	label, _ := next.context["device"].(string)
	if name := savedProgramWords(label); name != "" {
		if s.deviceLabels == nil {
			s.deviceLabels = make(map[[16]byte]string)
		}
		s.deviceLabels[p.capabilityEnrollment.device] = name
	}
	if previous != nil {
		s.retirePublishedReadSpeech(coreRelayReadSpeech{device: previous})
		if _, attached := s.peers[p]; !attached {
			return net.ErrClosed
		}
	}
	reply["result"], reply["provider_id"], reply["publication_id"] = "ok", p.capabilityProvider, next.revision
	if err := p.send(reply); err != nil {
		return err
	}
	for _, call := range unsent {
		if s.capabilityCalls[call.id] == call {
			s.finishCapability(call, "rejected", "capability_unavailable", nil, true)
		}
	}
	s.broadcastCapabilities()
	s.refreshSavedProgramIfChanged()
	return nil
}

// One bounded snapshot goes on the attachment's existing writer, without a
// shared sequence number. Unnegotiated peers continue to see contiguous events.
func (s *voiceService) capabilityAvailability(replace *voiceAttachment, next *capabilityPublication, programs, shortcuts bool) object {
	providers := make([]object, 0)
	for p := range s.peers {
		publication := p.publication
		if p == replace {
			publication = next
		}
		if !p.capabilityAccess() || publication == nil || len(publication.descriptors) == 0 {
			continue
		}
		items := slices.DeleteFunc(slices.Clone(publication.descriptors), func(d object) bool { return d["activity_scoped"] == true })
		if !shortcuts {
			items = slices.DeleteFunc(slices.Clone(items), func(d object) bool {
				return !capabilityVisible(d, programs, false)
			})
		}
		if len(items) != 0 {
			providers = append(providers, object{"provider_id": p.capabilityProvider, "capabilities": items})
		}
	}
	slices.SortFunc(providers, func(a, b object) int {
		return cmp.Compare(a["provider_id"].(string), b["provider_id"].(string))
	})
	return object{"type": "capability_availability", "conversation_id": s.shared.ID(), "providers": providers}
}

func (s *voiceService) broadcastCapabilities() {
	base := s.capabilityAvailability(nil, nil, false, false)
	programs := s.capabilityAvailability(nil, nil, true, false)
	shortcuts := s.capabilityAvailability(nil, nil, true, true)
	var failed []*voiceAttachment
	for p := range s.peers {
		frame := base
		if p.savedShortcuts {
			frame = shortcuts
		} else if p.savedPrograms {
			frame = programs
		}
		if p.capabilityAccess() && p.send(frame) != nil {
			failed = append(failed, p)
		}
	}
	for _, p := range failed {
		s.detach(p)
	}
}

func (p *voiceAttachment) capabilityAccess() bool {
	return p.capabilityNegotiated && p.hello && p.capabilityEnrollment.active() && !pairingRevoked(p.conn)
}

// Resolver identity comes from captured input and authenticated enrollment,
// never from an advertised tool name or a claimed device in a publication.
func (s *voiceService) selectCapability(id string, input, target *[16]byte, localOnly bool) (capabilitySelection, string) {
	var local, remote []capabilitySelection
	for p := range s.peers {
		if !p.capabilityAccess() || p.publication == nil {
			continue
		}
		device := p.capabilityEnrollment.device
		if target != nil && device != *target {
			continue
		}
		for _, definition := range p.publication.descriptors {
			if definition["id"] != id || definition["readOnly"] != true || definition["activity_scoped"] == true {
				continue
			}
			selected := capabilitySelection{p.publication, definition}
			if target != nil || input != nil && device == *input {
				local = append(local, selected)
			} else if !localOnly {
				remote = append(remote, selected)
			}
		}
	}
	if len(local) == 0 {
		local = remote
	}
	switch len(local) {
	case 0:
		return capabilitySelection{}, "capability_unavailable"
	case 1:
		return local[0], ""
	default:
		return capabilitySelection{}, "capability_ambiguous"
	}
}

func (s *voiceService) invokeCapability(selected capabilitySelection, conversation, operationID string, args object, settle func(string, object)) bool {
	return s.invokeDeviceCapability(selected, conversation, operationID, args, func(result, _ string, output object) {
		if settle != nil {
			settle(result, output)
		}
	}, nil)
}

func (s *voiceService) invokeDeviceCapability(selected capabilitySelection, conversation, operationID string, args object, settle func(string, string, object), authorization *capabilityAuthorization) bool {
	return s.invokeCapabilityCall(selected, conversation, operationID, args, settle, authorization, nil)
}

const spatialCapability = "spatial-observation"

// Only the voice owner adds turn identity, after validating model arguments.
func (g *generation) spatialArgs(p *voiceAttachment, operationID string) object {
	if g == nil || p == nil || g.origin != p || g.epoch != p.epoch || g.spatialOperation != operationID || g.spatialUtterance <= 0 {
		return nil
	}
	return object{"operation_id": operationID, "utterance_id": g.spatialUtterance}
}

func (s *voiceService) invokeCapabilityCall(selected capabilitySelection, conversation, operationID string, args object, settle func(string, string, object), authorization *capabilityAuthorization, activity *clientActivityCall) bool {
	publication := selected.publication
	readOnly := selected.definition["readOnly"] == true
	if publication == nil || conversation == "" || conversation != s.shared.ID() ||
		!operation(operationID) || (!readOnly && (authorization == nil || selected.definition["saved_program"] == nil)) ||
		len(s.capabilityCalls) >= MaxVoiceAttachments || s.nextCapabilityCall == maxCapabilityCallID ||
		args == nil || !validCapabilityArguments(selected.definition, args) {
		return false
	}
	p := publication.peer
	if _, attached := s.peers[p]; !attached || !p.capabilityAccess() || p.publication != publication {
		return false
	}
	if (selected.definition["activity_scoped"] == true) != (activity != nil) {
		return false
	}
	if isSavedShortcut(selected.definition) &&
		(!p.savedShortcuts || authorization == nil || authorization.origin == nil || !authorization.origin.savedShortcuts) {
		return false
	}
	if selected.definition["id"] == spatialCapability {
		if !readOnly || len(args) != 0 || activity != nil {
			return false
		}
		args = s.generation.spatialArgs(p, operationID)
		if args == nil {
			return false
		}
	}
	s.nextCapabilityCall++
	id := strconv.FormatUint(s.nextCapabilityCall, 10)
	call := &capabilityCall{selection: selected, conversation: conversation, operation: operationID, id: id, settle: settle, authorization: authorization, activity: activity}
	// A voice call keeps its admitting request alongside the existing
	// device-specific authorization. Private Activity jobs own their own turn.
	if g := s.generation; g != nil && s.operation != nil && operationID == s.operation.state.id &&
		(activity == nil || activity.turn == g.clientTurn) && (authorization == nil || authorization.operation == s.operation && authorization.epoch == g.epoch) {
		call.owner = g.tools.Owner
	}
	call.frame = object{
		"type": "capability_invoke", "conversation_id": conversation, "call_id": id, "provider_id": p.capabilityProvider,
		"publication_id": publication.revision, "capability_id": selected.definition["id"], "arguments": args, "read_only": readOnly,
	}
	if activity != nil {
		call.frame["activity_incarnation"] = activity.turn.activity.incarnation
		call.frame["definition_revision"] = activity.turn.activity.definition.revision
		call.frame["scope_revision"] = strconv.FormatUint(activity.turn.serial, 10)
	}
	encoded, err := json.Marshal(call.frame)
	if err != nil || len(encoded)+1 > maxLine || p.enqueue(deliveryItem{capability: call}) != nil {
		return false
	}
	if s.capabilityCalls == nil {
		s.capabilityCalls = make(map[string]*capabilityCall)
	}
	s.capabilityCalls[id] = call
	call.timer = time.AfterFunc(capabilityTimeout, func() { s.post(s.ctx, capabilityExpired{id}) })
	return true
}

type capabilityExpired struct{ id string }

func (s *voiceService) receiveCapabilityResult(p *voiceAttachment, cmd command) {
	m := cmd.data
	call := s.capabilityCalls[m["call_id"].(string)]
	if call == nil || call.selection.publication.peer != p || call.state.Load() != capabilityWriting ||
		call.conversation != s.shared.ID() && call.owner == nil || m["conversation_id"] != call.conversation ||
		m["provider_id"] != p.capabilityProvider || m["publication_id"] != call.selection.publication.revision {
		return
	}
	if policy, ok := call.selection.definition["saved_program"].(object); ok {
		s.settleSavedProgramCapability(call, policy, m)
		return
	}
	if call.activity != nil && m["result"] == "unknown" {
		s.finishCapability(call, "unknown", "capability_result_unknown", nil, true)
		return
	}
	if call.activity == nil && (m["result"] == "unknown" || m["reason"] != nil) {
		return
	}
	if m["result"] == "rejected" {
		s.finishCapability(call, "rejected", "capability_rejected", nil, true)
		return
	}
	output := m["output"].(object)
	if call.activity != nil {
		encoded, err := json.Marshal(output)
		if err != nil || len(encoded) > maxActivityResultBytes {
			s.finishCapability(call, "unknown", "capability_result_unknown", nil, true)
			return
		}
	}
	if call.selection.definition["id"] == deviceClockCapability && !validDeviceClockResult(output) {
		s.finishCapability(call, "rejected", "capability_invalid_result", nil, true)
		return
	}
	s.finishCapability(call, "executed", "capability_executed", output, true)
}

// Finish an unclaimed call without interrupting a writer that already owns settlement.
func (s *voiceService) retireQueuedCapability(call *capabilityCall, publish bool) {
	if call.state.CompareAndSwap(capabilityQueued, capabilityRetired) {
		s.finishCapability(call, "rejected", "capability_unavailable", nil, publish)
	}
}

func (s *voiceService) retireCapability(call *capabilityCall, publish bool) {
	result, reason := "rejected", "capability_unavailable"
	if call.state.Swap(capabilityRetired) == capabilityWriting {
		result, reason = "unknown", "capability_result_unknown"
	}
	s.finishCapability(call, result, reason, nil, publish)
}

func (s *voiceService) finishCapability(call *capabilityCall, result, reason string, output object, publish bool) {
	call.state.Store(capabilityRetired)
	call.timer.Stop()
	delete(s.capabilityCalls, call.id)
	if publish && call.conversation == s.shared.ID() && (call.activity == nil || !call.activity.private) {
		// Only the public settlement of a current Activity turn qualifies.
		// Its tool payload and any spoken live state never enter restored context.
		var turn uint64
		if g := s.generation; result == "executed" && call.activity != nil && g != nil && !g.retired && g.clientTurn != nil && g.clientTurn == call.activity.turn && g.clientTurn.observationCurrent() {
			if g.memoryContext == nil || g.memoryContext.activity == "" {
				turn = g.token
			}
			id, _ := call.selection.definition["id"].(string)
			tool, _ := call.selection.definition["tool"].(object)
			description, _ := tool["description"].(string)
			s.observeOutcome(g.maintenanceRef, g.clientTurn.activity, id, description)
		}
		s.recordExchange(object{"type": "outcome", "record": object{
			"operation_id": call.operation, "trace_id": "capability-" + call.id, "intent_id": call.selection.definition["id"],
			"result": result, "reason": reason,
		}}, nil, turn)
	}
	if publish && call.settle != nil {
		call.settle(result, reason, output)
	}
}

func (s *voiceService) detachCapabilities(p *voiceAttachment) {
	wasPublished := p.publication != nil && len(p.publication.descriptors) != 0
	previous := p.publication
	p.publication = nil
	p.clientActivity = nil
	s.retireClientActivityOwner(p, true)
	if previous != nil {
		s.retirePublishedReadSpeech(coreRelayReadSpeech{device: previous})
	}
	for _, call := range s.capabilityCalls {
		if call.selection.publication.peer == p {
			s.retireCapability(call, true)
		}
	}
	if wasPublished {
		s.broadcastCapabilities()
		s.refreshSavedProgramIfChanged()
	}
}
