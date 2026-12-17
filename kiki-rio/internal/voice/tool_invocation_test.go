package voice

import (
	"encoding/json"
	"strconv"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

func TestScopedInvocationBudgetAndSettlement(t *testing.T) {
	read := &publishedTool{descriptor: object{"readOnly": true}}
	action := &publishedTool{descriptor: object{"readOnly": false}}
	turn := &dcsTurn{catalog: &publicationTurn{byName: map[string]*publishedTool{"read": read, "action": action}}}
	var tools toolInvocations
	first := &calls.Call{Name: "action"}
	if !tools.Admit(first, turn.allowsFollowupRead, true) || !tools.WaitingForAudio() || tools.Settle(first) {
		t.Fatal("action must wait for playback")
	}
	call, clock, _ := tools.DrainAudio()
	if call != first || clock != nil || !tools.Settle(first) || tools.Settle(first) {
		t.Fatal("first action did not settle exactly once")
	}
	if tools.Admit(first, turn.allowsFollowupRead, false) {
		t.Fatal("follow-up action admitted")
	}
	for i := 1; i < maxOwnedReadProposals; i++ {
		next := &calls.Call{Name: "read"}
		if !tools.Admit(next, turn.allowsFollowupRead, false) || tools.Settle(first) || !tools.Settle(next) {
			t.Fatalf("read %d lost correlation with its own result", i)
		}
	}
	if tools.Admit(&calls.Call{Name: "read"}, turn.allowsFollowupRead, false) {
		t.Fatal("read admitted beyond budget")
	}
}

func TestRetirementDiscardsDeferredToolsAndPrograms(t *testing.T) {
	call := &calls.Call{CallID: "tool"}
	for _, clock := range []bool{false, true} {
		g := &generation{}
		g.program.offerPrograms([]capabilitySelection{{}}, nil)
		if !g.program.propose(&savedProgramProposal{}) {
			t.Fatal("missing program proposal")
		}
		if clock {
			if !g.tools.QueueClock(&calls.Call{CallID: "clock"}) {
				t.Fatal("clock admission")
			}
		} else if !g.tools.Admit(call, nil, true) {
			t.Fatal("scoped admission")
		}
		g.retire()
		if g.program.pending() || g.tools.WaitingForAudio() || g.tools.Settle(call) ||
			g.tools.Admit(call, nil, false) || g.tools.StartClock(&calls.Call{CallID: "clock"}) {
			t.Fatal("retired generation retained pending work or admitted another call")
		}
	}
}

func TestPublishedReadRetiredWhileAwaitingPilot(t *testing.T) {
	var tools toolInvocations
	call := &calls.Call{CallID: "device"}
	tools.Admit(call, nil, false)
	tools.WaitForPilot()
	if tools.Settle(call) {
		t.Fatal("undispatched device read accepted a result")
	}
	tools.Retire()
	if tools.ResumeAfterPilot() != nil || tools.Settle(call) {
		t.Fatal("retirement left the device read resumable")
	}
}

func TestReplacementSettlesOnlyItsOwnTool(t *testing.T) {
	p := &voiceAttachment{attachment: &attachment{ready: true}, epoch: &deliveryEpoch{}}
	op := &voiceOperation{writes: make(chan providerAction, 4)}
	old := &generation{token: 1, dcs: &dcsTurn{}, origin: p, epoch: p.epoch}
	current := &generation{token: 2, dcs: &dcsTurn{}, origin: p, epoch: p.epoch}
	s := &voiceService{current: p, operation: op, generation: current, pendingOutcomes: 2}
	oldCall, currentCall := &calls.Call{CallID: "same"}, &calls.Call{CallID: "same"}
	registry := calls.NewRegistry("operation", 2)
	if !registry.Register(old.token, "old", oldCall, false) || !registry.Register(current.token, "new", currentCall, false) || oldCall.ID() == currentCall.ID() {
		t.Fatal("reused native ID did not get distinct Rio calls")
	}
	s.startRequest(old)
	if !old.tools.Admit(oldCall, nil, false) {
		t.Fatal("old admission")
	}
	s.startRequest(current)
	old.retire()
	current.tools.Admit(currentCall, nil, false)
	result := func(g *generation, call *calls.Call) {
		s.onDCSToolResult(dcsToolResult{operation: op, generation: g, call: call, reserved: true})
	}
	result(current, oldCall)
	result(old, oldCall)
	result(old, oldCall)
	if len(op.writes) != 0 || s.pendingOutcomes != 1 {
		t.Fatal("late result consumed replacement or resumed old response")
	}
	result(current, currentCall)
	result(current, currentCall)
	if len(op.writes) != 1 || s.pendingOutcomes != 0 {
		t.Fatal("replacement did not settle exactly once")
	}
	if action := <-op.writes; action.turn != current.token || action.tool != currentCall || action.dcsResultSequence != 1 {
		t.Fatalf("wrong continuation: %+v", action.providerActionID)
	}
}

func TestDeterministicActivityOwnsItsPendingInvocation(t *testing.T) {
	p := &voiceAttachment{attachment: &attachment{hello: true}, out: make(chan deliveryItem, 2),
		capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})}, capabilityNegotiated: true}
	p.publication = &capabilityPublication{peer: p, revision: newConversationID()}
	tool := clientActivityFixtureTool()
	selected := capabilitySelection{publication: p.publication, definition: object{
		"id": "workspace-status", "readOnly": true, "activity_scoped": true, "tool": tool,
	}}
	def := &clientActivityDefinition{tools: map[string]capabilitySelection{"workspace_status": selected}}
	turn := &clientActivityTurn{activity: &clientActivity{definition: def}, tools: []object{tool}}
	op := &voiceOperation{state: conversation{id: newConversationID()}}
	g := &generation{clientTurn: turn, epoch: &deliveryEpoch{}}
	s := &voiceService{ctx: t.Context(), operation: op, generation: g, peers: map[*voiceAttachment]struct{}{p: {}},
		shared: openedSharedConversation()}
	s.submitDeterministicActivity(op, g, nil)
	transport := (<-p.out).capability
	defer transport.timer.Stop()
	if g.tools.Active() == nil || g.tools.Count() != 1 {
		t.Fatal("device invocation is pending but its generation has no admitted call")
	}
	s.submitDeterministicActivity(op, g, nil)
	if len(p.out) != 0 {
		t.Fatal("repeated admission dispatched the activity tool twice")
	}
	g.retire()
	transport.settle("executed", "", nil)
	if g.tools.Active() != nil {
		t.Fatal("retired activity retained a settled call")
	}
}

