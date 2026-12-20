package voice

import (
	"bufio"
	"context"
	"encoding/json"
	"maps"
	"net"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

type privateTaskFixturePeer struct {
	peer
	conversation any
	next         int
}

func attachPrivateTaskFixture(t *testing.T, ln net.Listener, supported bool) *privateTaskFixturePeer {
	t.Helper()
	conn, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	conn.SetDeadline(time.Now().Add(8 * time.Second))
	p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	p.send(object{"type": "hello", "version": 3, "request_id": 1, "optional_features": []string{privateTaskFeature}})
	features, _ := p.read("hello_reply")["optional_features"].([]any)
	if slices.Contains(features, any(privateTaskFeature)) != supported {
		t.Fatalf("private task negotiation: %v", features)
	}
	return &privateTaskFixturePeer{p, readBaseFixture(p, "conversation_ready")["conversation_id"], 2}
}

func (p *privateTaskFixturePeer) task(op string, seq int, fields object) object {
	p.t.Helper()
	id := p.next
	p.next++
	frame := object{"type": privateTaskRequest, "request_id": id, "conversation_id": p.conversation, "sequence": seq, "op": op}
	maps.Copy(frame, fields)
	p.send(frame)
	reply := readBaseFixture(p.peer, privateTaskReply)
	if reply["request_id"] != float64(id) || reply["sequence"] != float64(seq) || reply["conversation_id"] != frame["conversation_id"] {
		p.t.Fatalf("task reply identity: %v", reply)
	}
	return reply
}

func (p *privateTaskFixturePeer) expect(op string, seq int, fields object, status string) object {
	p.t.Helper()
	reply := p.task(op, seq, fields)
	if reply["status"] != status {
		p.t.Fatalf("%s %d: %v, want %s", op, seq, reply, status)
	}
	return reply
}

type privateTaskNotice struct {
	key    privateTaskKey
	status string
}

type privateTaskEvents struct {
	released chan privateTaskNotice
	rejected chan privateTaskKey
	expire   chan func()
}

func newPrivateTaskEvents() *privateTaskEvents {
	return &privateTaskEvents{make(chan privateTaskNotice, 4), make(chan privateTaskKey, 1), make(chan func(), 1)}
}

func (e *privateTaskEvents) install(cfg *serviceConfig) {
	cfg.privateTaskHooks = &privateTaskHooks{
		released: func(key privateTaskKey, status string) { e.released <- privateTaskNotice{key, status} },
		claimDone: func(key privateTaskKey, claimed bool) {
			if !claimed {
				e.rejected <- key
			}
		},
	}
}

// Hold the selected deadline until dispatch has been observed. Other requests
// retain their actual context and deadline, including cancellation by shutdown.
func (e *privateTaskEvents) manualDeadline(cfg *serviceConfig, target time.Duration) {
	e.install(cfg)
	cfg.privateTaskHooks.deadline = func(parent context.Context, d time.Duration) (context.Context, context.CancelFunc) {
		if d != target {
			return context.WithTimeout(parent, d)
		}
		ctx, cancel := context.WithCancelCause(parent)
		e.expire <- func() { cancel(context.DeadlineExceeded) }
		return ctx, func() { cancel(context.Canceled) }
	}
}

func (e *privateTaskEvents) waitRelease(t *testing.T, seq int, status string) privateTaskKey {
	t.Helper()
	select {
	case notice := <-e.released:
		if notice.key.sequence != seq || notice.status != status {
			t.Fatalf("released task %d (%s), want %d (%s)", notice.key.sequence, notice.status, seq, status)
		}
		return notice.key
	case <-time.After(time.Second):
		t.Fatalf("private task %d did not release its slot", seq)
		return privateTaskKey{}
	}
}

func (e *privateTaskEvents) waitRejected(t *testing.T, seq int) {
	t.Helper()
	select {
	case key := <-e.rejected:
		if key.sequence != seq {
			t.Fatalf("rejected task %d, want %d", key.sequence, seq)
		}
	case <-time.After(time.Second):
		t.Fatalf("private task %d did not reject its dispatch claim", seq)
	}
}

func (e *privateTaskEvents) expireNow(t *testing.T) {
	t.Helper()
	select {
	case expire := <-e.expire:
		expire()
	default:
		t.Fatal("private task did not arm the expected deadline")
	}
}

func (p *privateTaskFixturePeer) terminal(events *privateTaskEvents, seq int, status string) object {
	p.t.Helper()
	key := events.waitRelease(p.t, seq, status)
	if key.conversation != p.conversation {
		p.t.Fatal("private task completion crossed conversations")
	}
	return p.expect("status", seq, nil, status)
}

func privateTaskPayload(input string, deadline int) object {
	return object{"instructions": "Summarize the garden notes.", "input": input, "deadline_ms": deadline}
}

func privateTaskFixtureListener(ln net.Listener) net.Listener {
	return &capabilityFixtureListener{Listener: ln}
}

func TestSessionPrivateTaskCancelAtDispatchClaim(t *testing.T) {
	prepared, release := make(chan struct{}, 1), make(chan struct{}, 1)
	started, cancelled := make(chan struct{}, 1), make(chan struct{}, 1)
	finish := make(chan struct{})
	var calls atomic.Int32
	f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(cfg *serviceConfig) {
		cfg.beforePrivateTaskClaim = func(ctx context.Context) {
			prepared <- struct{}{}
			select {
			case <-release:
			case <-ctx.Done():
			}
		}
		cfg.privateTaskModel = func(ctx context.Context, _, _ string) (string, error) {
			calls.Add(1)
			started <- struct{}{}
			<-ctx.Done()
			cancelled <- struct{}{}
			select {
			case <-finish:
			case <-t.Context().Done():
			}
			return "Late result", nil
		}
	})
	p := attachPrivateTaskFixture(t, f.ln, true)
	awaitTaskSignal := func(ch <-chan struct{}) {
		t.Helper()
		select {
		case <-ch:
		case <-f.ctx.Done():
			t.Fatal("private task did not reach fixture checkpoint")
		}
	}
	defer close(finish)

	input := privateTaskPayload("Sprouts are ready.", 5000)
	p.expect("submit", 1, input, "pending")
	awaitTaskSignal(prepared)
	if r := p.expect("cancel", 1, nil, "cancelled"); r["dispatch"] != "unclaimed" {
		t.Fatal(r)
	}
	p.expect("submit", 1, input, "cancelled")
	p.expect("submit", 1, privateTaskPayload("Different snapshot", 5000), "conflict")

	p.expect("submit", 2, input, "pending")
	awaitTaskSignal(prepared)
	release <- struct{}{}
	awaitTaskSignal(started)
	if r := p.expect("cancel", 2, nil, "cancelled"); r["dispatch"] != "claimed" {
		t.Fatal(r)
	}
	awaitTaskSignal(cancelled)
	p.expect("submit", 3, input, "busy")
	p.expect("submit", 3, input, "busy")
	if calls.Load() != 1 {
		t.Fatalf("dispatch count = %d", calls.Load())
	}
	if r := p.expect("status", 2, nil, "cancelled"); r["text"] != nil {
		t.Fatal(r)
	}
}

