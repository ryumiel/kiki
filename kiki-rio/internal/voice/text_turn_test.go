package voice

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

func sampleTextTurn() textTurn {
	return textTurn{
		Instructions: "Summarize the note only when asked.",
		Prior:        []textMessage{{Role: "user", Text: "My desk is blue."}, {Role: "assistant", Text: "Would you like a summary?"}},
		Input:        "Yes, summarize it.", Current: func() bool { return true },
		Tool: &textTool{Name: "summarize_note", Description: "Summarize a note", Parameters: object{
			"type": "object", "properties": object{"summary": object{"type": "string"}}, "required": []string{"summary"}, "additionalProperties": false,
		}, Validate: func(raw json.RawMessage) bool {
			var args object
			return json.Unmarshal(raw, &args) == nil && len(args) == 1 && args["summary"] == "Blue desk"
		}},
	}
}

func textToolCall() object {
	return object{"type": "function_call", "id": "item", "call_id": "call1", "name": "summarize_note", "arguments": `{"summary":"Blue desk"}`}
}
func textAnswer() object {
	return object{"type": "message", "id": "item", "role": "assistant", "content": []any{object{"type": "output_text", "text": "Understood."}}}
}
func textTerminal(items ...any) object {
	return object{"id": "response", "status": "completed", "output": items}
}

type textPeer func(*http.Request) (*http.Response, error)

func (p textPeer) RoundTrip(r *http.Request) (*http.Response, error) { return p(r) }

func grokTextFixture(peer textPeer) *voiceService {
	setup := grokSetup{key: "synthetic", client: &http.Client{Transport: peer}, options: defaultGrokOptions()}
	return &voiceService{config: setup.serviceConfig(nil)}
}
func peerResponse(status int, body string) *http.Response {
	return &http.Response{StatusCode: status, Body: io.NopCloser(strings.NewReader(body))}
}

func checkTextContinuation(t *testing.T, input []any) {
	t.Helper()
	call := input[len(input)-2].(object)
	result := input[len(input)-1].(object)
	if call["type"] != "function_call" || call["name"] != "summarize_note" || call["call_id"] != "call1" || result["type"] != "function_call_output" || result["call_id"] != "call1" || result["output"] != "accepted" {
		t.Fatal("unmatched tool result")
	}
}

func TestGrokTextTurn(t *testing.T) {
	requests := 0
	turn := sampleTextTurn()
	s := grokTextFixture(func(r *http.Request) (*http.Response, error) {
		requests++
		var body object
		if r.Method != "POST" || r.URL.String() != "https://api.x.ai/v1/responses" || r.Header.Get("Authorization") != "Bearer synthetic" || json.NewDecoder(r.Body).Decode(&body) != nil || body["store"] != false || body["parallel_tool_calls"] != false || body["model"] != "grok-4.7" || body["previous_response_id"] != nil {
			t.Fatal("unexpected Grok request")
		}
		input := body["input"].([]any)
		tools := body["tools"].([]any)
		item := textAnswer()
		switch requests {
		case 1:
			if len(input) != 2 || input[1].(object)["content"] != "My desk is blue." {
				t.Fatal("unexpected initial context")
			}
		case 2:
			if len(input) != 4 || input[0].(object)["content"] != turn.Instructions || input[2].(object)["role"] != "assistant" || input[2].(object)["content"] != turn.Prior[1].Text || input[3].(object)["content"] != turn.Input {
				t.Fatal("lost clarification")
			}
			item = textToolCall()
		case 3:
			checkTextContinuation(t, input)
		default:
			t.Fatal("unexpected extra inference")
		}
		if requests < 3 && (len(tools) != 1 || tools[0].(object)["name"] != "summarize_note") || requests == 3 && len(tools) != 0 {
			t.Fatal("unexpected tools")
		}
		raw, _ := json.Marshal(textTerminal(object{"type": "reasoning"}, item))
		return peerResponse(200, string(raw)), nil
	})
	initial := turn
	initial.Prior = nil
	initial.Input = "My desk is blue."
	reply, err := s.config.textModel.runTextTurn(t.Context(), initial)
	if err != nil || reply.Call != nil || reply.Text != "Understood." {
		t.Fatal("initial note should receive plain text", err)
	}
	turn.Prior[1].Text = reply.Text
	reply, err = s.config.textModel.runTextTurn(t.Context(), turn)
	if err != nil || reply.Call == nil || reply.Call.ID != "call1" || reply.Call.Name != "summarize_note" || string(reply.Call.Arguments) != textToolCall()["arguments"] || requests != 2 {
		t.Fatal("expected proposal", err)
	}
	if _, err := reply.Continue(t.Context(), "other", "accepted"); err != errTextInvalid {
		t.Fatal("wrong correlation")
	}
	final, err := reply.Continue(t.Context(), reply.Call.ID, "accepted")
	if err != nil || final.Text != "Understood." || final.Call != nil {
		t.Fatal("expected final text", err)
	}
	if _, err := reply.Continue(t.Context(), "call1", "accepted"); err != errTextInvalid || requests != 3 {
		t.Fatal("duplicate continuation")
	}
}

