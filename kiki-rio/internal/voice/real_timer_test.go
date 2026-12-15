package voice

import (
	"context"
	"encoding/json"
	"strings"
	"testing"
	"testing/synctest"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

func TestRealTimerStartsCancelsAndIsOperationBound(t *testing.T) {
	synctest.Test(t, testRealTimerStartsCancelsAndIsOperationBound)
}

func testRealTimerStartsCancelsAndIsOperationBound(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	op := &voiceOperation{ctx: ctx}
	s := &voiceService{operation: op, events: make(chan any, 4)}

	for _, args := range []object{
		{}, {"duration_seconds": 0.0}, {"duration_seconds": 1.5},
		{"duration_seconds": 9223372037.0}, {"duration_seconds": 1.0, "extra": true},
	} {
		if got := s.handleRealTimer(op, "start_real_timer", args); got["result"] != "invalid" {
			t.Fatalf("accepted invalid arguments %v: %v", args, got)
		}
	}
	start := time.Now()
	started := s.handleRealTimer(op, "start_real_timer", object{"duration_seconds": 1.0, "reminder": "check fuel"})
	id, ok := started["timer_id"].(string)
	if started["result"] != "ok" || !ok {
		t.Fatalf("start failed: %v", started)
	}
	select {
	case raw := <-s.events:
		if elapsed := time.Since(start); elapsed != time.Second {
			t.Fatalf("timer fired after %v, want 1s", elapsed)
		}
		ev := raw.(timerExpired)
		if ev.operation != op || ev.timerID != id || ev.kind != "real" || ev.reminder != "check fuel" {
			t.Fatalf("wrong completion: %+v", ev)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("timer did not expire")
	}
	cancelled := s.handleRealTimer(op, "cancel_real_timer", object{"timer_id": id})
	if cancelled["result"] != "ok" {
		t.Fatalf("queued completion should still be cancellable: %v", cancelled)
	}
	if got := s.handleRealTimer(op, "cancel_real_timer", object{"timer_id": id}); got["result"] != "not_found" {
		t.Fatalf("duplicate cancellation: %v", got)
	}
	other := &voiceOperation{ctx: ctx}
	if got := s.handleRealTimer(other, "start_real_timer", object{"duration_seconds": 1.0}); got["result"] != "unavailable" {
		t.Fatalf("old operation created timer: %v", got)
	}
}

// withoutRealTimerTools keeps pre-existing catalog assertions focused on their
// original tools while the common timers are offered on every voice turn.
func withoutRealTimerTools(tools []any) []any {
	var remaining []any
	for _, value := range tools {
		entry, ok := value.(object)
		if ok && isRealTimerTool(entry["name"].(string)) {
			continue
		}
		remaining = append(remaining, value)
	}
	return remaining
}

// Core catalog parity is independent of the voice operation's local reminders.
func withoutRioReminders(tools []any) []any {
	var remaining []any
	for _, tool := range tools {
		name, _ := tool.(object)["name"].(string)
		if !isRealTimerTool(name) && !coremodule.IsPilotTool(name) {
			remaining = append(remaining, tool)
		}
	}
	return remaining
}

func TestRealTimerVoiceToolIsOfferedAndInvoked(t *testing.T) {
	for _, mode := range []string{"general", "dcs"} {
		t.Run(mode, func(t *testing.T) {
			var route *DCSRoute
			if mode == "dcs" {
				route = newLifecycleFixture(t).route
			}
			f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) {
				c.mode = mode
				c.dcs = route
			})
			p := realPeer(t, f.ln)
			op := beginOperation(p)
			f.watch(f.peers)
			response := dcsTestTurn(f, p, op, 4, 1, nil)
			tools, _ := response["tools"].([]any)
			found := false
			for _, tool := range tools {
				if tool.(object)["name"] == "start_real_timer" {
					found = true
				}
			}
			if !found {
				t.Fatal("real timer tool missing from initial response")
			}
			turn := response["metadata"].(object)["turn"].(string)
			f.provider(responseCreated("timer-response", turn))
			terminal := object{"type": "response.done", "response": object{
				"id": "timer-response", "status": "completed", "output": []object{{
					"type": "function_call", "status": "completed", "id": "timer-item", "call_id": "timer-call",
					"name": "start_real_timer", "arguments": `{"duration_seconds":1,"reminder":"fuel"}`,
				}},
			}}
			f.provider(terminal)
			f.provider(terminal)
			item := f.wsCommand("conversation.item.create")["item"].(object)
			if item["call_id"] != "timer-call" {
				t.Fatal(item)
			}
			result := object{}
			if err := json.Unmarshal([]byte(item["output"].(string)), &result); err != nil || result["result"] != "ok" {
				t.Fatalf("timer request result: %v, %v", result, err)
			}
			followup := f.wsCommand("response.create")["response"].(object)
			f.provider(object{"type": "response.created", "response": object{"id": "timer-ack", "metadata": followup["metadata"]}})
			f.provider(object{"type": "response.done", "response": object{"id": "timer-ack", "status": "completed", "output": []object{}}})
			p.read("status")
			notice := f.wsCommand("response.create")["response"].(object)
			if !strings.Contains(notice["instructions"].(string), "Your timer is complete.") || !strings.Contains(notice["instructions"].(string), "fuel") {
				t.Fatalf("unexpected unsolicited timer announcement: %v", notice)
			}
		})
	}
}
func TestGrokRealTimerVoiceTool(t *testing.T) {
	f := newGrokFixture(t, nil, nil)
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	input := testPCM(8, 13)
	sendTurn(p, op, 4, 1, input)
	f.wsCommand("input_audio_buffer.append")
	update := f.wsCommand("session.update")["session"].(object)
	tools := update["tools"].([]any)
	found := false
	for _, value := range tools {
		if value.(object)["name"] == "start_real_timer" {
			found = true
		}
	}
	if !found {
		t.Fatalf("timer missing: %v", update)
	}
	f.wsCommand("input_audio_buffer.commit")
	f.provider(f.committed("grok-pilot"))
	p.reply(5)
	f.provider(object{"type": "response.created", "response": object{"id": "grok-timer"}})
	arguments := object{"type": "response.function_call_arguments.done", "call_id": "grok-timer-call", "name": "start_real_timer", "arguments": `{"duration_seconds":1,"reminder":"fuel"}`}
	terminal := object{"type": "response.done", "response_id": "grok-timer", "response": object{"status": "completed", "output": []object{{"type": "function_call", "id": "grok-timer-item", "call_id": "grok-timer-call"}}}}
	f.provider(arguments)
	f.provider(terminal)
	f.provider(arguments)
	f.provider(terminal)
	item := f.wsCommand("conversation.item.create")["item"].(object)
	if item["call_id"] != "grok-timer-call" {
		t.Fatal(item)
	}
	result := object{}
	if err := json.Unmarshal([]byte(item["output"].(string)), &result); err != nil || result["result"] != "ok" {
		t.Fatalf("timer result: %v %v", result, err)
	}
	f.wsCommand("response.create")
	f.provider(object{"type": "response.created", "response": object{"id": "grok-ack"}})
	f.provider(object{"type": "response.done", "response_id": "grok-ack", "response": object{"status": "completed", "output": []object{}}})
	p.read("status")
	notice := f.wsCommand("response.create")["response"].(object)
	if !strings.Contains(notice["instructions"].(string), "Your timer is complete.") {
		t.Fatal(notice)
	}
	f.provider(object{"type": "response.created", "response": object{"id": "grok-alert"}})
	pcm := grokAudio(f, "grok-alert", 0)
	output := grokPlayback(p, op, pcm)
	f.provider(object{"type": "response.audio.done", "response_id": "grok-alert"})
	grokTerminal(f, "grok-alert", "completed")
	if done := p.read("output_done"); done["output_id"] != output {
		t.Fatalf("wrong timer output: %v", done)
	}
}