func TestSessionPrivateTaskRetiresAcrossOwnerAndConversation(t *testing.T) {
	for _, change := range []string{"restart", "disconnect", "enrollment_revoke"} {
		for _, claimed := range []bool{false, true} {
			name := "before_claim"
			if claimed {
				name = "after_claim"
			}
			t.Run(change+"/"+name, func(t *testing.T) {
				prepared, started, mayClaim := make(chan context.Context, 1), make(chan context.Context, 1), make(chan struct{}, 1)
				finish := make(chan struct{}, 1)
				defer func() {
					select {
					case finish <- struct{}{}:
					default:
					}
				}()
				revoked := make(chan struct{})
				events := newPrivateTaskEvents()
				f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
					return &capabilityFixtureListener{Listener: ln, enrollment: &capabilityEnrollment{device: [16]byte{1}, revoked: revoked}}
				}, nil, func(cfg *serviceConfig) {
					events.install(cfg)
					cfg.beforePrivateTaskClaim = func(ctx context.Context) {
						prepared <- ctx
						select {
						case <-mayClaim:
						case <-ctx.Done():
						}
					}
					cfg.privateTaskModel = func(ctx context.Context, _, input string) (string, error) {
						if input != "Seeds" {
							return "Successor garden result", nil
						}
						started <- ctx
						<-finish
						return "Original owner only", nil
					}
				})
				p := attachPrivateTaskFixture(t, f.ln, true)
				other := attachPrivateTaskFixture(t, f.ln, true)
				p.expect("submit", 1, privateTaskPayload("Seeds", 5000), "pending")
				var taskContext context.Context
				select {
				case taskContext = <-prepared:
				case <-f.ctx.Done():
					t.Fatal("claim was not prepared")
				}
				if claimed {
					mayClaim <- struct{}{}
					select {
					case <-started:
					case <-f.ctx.Done():
						t.Fatal("claim did not dispatch")
					}
				}
				other.expect("status", 1, nil, "unknown")
				switch change {
				case "restart":
					old := p.conversation
					p.send(object{"type": "conversation_restart", "request_id": p.next, "conversation_id": old})
					p.next++
					r := readBaseFixture(p.peer, "conversation_restart_reply")
					if r["result"] != "ok" || r["conversation_id"] == old {
						t.Fatal(r)
					}
					p.expect("submit", 1, privateTaskPayload("Old conversation", 1000), "stale")
					p.conversation = r["conversation_id"]
					p.expect("status", 1, nil, "unknown")
				case "disconnect":
					p.c.Close()
					other.expect("status", 1, nil, "unknown")
				case "enrollment_revoke":
					close(revoked)
				}
				select {
				case <-taskContext.Done():
				case <-f.ctx.Done():
					t.Fatal("retirement did not cancel task")
				}
				if !claimed {
					mayClaim <- struct{}{}
					events.waitRejected(t, 1)
					select {
					case <-started:
						t.Fatal("retired task reached the provider")
					default:
					}
				}
				if claimed && change != "enrollment_revoke" {
					finish <- struct{}{}
					successor := other
					if change == "restart" {
						successor = p
					}
					events.waitRelease(t, 1, "retired")
					successor.expect("submit", 1, privateTaskPayload("New plot", 1000), "pending")
					mayClaim <- struct{}{}
					if reply := successor.terminal(events, 1, "completed"); reply["text"] != "Successor garden result" {
						t.Fatalf("original owner result appeared on successor scope: %v", reply)
					}
				}
			})
		}
	}
}