func TestOpenAITextTurn(t *testing.T) {
	for _, mode := range []string{"plain", "call", "wrong request", "wrong response", "wrong item", "wrong call", "wrong argument call"} {
		t.Run(mode, func(t *testing.T) {
			f := newSetupFixture(t, setupFixtureOptions{})
			s := &voiceService{config: serviceConfig{textModel: f.setup.openAIText}}
			turn := sampleTextTurn()
			done := make(chan error, 1)
			var reply textReply
			go func() {
				var err error
				reply, err = s.config.textModel.runTextTurn(f.ctx, turn)
				if mode == "call" && err == nil && reply.Call != nil {
					reply, err = reply.Continue(f.ctx, reply.Call.ID, "accepted")
				}
				done <- err
			}()
			for i := 0; i < 2; i++ {
				var conn *websocket.Conn
				select {
				case conn = <-f.peers:
				case err := <-done:
					t.Fatal("early termination", err)
				case <-f.ctx.Done():
					t.Fatal("setup timeout")
				}
				defer conn.CloseNow()
				read := func(typ string) object {
					_, raw, err := conn.Read(f.ctx)
					var event object
					if err != nil || json.Unmarshal(raw, &event) != nil || event["type"] != typ {
						t.Fatal("expected", typ, err)
					}
					return event
				}
				send := func(event object) {
					if err := writeRealtime(f.ctx, conn, event); err != nil {
						t.Fatal(err)
					}
				}
				session := read("session.update")["session"].(object)
				if session["model"] != personalModel || session["output_modalities"].([]any)[0] != "text" || len(session["tools"].([]any)) != 0 {
					t.Fatal("unexpected session")
				}
				send(object{"type": "session.updated", "session": session})
				create := read("response.create")
				req := create["response"].(object)
				input := req["input"].([]any)
				if req["instructions"] != turn.Instructions || len(req["tools"].([]any)) != 1-i {
					t.Fatal("incorrect request authority")
				}
				if req["conversation"] != "none" || input[1].(object)["role"] != "assistant" || input[2].(object)["content"].([]any)[0].(object)["text"] != turn.Input {
					t.Fatal("unexpected history")
				}
				if i == 1 {
					checkTextContinuation(t, input)
				}
				send(object{"type": "response.created", "response": object{"id": "response", "metadata": req["metadata"]}})
				send(object{"type": "response.output_item.added", "response_id": "response", "item": object{"id": "item"}})
				item := textAnswer()
				if (mode == "call" || mode == "wrong call" || mode == "wrong argument call") && i == 0 {
					item = textToolCall()
				}
				if item["type"] == "function_call" {
					callID := "call1"
					if mode == "wrong argument call" {
						callID = "contradiction"
					}
					send(object{"type": "response.function_call_arguments.done", "response_id": "response", "item_id": "item", "call_id": callID, "arguments": item["arguments"]})
				}
				send(object{"type": "response.output_item.done", "response_id": "response", "item": item})
				if mode == "wrong argument call" {
					// The item contradicts the arguments' call ID, so Rio can close now.
					break
				}
				response := textTerminal(item)
				response["metadata"] = req["metadata"]
				switch mode {
				case "wrong request":
					response["metadata"] = object{"request": "wrong"}
				case "wrong response":
					response["id"] = "wrong"
				case "wrong call":
					item["call_id"] = "other"
				case "wrong item":
					item["id"] = "wrong"
				}
				send(object{"type": "response.done", "response": response})
				if mode != "call" {
					break
				}
			}
			err := <-done
			if mode == "wrong argument call" {
				if err != errTextInvalid || reply.Call != nil {
					t.Fatalf("conflicting call IDs: got err %v, call %v, want errTextInvalid and no call", err, reply.Call)
				}
				return
			}
			if strings.HasPrefix(mode, "wrong") {
				if err == nil {
					t.Fatal("accepted unrelated terminal")
				}
				return
			}
			if err != nil || reply.Text != "Understood." {
				t.Fatal("missing reply", err)
			}
		})
	}
}

func TestTextTurnRejectsInvalidResults(t *testing.T) {
	turn := sampleTextTurn()
	for _, args := range []string{`{"summary":"wrong"}`, `{"summary":"bad","summary":"Blue desk"}`, `{"summary":"\uDC00"}`, "[]", "null", "{"} {
		call := textToolCall()
		call["arguments"] = args
		if _, err := decodeTextReply(textTerminal(call), *turn.Tool); err == nil {
			t.Fatal("invalid arguments")
		}
	}
	for _, terminal := range []object{textTerminal(textToolCall(), textToolCall()), textTerminal(textAnswer(), textToolCall()), textTerminal(), textTerminal(object{"type": "unknown"}), {"status": "failed", "id": "r", "output": []any{textToolCall()}}} {
		if _, err := decodeTextReply(terminal, *turn.Tool); err == nil {
			t.Fatal("ambiguous terminal")
		}
	}
	if _, err := decodeTextReply(textTerminal(textToolCall()), textTool{}); err == nil {
		t.Fatal("unoffered tool")
	}
	turn.Tool.Name = "other"
	if _, err := decodeTextReply(textTerminal(textToolCall()), *turn.Tool); err == nil {
		t.Fatal("wrong offer")
	}
}