func TestTimerDispatchChecksCurrentAuthorityAndTarget(t *testing.T) {
	for _, scenario := range []string{"valid", "revoked", "unoffered", "invalid", "duplicate field", "stale", "missing target", "selection during input", "selection after offer"} {
		t.Run(scenario, func(t *testing.T) {
			revoked := make(chan struct{})
			p := &voiceAttachment{epoch: &deliveryEpoch{}, capabilityEnrollment: capabilityEnrollment{revoked: revoked}}
			op := &voiceOperation{ctx: t.Context(), writes: make(chan providerAction, 2)}
			base := &baseDefinition{general: true, author: &baseAuthor{ctx: t.Context(), peer: p}, primitives: map[string]string{"undo": "elapsed_timer_cancel"}, definition: interaction.Definition{LocalProposals: map[string]interaction.ProposalCategory{"undo": interaction.ConversationProposal}}}
			g := &generation{origin: p, epoch: p.epoch, base: base}
			s := &voiceService{current: p, operation: op, generation: g}
			start := func() string {
				id := s.handleRealTimer(op, "start_real_timer", object{"duration_seconds": 300.0})["timer_id"].(string)
				timer := op.realTimers[id]
				t.Cleanup(func() { timer.Stop() })
				return id
			}
			older, id := start(), start()
			op.previousTimer = timerReference{id, p.epoch, base.author, 0}
			s.input = &inputLease{origin: p, epoch: p.epoch, base: base}
			if scenario == "selection during input" {
				s.activities.selection.Revision++
			}
			s.queueTransition(providerCommit)
			defer s.input.stop()
			route := (<-op.writes).route.(*dcsTurn)
			defer route.retire()
			if scenario == "selection during input" {
				if route.previousTimerID != "" || op.previousTimer.id != "" {
					t.Fatal("held input carried stale timer context")
				}
				return
			}
			g.dcs = route
			if route.previousTimerID != id || op.previousTimer.id != "" {
				t.Fatal("preceding start not uniquely bound")
			}
			args, _ := json.Marshal(object{"timer_id": id})
			call := &calls.Call{CallID: "one", Name: "undo", Arguments: string(args)}
			want := "invalid"
			switch scenario {
			case "selection after offer":
				s.activities.selection.Revision++
				want = "stale"
			case "valid":
				want = "ok"
			case "revoked":
				close(revoked)
			case "unoffered":
				delete(base.definition.LocalProposals, "undo")
			case "invalid":
				call.Arguments = `{"timer_id":42}`
			case "missing target":
				call.Arguments = "{}"
			case "duplicate field":
				call.Arguments = `{"timer_id":"other","timer_id":"` + id + `"}`
			case "stale":
				s.handleRealTimer(op, "cancel_real_timer", object{"timer_id": id})
				want = "not_found"
			}
			s.dispatchRioConversationTool(g, call)
			s.dispatchRioConversationTool(g, call)
			if len(op.writes) != 1 {
				t.Fatal("expected exactly one settlement")
			}
			if got := (<-op.writes).rioResult.output["result"]; got != want {
				t.Fatalf("result %v, want %s", got, want)
			}
			if op.realTimers[older] == nil || (op.realTimers[id] != nil) != (want == "invalid" || want == "stale") {
				t.Fatal("unexpected timer effect")
			}
		})
	}
}