func retiredTools(call *calls.Call) toolInvocations {
	var tools toolInvocations
	tools.Admit(call, nil, false)
	tools.Retire()
	return tools
}

func TestProviderCallFromOtherOperationCannotSelectCurrentPublication(t *testing.T) {
	p := &voiceAttachment{attachment: &attachment{ready: true}, epoch: &deliveryEpoch{}}
	op := &voiceOperation{state: conversation{id: "current"}}
	g := &generation{token: 1, response: "response", origin: p, epoch: p.epoch,
		dcs: &dcsTurn{catalog: &publicationTurn{byName: map[string]*publishedTool{"shared": {descriptor: object{"readOnly": true}}}}}}
	s := &voiceService{current: p, operation: op, generation: g}
	s.startRequest(g)
	call := &calls.Call{CallID: "same", ItemID: "item", Name: "shared", Arguments: "{}"}
	if !calls.NewRegistry("earlier", 1).Register(g.token, g.response, call, false) {
		t.Fatal("registration failed")
	}
	s.onProvider(providerFact{kind: factScopedTool, token: g.token, response: g.response, tool: call})
	if g.tools.Count() != 0 || g.response != "response" || s.operation != op {
		t.Fatal("old call reached the replacement publication")
	}
}

func TestReusedReadIDAcrossAdapters(t *testing.T) {
	registry := calls.NewRegistry("op", 4)
	if !registry.Register(1, "old", &calls.Call{ItemID: "old-item", CallID: "same"}, false) {
		t.Fatal("initial call")
	}
	t.Run("Grok confirms a new item", func(t *testing.T) {
		// A cancelled response owns its item but never dispatched a call.
		owners := map[string]realtimeDCSItemOwner{}
		old := providerFact{response: "old", tool: &calls.Call{CallID: "same", ItemID: "old-item"}, terminalIDs: []string{"old-item"}}
		cancelled := providerFact{response: "cancelled"}
		var interrupted grokResponse
		rawCancelled := []byte(`{"response":{"status":"cancelled","output":[{"type":"function_call","call_id":"same","id":"cancelled-item"}]}}`)
		if !rememberGrokDCSTerminal(owners, nil, &old) || interrupted.finishDCS(rawCancelled, nil, nil, &cancelled) != nil || !cancelled.cancelled || !rememberGrokDCSTerminal(owners, nil, &cancelled) {
			t.Fatal("missing cancelled item ownership")
		}
		// Grok can also omit output, leaving no confirmed owner for a delayed packet.
		var omitted grokResponse
		unconfirmed := []byte(`{"item_id":"omitted","call_id":"same","name":"clock_alias","arguments":"{}"}`)
		if err := omitted.tools.observeArguments(unconfirmed, false, registry, owners, "omitted-response"); err != nil {
			t.Fatal(err)
		}
		noOutput := providerFact{response: "omitted-response"}
		if err := omitted.finishDCS([]byte(`{"response":{"status":"cancelled"}}`), nil, nil, &noOutput); err != nil || !noOutput.cancelled || !rememberGrokDCSTerminal(owners, nil, &noOutput) {
			t.Fatalf("cancel without output: %v", err)
		}
		if omitted.tools.provisional != nil || noOutput.tool != nil {
			t.Fatal("cancelled response retained an unconfirmed call")
		}
		var events grokToolEvents
		for _, item := range []string{"old-item", "cancelled-item", "omitted", "new-item", "old-item", "cancelled-item", "omitted"} {
			raw, _ := json.Marshal(object{"item_id": item, "call_id": "same", "name": "clock_alias", "arguments": "{}"})
			if err := events.observeArguments(raw, false, registry, owners, "new"); err != nil {
				t.Fatal(err)
			}
		}
		terminal := []byte(`{"response":{"status":"completed","output":[{"id":"new-item","call_id":"same","type":"function_call"}]}}`)
		var media realtimeEnvelope
		if err := json.Unmarshal(terminal, &media); err != nil {
			t.Fatal(err)
		}
		call, err := events.terminalCall(terminal, &media)
		if err != nil || call == nil || call.ItemID != "new-item" || call.Name != "clock_alias" {
			t.Fatalf("new item lost: %v, %v", call, err)
		}
		if events.provisional != nil || !registry.Register(3, "new", call, false) {
			t.Fatal("terminal did not settle the current item")
		}
		if err := json.Unmarshal(terminal, &media); err != nil {
			t.Fatal(err)
		}
		if duplicate, err := events.terminalCall(terminal, &media); err == nil || duplicate != nil {
			t.Fatal("duplicate terminal produced another invocation")
		}
	})
	t.Run("registered alias", func(t *testing.T) {
		turn := &dcsTurn{base: &baseDefinition{primitives: map[string]string{"clock_alias": "device_clock", "timer_alias": "elapsed_timer_start"}}}
		create := realtimeCreate{route: turn, localProposals: map[string]interaction.ProposalCategory{"clock_alias": interaction.ConversationProposal, "timer_alias": interaction.ConversationProposal}}
		for _, name := range []string{"timer_alias", "clock_alias"} {
			fact := providerFact{token: 2, response: "new", tool: &calls.Call{Name: name, CallID: "same", ItemID: "new-item"}}
			if create.registerCall(registry, &fact) != (name == "clock_alias") {
				t.Fatalf("wrong replay decision for %s", name)
			}
		}
	})
}

