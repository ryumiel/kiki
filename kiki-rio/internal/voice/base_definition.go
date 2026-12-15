package voice

import (
	"context"
	"slices"
	"strconv"
	"strings"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

const (
	baseDefinitionFeature = "base-definition/1"
	baseDefinitionRequest = "base_definition_request"
	baseStatusPrimitive   = "conversation_status"
	baseGeneralFeature    = "general-definition/1"
)

type baseAuthor struct {
	peer        *voiceAttachment
	incarnation string
	ctx         context.Context
	retire      context.CancelFunc
}

func (a *baseAuthor) active() bool {
	return a.ctx.Err() == nil && a.peer.capabilityEnrollment.active() && !pairingRevoked(a.peer.conn)
}

type baseDefinition struct {
	author      *baseAuthor
	sourceToken string
	definition  interaction.Definition
	primitives  map[string]string
	general     bool
}

func validBaseDefinitionRequest(m object) bool {
	const envelope = "type request_id conversation_id op"
	const expected = " expected_incarnation expected_revision"
	if !operation(m["conversation_id"]) || !integer(m["request_id"], 1, maxID) {
		return false
	}
	switch m["op"] {
	case "status":
		return fields(m, envelope, "")
	case "register":
		return fields(m, envelope+" definition", "") && validBaseDefinition(m["definition"])
	case "replace":
		return fields(m, envelope+expected+" definition", "") && operation(m["expected_incarnation"]) &&
			operation(m["expected_revision"]) && validBaseDefinition(m["definition"])
	case "retire":
		return fields(m, envelope+expected, "") && operation(m["expected_incarnation"]) && operation(m["expected_revision"])
	}
	return false
}

func validBaseDefinition(value any) bool {
	d, ok := value.(object)
	if !ok || !fields(d, "instructions tools output_profile", "source_token") ||
		!baseText(d["instructions"], 8192, true) || d["output_profile"] != "provider_audio" {
		return false
	}
	if token, exists := d["source_token"]; exists && !baseText(token, 128, false) {
		return false
	}
	tools, ok := d["tools"].([]any)
	if !ok || len(tools) > 8 {
		return false
	}
	names := make(map[string]bool, len(tools))
	for _, value := range tools {
		tool, ok := value.(object)
		if !ok || !fields(tool, "name description primitive", "") || basePrimitives[primitiveName(tool)] == nil ||
			!baseText(tool["description"], 256, false) {
			return false
		}
		name, ok := tool["name"].(string)
		if !ok || !validBaseToolName(name) || names[name] {
			return false
		}
		names[name] = true
	}
	return true
}

func validBaseToolName(name string) bool {
	if len(name) == 0 || len(name) > 64 || name[0] < 'a' || name[0] > 'z' {
		return false
	}
	for _, ch := range name {
		if !(ch >= 'a' && ch <= 'z' || ch >= '0' && ch <= '9' || ch == '_') {
			return false
		}
	}
	return true
}

func baseText(value any, limit int, empty bool) bool {
	s, ok := value.(string)
	return ok && (empty || s != "") && !strings.ContainsRune(s, 0) && utf8.RuneCountInString(s) <= limit
}

func (s *voiceService) negotiateBaseDefinition(p *voiceAttachment, c command) {
	features, _ := c.data["optional_features"].([]any)
	p.negotiateGeneral(features)
	if s.config.mode == "general" && p.capabilityEnrollment.active() && slices.Contains(features, any(baseDefinitionFeature)) {
		p.activityFeatures = append(p.activityFeatures, baseDefinitionFeature)
		if s.config.immediate == nil && slices.Contains(features, any(baseGeneralFeature)) {
			p.activityFeatures = append(p.activityFeatures, baseGeneralFeature)
		}
	}
}

func (s *voiceService) handleBaseDefinition(p *voiceAttachment, m object) error {
	if !p.shared || !p.hello || !p.capabilityEnrollment.active() || !slices.Contains(p.activityFeatures, baseDefinitionFeature) {
		return errWire
	}
	reply := object{"type": "base_definition_reply", "request_id": m["request_id"], "conversation_id": s.shared.ID(), "result": "stale"}
	if m["conversation_id"] != s.shared.ID() {
		return p.send(reply)
	}
	_, paired := p.conn.(generalStore)
	rioOwned := paired || s.config.clientPolicy || slices.Contains(p.activityFeatures, baseGeneralFeature)
	if d, ok := m["definition"].(object); ok && rioOwned && (d["instructions"] != "" || d["source_token"] != nil) {
		reply["result"] = "definition_required"
		return p.send(reply)
	}
	if d, ok := m["definition"].(object); ok && !slices.Contains(p.activityFeatures, baseGeneralFeature) {
		for _, value := range d["tools"].([]any) {
			if primitiveName(value.(object)) != baseStatusPrimitive {
				return errWire
			}
		}
	}
	p.baseSession = true
	current := s.activeBaseDefinition()
	switch m["op"] {
	case "status":
		reply["result"] = "definition_required"
		if current != nil {
			reply["result"] = "ok"
			if current.author.peer == p {
				setBaseReplyIdentity(reply, current)
			}
		}
	case "register":
		reply["result"] = "conflict"
		if current == nil {
			ctx, cancel := context.WithCancel(s.ctx)
			author := &baseAuthor{peer: p, incarnation: newConversationID(), ctx: ctx, retire: cancel}
			s.installBaseDefinition(author, m["definition"].(object), reply)
			s.launch(func() {
				select {
				case <-p.capabilityEnrollment.revoked:
					s.post(author.ctx, baseAuthorRevoked{author})
				case <-author.ctx.Done():
				}
			})
		}
	case "replace", "retire":
		reply["result"] = "conflict"
		if current != nil && current.author.peer == p && current.author.incarnation == m["expected_incarnation"] && current.definition.Revision == m["expected_revision"] {
			if m["op"] == "replace" {
				s.installBaseDefinition(current.author, m["definition"].(object), reply)
			} else {
				s.retireBaseDefinition(current.author)
				reply["result"] = "ok"
			}
		}
	}
	return p.send(reply)
}

func (s *voiceService) installBaseDefinition(author *baseAuthor, d object, reply object) {
	token, _ := d["source_token"].(string)
	definition := interaction.Definition{Revision: newConversationID(), Instructions: d["instructions"].(string), Tools: []object{}, LocalProposals: map[string]interaction.ProposalCategory{}}
	primitives := make(map[string]string)
	for _, value := range d["tools"].([]any) {
		tool := value.(object)
		name := tool["name"].(string)
		primitive := primitiveName(tool)
		definition.Tools = append(definition.Tools, object{
			"type": "function", "name": name, "description": tool["description"],
			"parameters": basePrimitives[primitive],
		})
		definition.LocalProposals[name] = interaction.ConversationProposal
		primitives[name] = primitive
	}
	s.baseDefinition = &baseDefinition{
		author: author, sourceToken: token, definition: definition, primitives: primitives,
		general: slices.Contains(author.peer.activityFeatures, baseGeneralFeature),
	}
	s.baseRequired = true
	reply["result"] = "ok"
	setBaseReplyIdentity(reply, s.baseDefinition)
}

func setBaseReplyIdentity(reply object, d *baseDefinition) {
	reply["incarnation"], reply["revision"] = d.author.incarnation, d.definition.Revision
}

type baseAuthorRevoked struct{ author *baseAuthor }

func (s *voiceService) activeBaseDefinition() *baseDefinition {
	d := s.baseDefinition
	if d != nil && !d.author.active() {
		s.retireBaseDefinition(d.author)
		return nil
	}
	return d
}

func (s *voiceService) retireBaseDefinition(author *baseAuthor) {
	if s.baseDefinition == nil || s.baseDefinition.author != author {
		return
	}
	s.baseDefinition = nil
	author.retire()
	if r := s.programRequest; r != nil && r.baseAuthor == author {
		s.programRequest = nil
	}
	for _, call := range s.capabilityCalls {
		if auth := call.authorization; auth != nil && auth.baseAuthor == author {
			s.retireQueuedCapability(call, auth.clock == nil)
		}
	}
	if in := s.input; in != nil && in.base != nil && in.base.author == author {
		if in.transition == 0 {
			s.abortCapture(in)
		}
		if in.transition != providerCommit || in.transitionDispatch.cancel() {
			s.retireInput(in.origin, true)
		}
	}
	if g := s.generation; g != nil && g.base != nil && g.base.author == author {
		if g.program.pending() {
			s.settleRetiredBaseResponse(g, true)
		} else if g.createDispatch != nil && g.createDispatch.cancel() {
			s.rememberRetiredDCSItem(g.dcsInputItem)
			s.finishGeneration()
		}
	}
}

func (s *voiceService) baseTurnApplies(p *voiceAttachment) bool {
	return p.shared && s.config.mode == "general" && s.activities.client == nil && !s.activities.selection.HasCore() && s.activities.unavailableClient == ""
}

func (s *voiceService) baseDefinitionRequired(p *voiceAttachment) bool {
	_, supervisedFrontend := p.conn.(*supervisedFrontendConn)
	return s.baseTurnApplies(p) && (supervisedFrontend || s.baseRequired || p.baseSession) && s.activeBaseDefinition() == nil
}

// The selected activity owns the route even before its owner starts. The
// existing General definition cannot replace an unavailable selection.
func (s *voiceService) voiceDefinitionBlock(p *voiceAttachment) string {
	if s.config.clientPolicy {
		a := s.activities.client
		if s.activities.unavailableClient != "" ||
			a != nil && (a.ctx == nil || !a.ownerAuthorized() || !p.clientActivityAccess()) {
			return "activity_unavailable"
		}
	}
	if s.baseDefinitionRequired(p) {
		return "definition_required"
	}
	return ""
}

func (s *voiceService) sendBaseAdmission(d *baseDefinition, turn uint64, input int) {
	if d == nil || !d.author.active() {
		return
	}
	event := object{
		"type": "base_definition_admission", "conversation_id": s.shared.ID(),
		"turn": strconv.FormatUint(turn, 10), "input_id": input,
		"incarnation": d.author.incarnation, "revision": d.definition.Revision,
	}
	if d.sourceToken != "" {
		event["source_token"] = d.sourceToken
	}
	if err := d.author.peer.send(event); err != nil {
		d.author.retire()
		// The input grant still owns its reply. Process attachment cleanup
		// after it has finished enqueueing that reply.
		s.launch(func() { s.post(s.ctx, readEnd{peer: d.author.peer, err: err}) })
	}
}