func TestSessionPrivateTaskRetentionAndLimits(t *testing.T) {
	events := newPrivateTaskEvents()
	entered := make(chan struct{})
	var calls atomic.Int32
	f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(cfg *serviceConfig) {
		events.manualDeadline(cfg, 25*time.Millisecond)
		cfg.privateTaskModel = func(ctx context.Context, _, input string) (string, error) {
			calls.Add(1)
			switch input {
			case "wait":
				close(entered)
				<-ctx.Done()
				return "", ctx.Err()
			case "malformed":
				return strings.Repeat("🍀", 4001), nil
			}
			return "Garden snapshot", nil
		}
	})
	p := attachPrivateTaskFixture(t, f.ln, true)
	p.expect("submit", 1, privateTaskPayload("wait", 25), "pending")
	select {
	case <-entered:
	case <-f.ctx.Done():
		t.Fatal("private task was not dispatched before deadline")
	}
	events.expireNow(t)
	p.terminal(events, 1, "timeout")
	p.expect("submit", 2, privateTaskPayload("malformed", 2000), "pending")
	p.terminal(events, 2, "failed")
	for i := 3; i <= privateTaskRetention+2; i++ {
		p.expect("submit", i, privateTaskPayload("Plant ledger", 2000), "pending")
		p.terminal(events, i, "completed")
	}
	p.expect("submit", 1, privateTaskPayload("wait", 25), "expired")
	p.expect("submit", 2, privateTaskPayload("malformed", 2000), "expired")
	p.expect("submit", 3, privateTaskPayload("Plant ledger", 2000), "completed")
	p.expect("submit", 3, privateTaskPayload("Changed ledger", 2000), "conflict")
	if calls.Load() != privateTaskRetention+2 {
		t.Fatalf("dispatch count = %d", calls.Load())
	}

	for _, payload := range []object{
		privateTaskPayload(strings.Repeat("x", privateTaskMaxInput+1), 500),
		privateTaskPayload(strings.Repeat("é", privateTaskMaxInput/2+1), 500),
		privateTaskPayload("x", privateTaskMaxDeadlineMS+1),
		{"instructions": strings.Repeat("x", privateTaskMaxInstructions+1), "input": "snapshot", "deadline_ms": 500},
	} {
		maps.Copy(payload, object{"type": privateTaskRequest, "request_id": 1, "sequence": 1, "op": "submit", "conversation_id": p.conversation})
		frame, _ := json.Marshal(payload)
		if _, err := decodeShared(frame, true); err == nil {
			t.Fatalf("invalid task passed wire limits (%d wire bytes)", len(frame))
		}
	}
}