func TestGrokProvisionalItemLimit(t *testing.T) {
	var events grokToolEvents
	registry := calls.NewRegistry("op", 1)
	observe := func(i int, args string) error {
		raw, _ := json.Marshal(object{"item_id": "i" + strconv.Itoa(i), "call_id": "same", "name": "clock_alias", "arguments": args})
		return events.observeArguments(raw, false, registry, nil, "response")
	}
	for i := 0; i < maxProvisionalGrokItems; i++ {
		if err := observe(i, "{}"); err != nil {
			t.Fatal(err)
		}
	}
	if observe(0, "{}") != nil || observe(0, "different") == nil || observe(maxProvisionalGrokItems, "{}") == nil || len(events.provisional) != maxProvisionalGrokItems {
		t.Fatal("duplicate, conflicting, or excess arguments mishandled")
	}
}

func TestGrokItemlessReplay(t *testing.T) {
	stale := grokFunctionArguments{CallID: "X", Name: "stale", Arguments: "{}"}
	reusedItem := stale
	reusedItem.ItemID = "B"
	oldItem := stale
	oldItem.ItemID = "A"
	current := grokFunctionArguments{CallID: "Y", Name: "current", Arguments: "{}"}
	sameID := current
	sameID.CallID = "X"
	sameValue := sameID
	sameValue.ItemID = "B"
	differentArgs := sameValue
	differentArgs.Arguments = `{"value":1}`
	// The same unscoped pair admits both histories: either packet could
	// belong to the cancelled response. Item presence alone cannot decide.
	for _, tc := range []struct {
		name                 string
		late, fresh          grokFunctionArguments
		item                 string
		scoped, full, reject bool
	}{
		{"reused item with bare confirmation", reusedItem, current, "", false, true, false},
		{"reused item with matching item", reusedItem, current, "B", false, true, false},
		{"reused item with scoped confirmation", reusedItem, current, "B", true, true, false},
		{"reused item with matching ID", reusedItem, sameID, "", false, true, false},
		{"reused item with unresolved conflict", reusedItem, sameID, "B", false, false, true},
		{"reused item with full evidence", reusedItem, sameID, "B", false, true, false},
		{"reused item without current evidence", reusedItem, current, "", false, false, true},
		{"current item", stale, current, "B", false, false, false},
		{"current scoped", stale, current, "B", true, false, false},
		{"scoped without item", stale, current, "", true, false, false},
		{"multiple bare IDs", stale, current, "", false, false, true},
		{"terminal confirms current", stale, current, "", false, true, false},
		{"current item conflicts with bare", stale, sameID, "B", false, false, true},
		{"current bare conflicts with reused item", reusedItem, sameID, "", false, false, true},
		{"current item confirmed by terminal", stale, sameID, "B", false, true, false},
		{"current bare explicitly scoped", reusedItem, sameID, "", true, false, false},
		{"same values with and without item", sameValue, sameID, "", false, false, false},
		{"conflicting arguments only", differentArgs, sameID, "", false, false, true},
		{"terminal confirms arguments", differentArgs, sameID, "", false, true, false},
		{"same ID with scoped item", stale, sameID, "B", true, false, false},
		{"same ID with wrong item", stale, sameID, "A", false, false, true},
		{"scoped mismatch", stale, sameID, "A", true, true, true},
		{"ambiguous bare ID", stale, sameID, "", false, false, true},
		{"confirmed bare ID", stale, sameID, "", false, true, false},
		{"prior item ambiguous", oldItem, sameID, "", false, false, true},
		{"prior item confirmed", oldItem, sameID, "", false, true, false},
		{"unrelated prior item", oldItem, current, "", false, true, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			for _, lateFirst := range []bool{true, false} {
				registry := calls.NewRegistry("op", 4)
				var cancelled grokResponse
				raw, _ := json.Marshal(tc.late)
				if err := cancelled.tools.observeArguments(raw, false, registry, nil, "cancelled"); err != nil {
					t.Fatal(err)
				}
				fact := providerFact{response: "cancelled"}
				if err := cancelled.finishDCS([]byte(`{"response":{"status":"cancelled"}}`), nil, nil, &fact); err != nil || !fact.cancelled || fact.tool != nil || cancelled.tools.provisional != nil {
					t.Fatalf("unexpected cancellation: %v", err)
				}
				var events grokToolEvents
				for _, late := range []bool{lateFirst, !lateFirst} {
					event := tc.fresh
					event.ItemID = tc.item
					if late {
						event = tc.late
					}
					packet, _ := json.Marshal(event)
					if err := events.observeArguments(packet, !late && tc.scoped, registry, nil, "current"); err != nil {
						t.Fatal(err)
					}
				}
				item := object{"id": "B", "call_id": tc.fresh.CallID, "type": "function_call"}
				if tc.full {
					item["name"] = tc.fresh.Name
					item["arguments"] = tc.fresh.Arguments
				}
				terminal, _ := json.Marshal(object{"response": object{"status": "completed", "output": []object{item}}})
				var media realtimeEnvelope
				if err := json.Unmarshal(terminal, &media); err != nil {
					t.Fatal(err)
				}
				got, err := events.terminalCall(terminal, &media)
				if tc.reject {
					if err == nil || got != nil {
						t.Fatal("attached unconfirmed arguments to a different item")
					}
				} else if err != nil || got == nil || got.Name != "current" || got.ItemID != "B" || got.CallID != tc.fresh.CallID {
					t.Fatalf("wrong current call: %v %v", got, err)
				} else if !registry.Register(2, "current", got, false) || registry.Register(2, "current", got, false) {
					t.Fatal("expected exactly one current registration")
				}
				if events.provisional != nil || events.scoped != nil {
					t.Fatal("retained completed arguments")
				}
			}
		})
	}
}

