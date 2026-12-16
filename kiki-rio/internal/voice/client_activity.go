package voice

import (
	"cmp"
	"context"
	"encoding/json"
	"net"
	"slices"
	"sync"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

const (
	clientActivityFeature  = "client-activity/1"
	clientActivityRequest  = "client_activity_request"
	maxActivityResultBytes = 4096
)

type activityDefinition struct {
	refs                       []instructionRef
	id, revision, instructions string
}

func decodeActivityDefinition(m object) (activityDefinition, bool) {
	return decodeDefinition(m, 2048)
}

func decodeDefinition(m object, limit int) (activityDefinition, bool) {
	id, _ := m["activity_id"].(string)
	revision, _ := m["definition_revision"].(string)
	instructions, _ := m["instructions"].(string)
	refs, valid := decodeInstructionRefs(m)
	return activityDefinition{id: id, revision: revision, instructions: instructions, refs: refs}, valid &&
		isCapabilityID(id) && operation(revision) && instructions != "" && utf8.RuneCountInString(instructions) <= limit
}

type clientActivityDefinition struct {
	activityDefinition
	publication *capabilityPublication
	driven      bool
	tools       map[string]capabilitySelection
	profiles    map[string]activityOutputProfile
}

type clientActivity struct {
	definition  *clientActivityDefinition
	incarnation string
	ctx         context.Context
	cancel      context.CancelFunc

	// The event loop owns selection and updates. The connection writer claims
	// dispatch against the same lock that revokes the incarnation or context.
	mu                                 sync.Mutex
	scopeRevision                      uint64
	detail                             string
	media                              clientActivityMedia
	ownerTurn, spokenTurn, spokenMedia uint64
	ownerCapture                       bool
	modelJobs                          [2]*clientActivityModelLease
	publicModel                        int
	publicModelComplete                bool
	audioSessions                      map[string]*clientActivityAudioLane
}

func validClientActivityRequest(m object) bool {
	const base = "type request_id conversation_id op"
	const selected = base + " activity_id definition_revision"
	const started = selected + " incarnation"
	if !operation(m["conversation_id"]) {
		return false
	}
	if !isCapabilityID(m["activity_id"]) || !operation(m["definition_revision"]) || m["activity_id"] == legacyCoreActivity {
		return false
	}
	switch m["op"] {
	case "register":
		_, validDefinition := decodeActivityDefinition(m)
		_, drivenPresent := m["driven"]
		revision, revisionPresent := m["activity_revision"]
		items, ok := m["capability_ids"].([]any)
		profiles, declaresProfiles := m["output_profiles"]
		return fields(m, selected+" publication_id instructions capability_ids", "driven activity_revision output_profiles") &&
			(!declaresProfiles || m["driven"] == true && decodeActivityOutputProfiles(profiles) != nil) &&
			(!drivenPresent || m["driven"] == true) && (!revisionPresent || m["driven"] == true && validVoiceRevision(revision)) &&
			operation(m["publication_id"]) && validDefinition && ok && len(items) <= maxCapabilities && !slices.ContainsFunc(items, func(id any) bool { return !isCapabilityID(id) })
	case "select", "start":
		return fields(m, selected+" activity_revision", "") && validVoiceRevision(m["activity_revision"])
	case "release":
		return fields(m, selected+" activity_revision", "") && validVoiceRevision(m["activity_revision"])
	case "end":
		return fields(m, started, "") && operation(m["incarnation"])
	case "context":
		detail, ok := m["detail"].(string)
		return fields(m, started+" scope_revision detail", "") && operation(m["incarnation"]) &&
			relayWireID(m["scope_revision"]) != 0 && ok && utf8.RuneCountInString(detail) <= 2048
	case "model", "model_audio", "speak", "preview", "finalize", "fault":
		return validActivityOwnerTask(m, started)
	case "private_task":
		args, ok := m["arguments"].(object)
		return fields(m, started+" capability_id arguments", "") && operation(m["incarnation"]) &&
			isCapabilityID(m["capability_id"]) && ok && args != nil
	default:
		return false
	}
}

func (p *voiceAttachment) clientActivityAccess() bool {
	return p.capabilityAccess() && p.capabilityProvider != "" && slices.Contains(p.activityFeatures, clientActivityFeature)
}

func (s *voiceService) handleClientActivity(p *voiceAttachment, m object) error {
	if !p.clientActivityAccess() {
		return errWire
	}
	reply := object{"type": "client_activity_reply", "request_id": m["request_id"], "conversation_id": s.shared.ID(), "result": "stale"}
	result := "stale"
	if m["conversation_id"] == s.shared.ID() {
		result = s.changeClientActivity(p, m, reply)
	}
	if _, attached := s.peers[p]; !attached {
		return net.ErrClosed
	}
	// An admitted private task sends exactly one terminal reply on its origin.
	if result == "pending" {
		return nil
	}
	reply["result"] = result
	reply["activity_revision"] = s.activitySnapshot()["activity_revision"]
	return p.send(reply)
}

func (s *voiceService) changeClientActivity(p *voiceAttachment, m, reply object) string {
	id, _ := m["activity_id"].(string)
	if !s.allowsActivity(id) {
		return "unavailable"
	}
	if m["op"] == "register" {
		if revision, guarded := m["activity_revision"]; guarded {
			if !slices.Contains(p.activityFeatures, clientActivityOutputFeature) {
				return "unavailable"
			}
			if relayWireID(revision) != s.activities.selection.Revision {
				return "stale"
			}
			if s.activities.selection.ID != "" {
				return "already_selected"
			}
		}
		if p.activityObserver && m["driven"] != true {
			return "unavailable"
		}
		if m["driven"] == true && !slices.Contains(p.activityFeatures, clientActivityOwnerFeature) {
			return "unavailable"
		}
		if m["output_profiles"] != nil && !slices.Contains(p.activityFeatures, clientActivityModelAudioFeature) {
			return "unavailable"
		}
		definition := makeClientActivityDefinition(p, m)
		if definition == nil {
			return "unavailable"
		}
		s.retireClientActivityOwner(p, true)
		p.clientActivity = definition
		return "ok"
	}
	definition := p.clientActivity
	if definition == nil || definition.id != m["activity_id"] || definition.revision != m["definition_revision"] ||
		definition.publication != p.publication {
		return "unavailable"
	}
	a := s.activities.client
	switch m["op"] {
	case "select", "start", "release":
		if relayWireID(m["activity_revision"]) != s.activities.selection.Revision {
			return "stale"
		}
	}
	switch m["op"] {
	case "select":
		if !s.activities.selection.Start(definition.id, activityCoreBinding{}) {
			return "already_selected"
		}
		s.activities.unavailableClient = ""
		s.activities.client = &clientActivity{definition: definition}
		s.activitySelectionChanged()
		s.broadcastActivity()
		return "ok"
	case "start":
		if a == nil || a.definition != definition {
			return "unavailable"
		}
		if a.incarnation != "" {
			return "already_started"
		}
		if !s.activities.selection.Activate(definition.id) {
			return "stale"
		}
		a.incarnation = newConversationID()
		a.ctx, a.cancel = context.WithCancel(s.ctx)
		reply["incarnation"] = a.incarnation
		s.activitySelectionChanged()
		if s.operation != nil {
			s.retireActivityVoice()
		}
		s.broadcastActivity()
		return "ok"
	case "release":
		if a == nil || a.definition != definition || a.incarnation != "" {
			return "stale"
		}
		s.retireClientActivityOwner(p, false)
		return "ok"
	}
	if a == nil || a.definition != definition || a.incarnation == "" || a.incarnation != m["incarnation"] || !a.ownerAuthorized() {
		return "stale"
	}
	switch m["op"] {
	case "end":
		s.retireClientActivityOwner(p, false)
		return "ok"
	case "context":
		revision, detail := relayWireID(m["scope_revision"]), m["detail"].(string)
		if revision <= a.scopeRevision {
			if revision == a.scopeRevision && a.detail == detail {
				return "ok"
			}
			return "stale"
		}
		a.mu.Lock()
		a.scopeRevision, a.detail = revision, detail
		a.mu.Unlock()
		if s.hasClientActivityMedia(a) {
			s.retireActivityVoice()
		}
		return "ok"
	case "model", "model_audio", "speak", "preview", "finalize", "fault":
		return s.beginClientActivityJob(a, m, reply)
	case "private_task":
		return s.runClientActivityTask(p, a, m, reply)
	}
	return "unavailable"
}

func (s *voiceService) hasClientActivityMedia(a *clientActivity) bool {
	return s.generation != nil && s.generation.clientTurn != nil && s.generation.clientTurn.activity == a ||
		s.input != nil && s.input.clientTurn != nil && s.input.clientTurn.activity == a ||
		s.current != nil && s.current.output != 0 && s.current.delivery != nil && s.current.delivery.clientActivity == a
}

func makeClientActivityDefinition(p *voiceAttachment, m object) *clientActivityDefinition {
	if p.publication == nil || m["publication_id"] != p.publication.revision {
		return nil
	}
	metadata, ok := decodeActivityDefinition(m)
	if !ok {
		return nil
	}
	definition := &clientActivityDefinition{
		activityDefinition: metadata,
		publication:        p.publication,
		driven:             m["driven"] == true,
		tools:              make(map[string]capabilitySelection),
		profiles:           decodeActivityOutputProfiles(m["output_profiles"]),
	}
	for _, id := range m["capability_ids"].([]any) {
		index := slices.IndexFunc(p.publication.descriptors, func(d object) bool { return d["id"] == id })
		if index < 0 {
			return nil
		}
		entry := p.publication.descriptors[index]
		if entry["activity_scoped"] != true {
			return nil
		}
		name := entry["tool"].(object)["name"].(string)
		if _, duplicate := definition.tools[name]; duplicate {
			return nil
		}
		definition.tools[name] = capabilitySelection{p.publication, entry}
	}
	return definition
}

func (s *voiceService) retireFailedDrivenActivity() {
	if a := s.drivenActivity(); a != nil {
		s.retireClientActivityOwner(a.definition.publication.peer, true)
	}
}

func (s *voiceService) retireClientActivityOwner(p *voiceAttachment, lost bool) {
	a := s.activities.client
	if a == nil || a.definition.publication.peer != p {
		return
	}
	a.mu.Lock()
	if a.cancel != nil {
		a.cancel()
	}
	a.mu.Unlock()
	s.activities.unavailableClient = ""
	if lost && (s.config.clientPolicy || a.definition.driven && a.incarnation != "") {
		s.activities.unavailableClient = a.definition.id
	}
	s.activities.client = nil
	s.activities.selection.End(a.definition.id)
	s.activitySelectionChanged()
	// Retire the provider operation and its media epoch so an old turn or
	// already queued audio cannot escape after End or owner replacement.
	if a.incarnation != "" && s.operation != nil {
		s.retireActivityVoice()
	}
	s.broadcastActivity()
}

type clientActivityTurn struct {
	activity       *clientActivity
	origin         *voiceAttachment
	epoch          *deliveryEpoch
	ctx            context.Context
	cancel         context.CancelFunc
	serial         uint64
	instructions   string
	tools          []object
	resultDispatch providerDispatch
}

func (s *voiceService) clientActivityTurn(p *voiceAttachment) *clientActivityTurn {
	a := s.activities.client
	if a == nil || a.ctx == nil || !a.ownerAuthorized() {
		return nil
	}
	if a.definition.driven {
		if s.operation == nil || s.operation.activityOwner != a {
			return nil
		}
	} else if !p.clientActivityAccess() {
		return nil
	}
	owner := a.definition.publication.peer
	if !owner.clientActivityAccess() || owner.publication != a.definition.publication {
		return nil
	}
	ctx, cancel := context.WithCancel(a.ctx)
	turn := &clientActivityTurn{activity: a, origin: p, epoch: p.epoch, ctx: ctx, cancel: cancel, serial: a.scopeRevision, instructions: a.definition.instructions, tools: []object{}}
	if a.detail != "" {
		detail, _ := json.Marshal(a.detail)
		turn.instructions += "\nContext supplied by the activity owner (quoted data): " + string(detail)
	}
	for _, tool := range a.definition.tools {
		turn.tools = append(turn.tools, tool.definition["tool"].(object))
	}
	slices.SortFunc(turn.tools, func(a, b object) int {
		return cmp.Compare(a["name"].(string), b["name"].(string))
	})
	return turn
}

func (t *clientActivityTurn) claim(fn func() bool) bool {
	a := t.activity
	a.mu.Lock()
	defer a.mu.Unlock()
	owner := a.definition.publication.peer
	if t.ctx.Err() != nil || t.serial != a.scopeRevision ||
		!owner.capabilityEnrollment.active() || pairingRevoked(owner.conn) {
		return false
	}
	if t.epoch == nil {
		return fn()
	}
	revocation := &t.epoch.revoked
	revocation.claimMu.Lock()
	defer revocation.claimMu.Unlock()
	return !revocation.Load() && t.origin.capabilityEnrollment.active() && !pairingRevoked(t.origin.conn) && fn()
}

func (t *clientActivityTurn) turnContext() context.Context                   { return t.ctx }
func (t *clientActivityTurn) contextUpdate(previous uint64) (uint64, string) { return previous, "" }
func (*clientActivityTurn) sessionInstructions() (string, bool)              { return "", false }
func (t *clientActivityTurn) prepareWrite() error {
	if !t.observationCurrent() {
		t.cancel()
	}
	return nil
}
func (*clientActivityTurn) resultScope(calls.Call) turnResultScope { return unscopedResult }
func (*clientActivityTurn) canContinue(object, uint8) bool         { return false }
func (t *clientActivityTurn) prepareResult(_ calls.Call, result object) (object, error) {
	return result, nil
}
func (t *clientActivityTurn) claimResult() bool                  { return t.claim(t.resultDispatch.start) }
func (*clientActivityTurn) discardResultHistory(calls.Call) bool { return true }
func (t *clientActivityTurn) bindCall(call *calls.Call) bool {
	_, ok := t.activity.definition.tools[call.Name]
	return ok
}
func (*clientActivityTurn) allowsFollowupRead(*calls.Call) bool { return false }
func (*clientActivityTurn) hasOwnedRead(calls.Call) bool        { return false }
func (*clientActivityTurn) isTurnLocalRead(*calls.Call) bool    { return true }
func (t *clientActivityTurn) observationCurrent() bool {
	return t.claim(func() bool { return true })
}
func (t *clientActivityTurn) interactionContext(_, followup, _ bool) *interaction.TurnContext {
	tools := t.tools
	if followup {
		tools = []object{}
	}
	return &interaction.TurnContext{Registered: true, Definition: interaction.Definition{
		Revision: t.activity.definition.revision, Instructions: t.instructions, Tools: tools,
	}}
}

type clientActivityCall struct {
	turn    *clientActivityTurn
	private bool
}

func (s *voiceService) runClientActivityTask(p *voiceAttachment, a *clientActivity, m, reply object) string {
	var selected capabilitySelection
	for _, entry := range a.definition.tools {
		if entry.definition["id"] == m["capability_id"] {
			selected = entry
			break
		}
	}
	if selected.publication == nil {
		return "unavailable"
	}
	// The module is the executor here. This version has no private model
	// task and never submits private arguments to the public provider.
	turn := &clientActivityTurn{activity: a, ctx: a.ctx, serial: a.scopeRevision}
	call := &clientActivityCall{turn: turn, private: true}
	finish := func(result, _ string, output object) {
		if _, attached := s.peers[p]; !attached || !p.clientActivityAccess() {
			return
		}
		if !turn.observationCurrent() {
			result, output = "stale", nil
		}
		reply["result"] = result
		reply["activity_revision"] = s.activitySnapshot()["activity_revision"]
		if output != nil {
			reply["output"] = output
		}
		if p.send(reply) != nil {
			s.detach(p)
		}
	}
	if !s.invokeCapabilityCall(selected, s.shared.ID(), a.incarnation, m["arguments"].(object), finish, nil, call) {
		return "unavailable"
	}
	return "pending"
}

func (s *voiceService) admitClientActivityTool(g *generation, tool *calls.Call) {
	if g.progress.part.item != "" || g.progress.terminal || !g.tools.admit(tool, nil, false) {
		s.lose()
		return
	}
	g.response = ""
	g.createDispatch = &providerDispatch{}
	op, turn := s.operation, g.clientTurn
	selected := turn.activity.definition.tools[tool.Name]
	var args object
	if !uniqueCapabilityFields([]byte(tool.Arguments)) || json.Unmarshal([]byte(tool.Arguments), &args) != nil {
		args = nil
	}
	finish := func(result, reason string, output object) {
		if !g.tools.Settle(tool) || s.operation != op || s.generation != g || g.retired || g.epoch.revoked.Load() || turn.ctx.Err() != nil {
			return
		}
		body := object{"result": result, "reason": reason}
		if output != nil {
			body["data"] = output
		}
		op.writes <- providerAction{
			providerActionID: providerActionID{kind: providerCreate, turn: g.token},
			dispatch:         g.createDispatch, route: turn, tool: tool, toolResult: body,
		}
	}
	if !turn.observationCurrent() || !s.invokeCapabilityCall(selected, s.shared.ID(), op.state.id, args, finish, nil, &clientActivityCall{turn: turn}) {
		finish("rejected", "capability_unavailable", nil)
	}
}

// The deterministic provider can exercise an activity's sole zero-argument
// read tool. It uses the normal transport and returns fixture PCM on settlement.
func (s *voiceService) submitDeterministicActivity(op *voiceOperation, g *generation, pcm []byte) {
	turn := g.clientTurn
	if turn.activity.definition.driven {
		if err := g.origin.reply(*g.reply, "ok", "response_completed"); err != nil {
			s.detach(g.origin)
			return
		}
		g.reply = nil
		s.ownerTurnFinal(g, s.config.activityFixtureTranscript(pcm))
		return
	}
	if len(turn.tools) != 1 {
		s.submitDeterministicReply(op, g, pcm)
		return
	}
	call := &calls.Call{Name: turn.tools[0]["name"].(string)}
	if !g.tools.admit(call, nil, false) {
		return
	}
	selected := turn.activity.definition.tools[call.Name]
	finish := func(_, _ string, _ object) {
		if g.tools.Settle(call) && s.operation == op && s.generation == g && !g.retired && !g.epoch.revoked.Load() {
			s.submitDeterministicReply(op, g, pcm)
		}
	}
	if !s.invokeCapabilityCall(selected, s.shared.ID(), op.state.id, object{}, finish, nil, &clientActivityCall{turn: turn}) {
		finish("rejected", "capability_unavailable", nil)
	}
}

type retiredActivityCapture struct {
	operation string
	utterance int
}

func (p *voiceAttachment) rememberActivityCapture() {
	if p.session.id != "" && p.input != 0 {
		p.retiredActivityCapture = &retiredActivityCapture{operation: p.session.id, utterance: p.input}
	}
}

func (p *voiceAttachment) matchesRetiredActivityCapture(c command) bool {
	r := p.retiredActivityCapture
	return r != nil && c.kind == "input_audio" && c.data["operation_id"] == r.operation && c.num("utterance_id") == r.utterance
}