func TestTextTurnLifecycle(t *testing.T) {
	turn := sampleTextTurn()
	if _, err := textModel(nil).runTextTurn(t.Context(), turn); err != errTextUnavailable {
		t.Fatal("missing provider")
	}
	for _, mode := range []string{"cancelled before start", "revoked", "late", "timeout", "failure", "oversize", "duplicate", "unbound", "invalid role"} {
		t.Run(mode, func(t *testing.T) {
			ctx, cancel := context.WithCancel(t.Context())
			defer cancel()
			current := true
			turn := sampleTextTurn()
			turn.Current = func() bool { return current }
			want := errTextInvalid
			switch mode {
			case "cancelled before start":
				cancel()
				want = context.Canceled
			case "unbound":
				current = false
				want = errTextRevoked
			case "invalid role":
				turn.Prior[0].Role = "system"
			case "late":
				want = context.Canceled
			case "revoked":
				want = errTextRevoked
			case "timeout":
				var stop context.CancelFunc
				ctx, stop = context.WithTimeout(ctx, 50*time.Millisecond)
				defer stop()
				want = context.DeadlineExceeded
			case "failure":
				want = errTextUnavailable
			}
			count := 0
			s := grokTextFixture(func(r *http.Request) (*http.Response, error) {
				count++
				switch mode {
				case "cancelled before start", "unbound", "invalid role":
					t.Fatal("ineligible input sent")
				case "late":
					cancel()
				case "timeout":
					<-r.Context().Done()
				case "revoked":
					current = false
				case "failure":
					return peerResponse(403, "synthetic private provider message"), nil
				case "oversize":
					return peerResponse(200, strings.Repeat(" ", maxLine+1)), nil
				case "duplicate":
					return peerResponse(200, `{"status":"failed","status":"completed"}`), nil
				}
				raw, _ := json.Marshal(textTerminal(textToolCall()))
				return peerResponse(200, string(raw)), nil
			})
			reply, err := s.config.textModel.runTextTurn(ctx, turn)
			if !errors.Is(err, want) || reply.Call != nil || reply.Text != "" || count > 1 {
				t.Fatal("unexpected settlement", err, count)
			}
		})
	}
}

func TestTextContinuationRequiresOriginalAuthority(t *testing.T) {
	for _, mode := range []string{"cancel", "revoke", "second call"} {
		t.Run(mode, func(t *testing.T) {
			ctx, cancel := context.WithCancel(t.Context())
			defer cancel()
			current := true
			turn := sampleTextTurn()
			turn.Current = func() bool { return current }
			requests := 0
			s := grokTextFixture(func(*http.Request) (*http.Response, error) {
				requests++
				raw, _ := json.Marshal(textTerminal(textToolCall()))
				return peerResponse(200, string(raw)), nil
			})
			proposal, err := s.config.textModel.runTextTurn(ctx, turn)
			if err != nil || proposal.Call == nil {
				t.Fatal("expected proposal", err)
			}
			want, n := errTextRevoked, 1
			switch mode {
			case "cancel":
				cancel()
			case "revoke":
				current = false
			case "second call":
				want, n = errTextInvalid, 2
			}
			reply, err := proposal.Continue(t.Context(), proposal.Call.ID, "accepted")
			if err != want || requests != n || reply.Call != nil {
				t.Fatal("invalid continuation", err, requests)
			}
		})
	}
}

func TestOpenAITextTurnRevokedDuringUpgrade(t *testing.T) {
	var revoked atomic.Bool
	f := newSetupFixture(t, setupFixtureOptions{lateUpgrade: func(*http.Response) { revoked.Store(true) }})
	turn := sampleTextTurn()
	turn.Current = func() bool { return !revoked.Load() }
	s := &voiceService{config: serviceConfig{textModel: f.setup.openAIText}}
	done := make(chan error, 1)
	go func() { _, err := s.config.textModel.runTextTurn(f.ctx, turn); done <- err }()
	select {
	case peer := <-f.peers:
		defer peer.CloseNow()
		_, raw, err := peer.Read(f.ctx)
		if err == nil {
			var event object
			if json.Unmarshal(raw, &event) != nil || event["type"] != "session.update" {
				t.Fatal("unexpected configuration")
			}
			session := event["session"].(object)
			if session["instructions"] == turn.Instructions || len(session["tools"].([]any)) != 0 {
				t.Fatal("revoked instructions or offer sent during upgrade")
			}
			if err := writeRealtime(f.ctx, peer, object{"type": "session.updated", "session": session}); err != nil {
				t.Fatal(err)
			}
		}
		if err := <-done; err != errTextRevoked {
			t.Fatal("unexpected settlement", err)
		}
	case <-f.ctx.Done():
		t.Fatal("no upgrade")
	}
}