func TestGrokCancelledBareReplaysNeedCurrentEvidence(t *testing.T) {
	registry := calls.NewRegistry("op", 4)
	owners := map[string]realtimeDCSItemOwner{}
	packets := [][]byte{[]byte(`{"call_id":"X","name":"clock_alias","arguments":"{}"}`), []byte(`{"call_id":"Y","name":"clock_alias","arguments":"{}"}`)}
	for i, packet := range packets {
		var cancelled grokResponse
		prior := providerFact{response: "cancelled-" + strconv.Itoa(i)}
		if err := cancelled.tools.observeArguments(packet, false, registry, owners, prior.response); err != nil {
			t.Fatal(err)
		}
		if cancelled.finishDCS([]byte(`{"response":{"status":"cancelled"}}`), nil, nil, &prior) != nil || !prior.cancelled || prior.tool != nil || !rememberGrokDCSTerminal(owners, nil, &prior) {
			t.Fatal("unexpected cancellation")
		}
	}
	for _, extra := range []string{"", `,"name":"clock_alias"`, `,"arguments":"{}"`, `,"name":"clock_alias","arguments":"different"`} {
		var reply grokResponse
		for _, packet := range packets {
			if err := reply.tools.observeArguments(packet, false, registry, owners, "current"); err != nil {
				t.Fatal(err)
			}
		}
		current := providerFact{response: "current"}
		done := []byte(`{"response":{"status":"completed","output":[{"type":"function_call","id":"B","call_id":"X"` + extra + `}]}}`)
		if reply.finishDCS(done, nil, nil, &current) == nil || current.tool != nil || current.kind == factScopedTool || reply.tools.provisional != nil {
			t.Fatalf("replay escaped as a tool: %s", extra)
		}
	}
	var valid grokResponse
	if err := valid.tools.observeArguments(packets[0], false, registry, owners, "next"); err != nil {
		t.Fatal(err)
	}
	next := providerFact{response: "next"}
	done := []byte(`{"response":{"status":"completed","output":[{"type":"function_call","id":"C","call_id":"X","name":"clock_alias","arguments":"{}"}]}}`)
	if valid.finishDCS(done, nil, nil, &next) != nil || next.kind != factScopedTool || next.tool == nil || !registry.Register(4, "next", next.tool, false) || registry.Register(4, "next", next.tool, false) {
		t.Fatal("expected exactly one confirmed call")
	}
}