func TestSessionPrivateTaskUnsupportedProviderDoesNotAdvertise(t *testing.T) {
	f := newRealtimeFixture(t, privateTaskFixtureListener)
	p := attachPrivateTaskFixture(t, f.ln, false)
	p.expect("submit", 1, privateTaskPayload("Seedlings", 1000), "unsupported")
}
func TestSessionPrivateTaskDropsQueuedRepliesOnRetirement(t *testing.T) {
	for _, tc := range []struct {
		name, status string
		shutdown     bool
	}{
		{"restart_completed", "completed", false},
		{"restart_expired", "expired", false},
		{"restart_unknown", "unknown", false},
		{"shutdown_completed", "completed", true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			client, server := net.Pipe()
			defer client.Close()
			defer server.Close()
			ctx, cancel := context.WithCancel(t.Context())
			defer cancel()
			s := &voiceService{ctx: ctx}
			s.shared.Open()
			p := &voiceAttachment{
				conn: server, out: make(chan deliveryItem, 2),
				privateTasks:         &privateTaskScope{},
				capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})},
			}
			p.attachment = &attachment{
				shared: true, hello: true, activityFeatures: []string{privateTaskFeature},
				send: func(frame object) error { return p.enqueue(deliveryItem{message: frame}) },
			}
			s.peers = map[*voiceAttachment]struct{}{p: {}}
			if tc.status != "unknown" {
				p.privateTasks.highWater = 1
			}
			if tc.status == "completed" {
				s.privateTaskHistory = []privateTaskRecord{{
					key:    privateTaskKey{p, s.shared.ID(), 1},
					status: "completed", dispatch: "claimed", text: "Original garden result",
				}}
			}
			if err := s.handlePrivateTask(p, object{"op": "status", "sequence": float64(1),
				"conversation_id": s.shared.ID(), "request_id": float64(5)}); err != nil {
				t.Fatal(err)
			}
			if len(p.out) != 1 {
				t.Fatal("reply was not queued")
			}
			enqueued := <-p.out
			if enqueued.message["status"] != tc.status {
				t.Fatalf("expected %s receipt, got %v", tc.status, enqueued.message)
			}
			p.out <- enqueued
			if tc.shutdown {
				cancel()
			} else {
				s.retirePrivateTasks(nil)
			}
			if err := p.send(object{"type": "heartbeat"}); err != nil {
				t.Fatal(err)
			}
			close(p.out)
			written := make(chan error, 1)
			go func() { written <- s.writeDelivery(p) }()
			pair := peer{t, client, bufio.NewReaderSize(client, maxLine)}
			pair.read("heartbeat")
			if err := <-written; err != nil {
				t.Fatal(err)
			}
		})
	}
}

func TestSessionPrivateTaskRequiresScalarJSON(t *testing.T) {
	for _, tc := range []struct {
		raw  string
		text string
	}{
		{`"\uD800"`, ""},
		{`"\uDC00"`, ""},
		{`"\uD83C\uDF31"`, "🌱"},
		{`"\uFFFD"`, "�"},
	} {
		for _, field := range []string{"instructions", "input"} {
			req := privateTaskPayload("Garden ledger", 1000)
			maps.Copy(req, object{"type": privateTaskRequest, "request_id": 1, "sequence": 1,
				"op": "submit", "conversation_id": newConversationID()})
			req[field] = json.RawMessage(tc.raw)
			line, err := json.Marshal(req)
			if err != nil {
				t.Fatal(err)
			}
			command, err := decodeShared(line, true)
			if tc.text == "" && err == nil {
				t.Fatalf("accepted malformed %s %s", field, tc.raw)
			}
			if tc.text != "" && (err != nil || command.data[field] != tc.text) {
				t.Fatalf("valid scalar %s changed: %v, %v", tc.raw, command, err)
			}
		}
	}
}