func TestLocalTimerReplayAcrossResponses(t *testing.T) {
	f := newRealtimeFixtureWithConfig(t, nil, nil, func(c *serviceConfig) { c.mode = "general" })
	p := realPeer(t, f.ln)
	op := beginOperation(p)
	f.watch(f.peers)
	for i, id := range []string{"initial", "replay"} {
		response := dcsTestTurn(f, p, op, 4+2*i, 1+i, nil)
		f.provider(responseCreated(id, response["metadata"].(object)["turn"].(string)))
		call := object{"type": "function_call", "status": "completed", "id": "item-" + id, "call_id": "same", "name": "start_real_timer", "arguments": `{"duration_seconds":300}`}
		f.provider(object{"type": "response.done", "response": object{"id": id, "status": "completed", "output": []object{call}}})
		if i == 0 {
			item := f.wsCommand("conversation.item.create")["item"].(object)
			var result object
			if json.Unmarshal([]byte(item["output"].(string)), &result) != nil || result["result"] != "ok" {
				t.Fatal(item)
			}
			followup := f.wsCommand("response.create")["response"].(object)
			f.provider(object{"type": "response.created", "response": object{"id": "ack", "metadata": followup["metadata"]}})
			f.provider(object{"type": "response.done", "response": object{"id": "ack", "status": "completed", "output": []object{}}})
			p.read("status")
		}
	}
	f.expectClosed()
}
