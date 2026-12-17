package voice

import (
	"context"
	"net"
	"slices"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/general"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
)

type settingsListener struct {
	*capabilityFixtureListener
	current general.Snapshot
}

type settingsConn struct {
	capabilityFixtureConn
	store *settingsListener
}

func (l *settingsListener) Accept() (net.Conn, error) {
	c, err := l.capabilityFixtureListener.Accept()
	if err != nil {
		return nil, err
	}
	return settingsConn{c.(capabilityFixtureConn), l}, nil
}

// Invoked only on the serialized voice service lane.
func (c settingsConn) GeneralSettings(next *general.Snapshot) (general.Snapshot, string) {
	if next != nil {
		if next.Revision != c.store.current.Revision {
			return general.Snapshot{}, "conflict"
		}
		c.store.current = general.Snapshot{Settings: next.Settings, Revision: newConversationID()}
	}
	return c.store.current, "ok"
}

func settingsFixture(ln net.Listener) net.Listener {
	return &settingsListener{&capabilityFixtureListener{Listener: ln}, general.Snapshot{Revision: newConversationID(), Settings: general.Settings{Profile: "profile-A", Persona: "persona-A", Detail: "brief"}}}
}

func saveDuringInput(t *testing.T, p peer) {
	t.Helper()
	p.send(object{"type": generalGet, "request_id": 51})
	a := readBaseFixture(p, "general_settings_reply")
	if a["result"] != "ok" || a["settings"].(object)["ai_persona"] != "persona-A" {
		t.Fatal(a)
	}
	b := object{"type": generalPut, "request_id": 52, "expected_revision": a["revision"], "settings": object{"user_profile": "profile-B", "ai_persona": "persona-B", "response_detail": "detailed"}}
	p.send(b)
	saved := readBaseFixture(p, "general_settings_reply")
	if saved["result"] != "ok" || saved["revision"] == a["revision"] {
		t.Fatal(saved)
	}
	b["request_id"] = 53
	p.send(b)
	if stale := readBaseFixture(p, "general_settings_reply"); stale["result"] != "conflict" || len(stale) != 3 {
		t.Fatal(stale)
	}
}

func checkPinned(t *testing.T, m object, marker, detail string) {
	t.Helper()
	instructions, _ := m["instructions"].(string)
	for _, part := range []string{"profile-" + marker, "persona-" + marker, "a " + detail + " answer", "explicit detail requests", "Neither User Profile nor AI Persona is a request", "actual request and eligible conversation context", "If the request needs a tool", "negated action or unrelated conversation", "ask which timer to cancel", "Change activities only on an explicit request"} {
		if strings.Count(instructions, part) != 1 {
			t.Fatalf("missing or duplicated %q in %q", part, instructions)
		}
	}
	if strings.Contains(instructions, "get_kiki_status") || !strings.Contains(instructions, "Kiki status") {
		t.Fatal("General status routing must describe the offered tool without assuming its alias")
	}
	if strings.Contains(instructions, "legacy") || strings.Contains(instructions, "Keep responses brief") ||
		marker == "B" && (strings.Contains(instructions, "profile-A") || strings.Contains(instructions, "persona-A") || strings.Contains(instructions, "a brief answer")) {
		t.Fatal(instructions)
	}
}

func TestGeneralFallbackIgnoresClientSettings(t *testing.T) {
	s := &voiceService{config: serviceConfig{mode: "general", generalInstructions: true}}
	op := &voiceOperation{state: conversation{prompts: object{"user_profile": "legacy"}}}
	value := general.Snapshot{Revision: newConversationID(), Settings: general.Settings{Profile: "profile-B", Persona: "persona-B", Detail: "detailed"}}
	for _, result := range []*realtimeToolReply{nil, {callID: "continue"}} {
		action := s.providerInteraction(op, providerAction{general: &value, rioResult: result})
		d := action.defineInteraction(nil)
		checkPinned(t, object{"instructions": d.Instructions}, "B", "detailed")
	}
}

func TestGeneralInvalidUpdates(t *testing.T) {
	revision := newConversationID()
	for _, bad := range []object{
		{"user_profile": "x", "ai_persona": "", "response_detail": "verbose"},
		{"user_profile": nil, "ai_persona": "", "response_detail": "brief"},
		{"user_profile": "", "response_detail": "brief"},
		{"user_profile": "", "ai_persona": "a\x00b", "response_detail": "brief"},
		{"user_profile": "", "ai_persona": strings.Repeat("가", 683), "response_detail": "brief"},
		{"user_profile": "", "ai_persona": "", "response_detail": "brief", "extra": true},
	} {
		if _, ok := decodeGeneralUpdate(object{"type": generalPut, "request_id": 1, "expected_revision": revision, "settings": bad}); ok {
			t.Fatal("accepted invalid settings")
		}
	}
}