func TestGrokSingleBareCandidate(t *testing.T) {
	registry := calls.NewRegistry("op", 4)
	var events grokToolEvents
	raw := []byte(`{"call_id":"X","name":"clock_alias","arguments":"{}"}`)
	for i := 0; i < 2; i++ {
		if err := events.observeArguments(raw, false, registry, nil, "current"); err != nil {
			t.Fatal(err)
		}
	}
	if len(events.provisional) != 1 {
		t.Fatal("duplicate packet was not coalesced")
	}
	terminal := []byte(`{"response":{"status":"completed","output":[{"type":"function_call","id":"B","call_id":"X"}]}}`)
	var media realtimeEnvelope
	if err := json.Unmarshal(terminal, &media); err != nil {
		t.Fatal(err)
	}
	call, err := events.terminalCall(terminal, &media)
	if err != nil || call == nil || call.ItemID != "B" || call.Name != "clock_alias" || call.Arguments != "{}" || !registry.Register(2, "current", call, false) || registry.Register(2, "current", call, false) {
		t.Fatalf("unexpected single call: %v %v", call, err)
	}
}

func (s *voiceService) startRequest(g *generation) {
	g.tools.Owner = s.admitRequest(g.token, g.origin).Request
	g.tools.Generation = g.token
	s.activeRequest.epoch = g.epoch
}