func TestSessionPrivateTaskOpenAIResultThroughProductionAdapter(t *testing.T) {
	result := strings.Repeat("a", privateTaskMaxText)
	fullArguments, err := json.Marshal(object{"text": result})
	if err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		name      string
		arguments any
		status    string
		text      string
	}{
		{"full_result", string(fullArguments), "completed", result},
		{"empty_assistant", `{"text":"Only the function."}`, "completed", "Only the function."},
		{"assistant_and_function", `{"text":"Only the function."}`, "completed", "Only the function."},
		{"bad_nested_escape", `{"text":"\uD800"}`, "failed", ""},
		{"bad_outer_escape", json.RawMessage(`"{\"text\":\"\uDC00\"}"`), "failed", ""},
		{"valid_pair", `{"text":"\uD83C\uDF31\uFFFD"}`, "completed", "🌱�"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			testSessionPrivateTaskOpenAIResult(t, tc.arguments, tc.status, tc.text, tc.name)
		})
	}
}

func testSessionPrivateTaskOpenAIResult(t *testing.T, arguments any, status, text string, mode string) {
	events := newPrivateTaskEvents()
	f := newSetupFixture(t, setupFixtureOptions{wrapListener: privateTaskFixtureListener, configure: events.install})
	p := attachPrivateTaskFixture(t, f.ln, personalSourceSupported)
	if !personalSourceSupported {
		p.expect("submit", 1, privateTaskPayload("Garden ledger", 4000), "unsupported")
		f.expectCounts(0, 0, 0)
		return
	}
	payload := privateTaskPayload("Garden ledger", 4000)
	p.expect("submit", 1, payload, "pending")
	f.watch(f.peers)
	update := f.wsCommand("session.update")["session"].(object)
	tools := update["tools"].([]any)
	if update["instructions"] != payload["instructions"] || len(tools) != 1 ||
		tools[0].(object)["name"] != "private_task_result" {
		t.Fatalf("unexpected private session setup: %v", update)
	}
	f.provider(object{"type": "session.updated", "session": update})

	create := f.wsCommand("response.create")
	request := create["event_id"]
	response := create["response"].(object)
	if response["conversation"] != "none" || response["metadata"].(object)["request"] != request ||
		response["tool_choice"].(object)["name"] != "private_task_result" ||
		!slices.Equal(response["output_modalities"].([]any), []any{"text"}) {
		t.Fatalf("unexpected private response request: %v", create)
	}
	input := response["input"].([]any)
	if len(input) != 1 || input[0].(object)["content"].([]any)[0].(object)["text"] != "Garden ledger" {
		t.Fatalf("unexpected model input: %v", input)
	}
	f.provider(object{"type": "response.created", "response": object{
		"id": "garden-response", "metadata": object{"request": request},
	}})
	call := object{"type": "function_call", "id": "garden-result", "name": "private_task_result", "arguments": arguments}
	output := []object{call}
	if mode == "assistant_and_function" || mode == "empty_assistant" {
		call["status"] = "completed"
		output = []object{{"type": "message", "role": "assistant", "status": "completed", "id": "garden-aside", "content": []object{{"type": "output_text", "text": "Discard me."}}}, call}
		if mode == "empty_assistant" {
			output[0]["content"] = []object{}
		}
	}
	f.provider(object{"type": "response.done", "response": object{"id": "garden-response", "status": "completed", "metadata": object{"request": request}, "output": output}})
	if reply := p.terminal(events, 1, status); (text == "" && reply["text"] != nil) || (text != "" && reply["text"] != text) {
		t.Fatal("decoded provider result differs from the expected outcome")
	}
	f.expectCounts(1, 1, 1)
}
func TestSessionPrivateTaskRejectsAmbiguousProviderArguments(t *testing.T) {
	for _, middle := range []string{
		`"arguments":1,"arguments":"{\"text\":\"Garden\"}"`,
		`"arguments":"\uD800","Arguments":"{\"text\":\"Garden\"}"`,
		`"Arguments":"{\"text\":\"Garden\"}"`,
		`"argumentſ":"{\"text\":\"Garden\"}"`,
		`"arguments":1,"argumentſ":"{\"text\":\"Garden\"}"`,
	} {
		raw := []byte(`{"type":"response.done","response":{"id":"fixture-response","status":"completed",
			"metadata":{"request":"fixture-request"},"output":[{"type":"function_call","id":"fixture-item",
			"name":"private_task_result",` + middle + `}]}}`)
		if !json.Valid(raw) {
			t.Fatal("invalid regression fixture")
		}
		if _, err := (isolatedItems{}).terminal(raw, "fixture-request", "fixture-response", "private_task_result", maxLine); err == nil {
			t.Fatalf("accepted ambiguous provider result: %s", middle)
		}
	}
}