func TestGeneralEnvelopeRequiresSharedTransportAndUniqueFields(t *testing.T) {
	get := []byte("{\"type\":\"general_settings_get\",\"request_id\":1}")
	if _, err := decodeShared(get, false); err == nil {
		t.Fatal("accepted outside the shared transport")
	}
	for _, raw := range []string{
		"{\"type\":\"general_settings_get\",\"request_id\":1,\"request_id\":2}",
		"{\"type\":\"general_settings_put\",\"request_id\":2,\"expected_revision\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"settings\":{\"ai_persona\":\"a\",\"ai_persona\":\"b\"}}",
		"{\"type\":\"general_settings_put\",\"request_id\":2,\"expected_revision\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"settings\":{\"ai_persona\":\"\\ud800\"}}",
	} {
		if _, err := decodeShared([]byte(raw), true); err == nil {
			t.Fatal("accepted malformed request")
		}
	}
}

// These are execution checks. The recording provider selects a tool, so the
// test makes no claim about a live model's understanding of the transcript.
func TestGeneralExecutionChecks(t *testing.T) {
	for _, scenario := range []string{"valid", "unoffered", "bounds", "extra", "revoked", "paired-no-device", "retired", "stale", "duplicate"} {
		t.Run(scenario, func(t *testing.T) {
			revoked := make(chan struct{})
			p := &voiceAttachment{epoch: &deliveryEpoch{}, attachment: &attachment{shared: true, hello: true, ready: true}, capabilityEnrollment: capabilityEnrollment{revoked: revoked}}
			op := &voiceOperation{ctx: t.Context(), writes: make(chan providerAction, 2)}
			base := &baseDefinition{author: &baseAuthor{ctx: t.Context(), peer: p}, general: true,
				primitives: map[string]string{"start": "elapsed_timer_start", "stop": "elapsed_timer_cancel"},
				definition: interaction.Definition{LocalProposals: map[string]interaction.ProposalCategory{"start": interaction.ConversationProposal, "stop": interaction.ConversationProposal}}}
			g := &generation{base: base, origin: p, epoch: p.epoch}
			s := &voiceService{operation: op, current: p, generation: g}
			call := &calls.Call{CallID: "first", Name: "start", Arguments: "{\"duration_seconds\":300}"}
			switch scenario {
			case "unoffered":
				call.Name = "other"
			case "bounds":
				call.Arguments = "{\"duration_seconds\":0}"
			case "extra":
				call.Arguments = "{\"duration_seconds\":300,\"extra\":true}"
			case "revoked":
				close(revoked)
			case "paired-no-device":
				base.author.peer = &voiceAttachment{capabilityEnrollment: p.capabilityEnrollment}
				p.conn = sharedFixtureConn{}
				p.capabilityEnrollment = capabilityEnrollment{}
			case "retired":
				g.retired = true
			case "stale":
				call.Name = "stop"
				call.Arguments = "{\"timer_id\":\"retired\"}"
			}
			s.dispatchRioConversationTool(g, call)
			if scenario == "duplicate" {
				s.dispatchRioConversationTool(g, call)
			}
			for _, timer := range op.realTimers {
				timer.Stop()
			}
			if scenario == "valid" || scenario == "duplicate" {
				if len(op.realTimers) != 1 || len(op.writes) != 1 {
					t.Fatal("timer was not executed exactly once")
				}
			} else if len(op.realTimers) != 0 {
				t.Fatal("denied proposal created a timer")
			}
			if scenario == "stale" && (<-op.writes).rioResult.output["result"] != "not_found" {
				t.Fatal("stale timer accepted")
			}
		})
	}
}

type unavailableGeneralConn struct{ net.Conn }

func (unavailableGeneralConn) GeneralSettings(*general.Snapshot) (general.Snapshot, string) {
	return general.Snapshot{}, "unavailable"
}

func TestGeneralUnavailableAtGrant(t *testing.T) {
	var reply object
	author := &baseAuthor{ctx: t.Context(), peer: &voiceAttachment{capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})}}}
	base := &baseDefinition{author: author, general: true}
	s := &voiceService{config: serviceConfig{mode: "general"}, baseRequired: true, baseDefinition: base}
	p := &voiceAttachment{conn: unavailableGeneralConn{}, attachment: &attachment{shared: true, session: &s.state, send: func(m object) error { reply = m; return nil }}}
	p.admit = func(c command) bool { return s.admitInput(p, c) }
	err := p.grantInput(command{data: object{"request_id": float64(1), "utterance_id": float64(1)}})
	if err != nil || reply["reason"] != "general_settings_unavailable" || reply["result"] != "not_ready" || s.baseDefinition != base || s.input != nil || p.input != 0 {
		t.Fatal(reply, err)
	}
}

type statusSpeakerConn struct {
	sharedFixtureConn
	revoked bool
}

func (c *statusSpeakerConn) PairingRevoked() bool { return c.revoked }

func TestGeneralQueuedSpeakerRevoked(t *testing.T) {
	for _, which := range []string{"enrollment", "epoch", "status-only"} {
		t.Run(which, func(t *testing.T) {
			revoked := make(chan struct{})
			media := &voiceAttachment{epoch: &deliveryEpoch{}, capabilityEnrollment: capabilityEnrollment{revoked: revoked}}
			author := &baseAuthor{ctx: t.Context(), peer: &voiceAttachment{capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})}}}
			s := &voiceService{operation: &voiceOperation{ctx: t.Context()}}
			conn := &statusSpeakerConn{}
			callID := "clock"
			if which == "status-only" {
				media.conn = conn
				media.capabilityEnrollment = capabilityEnrollment{}
				callID = "status"
			}
			route := s.composeVoiceTurn(&inputLease{origin: media, epoch: media.epoch, base: &baseDefinition{author: author, general: which != "status-only"}})
			defer route.cancelCtx()
			a := providerAction{route: route, rioResult: &realtimeToolReply{callID: callID}, dispatch: &providerDispatch{}}
			if ok, err := claimRealtimeResponse(a, true); !ok || err != nil {
				t.Fatal(ok, err)
			}
			if which == "status-only" {
				conn.revoked = true
			} else if which == "epoch" {
				media.epoch.revoked.Store(true)
			} else {
				close(revoked)
			}
			if a.baseResultAuthorized() {
				t.Fatal("revocation between result and continuation was ignored")
			}
			a.dispatch = &providerDispatch{}
			if ok, err := claimRealtimeResponse(a, true); ok || err != context.Canceled {
				t.Fatalf("revoked speaker claimed follow-up: %v %v", ok, err)
			}
		})
	}
}

// The device-aware author registers the definition, but the first peer owns
// voice and has only an installation lifetime. Neither read needs its clock.
type generalReaderListener struct{ *settingsListener }

func (l generalReaderListener) Accept() (net.Conn, error) {
	c, err := l.settingsListener.Accept()
	if err != nil {
		return nil, err
	}
	p := c.(settingsConn)
	if p.device[0] == 1 {
		p.device = [16]byte{}
		p.revoked = nil
	}
	return p, nil
}

func TestGeneralPairedReaderWithoutDevice(t *testing.T) {
	for _, adapter := range []string{"OpenAI", "Grok"} {
		for _, name := range []string{"workspace_status", "memory_search"} {
			t.Run(adapter+"/"+name, func(t *testing.T) {
				grok := adapter == "Grok"
				var configure func(*serviceConfig)
				args := "{}"
				if name == "memory_search" {
					g := newGitRequests(t)
					src := stationFiles(t, "green", "green clock")
					gitDirectory(t, src)
					pin := strings.Repeat("a", 40)
					r := g.openSources(memoryConfig(t, src), map[string]string{src.ID: pin})
					g.Expect(src.Root, 2, "commit\n", "cat-file", "-t", pin)
					g.enumerate(src.Root, pin, true, gitDocument{"guide.md", strings.Repeat("1", 40), "# Station\n\n## Lobby\ngreen clock\n"})
					configure = func(c *serviceConfig) { c.fixtureMemory = r }
					args = `{"query":"clock"}`
				}
				wrap := func(ln net.Listener) net.Listener {
					return generalReaderListener{settingsFixture(ln).(*settingsListener)}
				}
				var f *realtimeFixture
				if grok {
					f = newGrokFixtureWithListener(t, configure, nil, wrap, nil)
				} else {
					f = newRealtimeFixtureWithConfig(t, wrap, nil, configure)
				}
				p, snap := joinShared(t, f.ln, object{"type": "hello", "request_id": 1, "version": 3})
				expectSharedFrame(p, "conversation_ready", snap, "0")
				author, conversation := basePeer(t, f.ln, baseGeneralFeature, generalFeature)
				definition := baseDefinitionFixture("", "", object{"name": "workspace_status", "description": "Read status", "primitive": baseStatusPrimitive})
				baseRequest(author, conversation, 2, "register", "ok", object{"definition": definition})
				p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
				readBaseFixture(p, "reply")
				p.send(object{"type": "start", "request_id": 3})
				op := readBaseFixture(p, "reply")["operation_id"]
				f.watch(f.peers)
				p.send(object{"type": "utterance_start", "request_id": 4, "operation_id": op, "utterance_id": 1, "interruption": object{"kind": "none"}})
				fact := readBaseFixture(author, "base_definition_admission")
				if reply := readBaseFixture(p, "reply"); reply["result"] != "ok" {
					t.Fatal(reply)
				}
				sendInputFrame(p, op, 1, 0, testPCM(4, 1))
				endInput(p, op, 5, 1, 4)
				f.wsCommand("input_audio_buffer.append")
				session := f.wsCommand("session.update")["session"].(object)
				f.wsCommand("input_audio_buffer.commit")
				if grok {
					f.provider(object{"type": "input_audio_buffer.committed", "item_id": "reader-pilot"})
					f.provider(object{"type": "response.created", "response": object{"id": "reader-response"}})
					f.provider(object{"type": "response.function_call_arguments.done", "response_id": "reader-response", "name": name, "call_id": "reader-call", "arguments": args})
				} else {
					f.provider(f.committed("reader-pilot"))
					session = f.wsCommand("response.create")["response"].(object)
					f.provider(responseCreated("reader-response", fact["turn"].(string)))
				}
				if name == "workspace_status" {
					tools, _ := session["tools"].([]any)
					if len(tools) != 1 || tools[0].(object)["name"] != name {
						t.Fatal("expected the registered status alias", tools)
					}
					checkPinned(t, session, "A", "brief")
				}
				f.provider(object{"type": "response.done", "response_id": "reader-response", "response": object{"id": "reader-response", "status": "completed", "output": []object{{"id": "reader-item", "type": "function_call", "status": "completed", "call_id": "reader-call", "name": name, "arguments": args}}}})
				if grok {
					f.wsCommand("session.update")
				}
				item := f.wsCommand("conversation.item.create")["item"].(object)
				want := "rio_connected"
				if name == "memory_search" {
					want = "green"
				}
				if item["call_id"] != "reader-call" || !strings.Contains(item["output"].(string), want) {
					t.Fatal(item)
				}
				f.wsCommand("response.create")
			})
		}
	}
}

func TestGeneralFeedbackOffer(t *testing.T) {
	s := &voiceService{}
	base := &baseDefinition{general: true, definition: interaction.Definition{
		Revision: "registered", Tools: []object{{"name": "workspace_status"}},
		LocalProposals: map[string]interaction.ProposalCategory{"workspace_status": interaction.ConversationProposal},
	}}
	route := &dcsTurn{base: base}
	snapshot := general.Snapshot{Settings: general.Settings{Profile: "profile-A", Persona: "persona-A", Detail: "brief"}}
	ref := maintenancePin(t)
	r := ref.Source().Registry()
	m := r.LookupAt("", memory.Snapshot{ref.Source(): ref})
	turn := &memoryTurn{scope: &memoryScope{registry: r}, lookup: m, change: m.ChangeJob("op", "1")}
	action := s.providerInteraction(&voiceOperation{}, providerAction{general: &snapshot, route: route, memory: turn, memoryEnabled: true})
	create := realtimeCreate{route: route, dcsFirst: true}
	d := create.definition(action)
	checkPinned(t, object{"instructions": d.Instructions}, "A", "brief")
	for _, name := range []string{"workspace_status", "memory_change", "memory_sync"} {
		if !slices.ContainsFunc(d.Tools, func(tool object) bool { return tool["name"] == name }) {
			t.Fatal(name, d.Tools)
		}
	}
	if _, ok := d.LocalProposals[reportProblemName]; ok {
		t.Fatal("legacy Outbox offer")
	}
}
