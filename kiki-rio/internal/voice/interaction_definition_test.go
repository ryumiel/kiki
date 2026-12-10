package voice

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"

	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

type genericInteractionRoute struct {
	realtimeTurnRoute
	ctx      context.Context
	tool     object
	revision string
}

func (r genericInteractionRoute) turnContext() context.Context                 { return r.ctx }
func (genericInteractionRoute) prepareWrite() error                            { return nil }
func (genericInteractionRoute) contextUpdate(revision uint64) (uint64, string) { return revision, "" }
func (r genericInteractionRoute) interactionContext(_, _, _ bool) *interaction.TurnContext {
	return &interaction.TurnContext{Registered: true, Definition: interaction.Definition{
		Revision: r.revision, Instructions: "Read the published workspace status.", Tools: []object{r.tool},
	}}
}

func (r genericInteractionRoute) bindCall(call *dcsToolCall) bool {
	return call.Name == r.tool["name"]
}

func (genericInteractionRoute) classifyCall(*dcsToolCall)         {}
func (genericInteractionRoute) isTurnLocalRead(*dcsToolCall) bool { return false }

func TestGenericInteractionDefinitionAcrossAdapters(t *testing.T) {
	const offeredName = "workspace_status"
	tool := object{"type": "function", "name": offeredName}
	for _, provider := range []struct {
		name, message, field string
		grok                 bool
		action               providerActionKind
	}{
		{"OpenAI", "response.create", "response", false, providerCreate},
		{"Grok", "session.update", "session", true, providerCommit},
	} {
		for _, proposal := range []struct {
			name, tool, revision string
			want                 providerFactKind
		}{
			{"offered", offeredName, "test-revision", factScopedTool},
			{"unoffered", "unknown_capability", "test-revision", factInvalid},
			{"withdrawn", offeredName, "", factInvalid},
		} {
			t.Run(provider.name+"/"+proposal.name, func(t *testing.T) {
				ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
				received := make(chan object, 1)
				serverErrors := make(chan error, 1)
				server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
					ws, err := websocket.Accept(w, r, nil)
					if err != nil {
						serverErrors <- err
						return
					}
					defer ws.CloseNow()
					_, raw, err := ws.Read(ctx)
					if err != nil {
						serverErrors <- err
						return
					}
					var message object
					if err := json.Unmarshal(raw, &message); err != nil {
						serverErrors <- err
						return
					}
					received <- message
					if err := writeGenericProposal(ctx, ws, provider.grok, proposal.tool); err != nil {
						serverErrors <- err
					}
					<-ctx.Done()
				}))
				defer server.Close()
				defer cancel()
				ws, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http"), nil)
				if err != nil {
					t.Fatal(err)
				}
				p := newRealtimeProvider(ws)
				defer p.close()
				p.grok = provider.grok
				route := genericInteractionRoute{ctx: ctx, tool: tool, revision: proposal.revision}
				action := providerAction{providerActionID: providerActionID{kind: provider.action, turn: 1}, dispatch: &providerDispatch{}, route: route}
				if err := p.writeAction(ctx, action); err != nil {
					t.Fatal(err)
				}
				select {
				case message := <-received:
					definition, _ := message[provider.field].(map[string]any)
					var wantInstructions string
					wantTools := []any{}
					if proposal.revision != "" {
						wantInstructions, wantTools = "Read the published workspace status.", []any{tool}
					}
					if message["type"] != provider.message || definition["instructions"] != wantInstructions ||
						!reflect.DeepEqual(definition["tools"], wantTools) {
						t.Fatalf("generic definition = %#v", message)
					}
				case err := <-serverErrors:
					t.Fatal(err)
				case <-ctx.Done():
					t.Fatal("no interaction definition received")
				}
				type readResult struct {
					fact providerFact
					err  error
				}
				done := make(chan readResult, 1)
				go func() {
					var received providerFact
					err := p.run(ctx, func(fact providerFact) bool {
						if fact.kind == factCommitted || fact.kind == factCreated {
							return true
						}
						received = fact
						return false
					})
					done <- readResult{received, err}
				}()
				select {
				case result := <-done:
					fact := result.fact
					if fact.kind != proposal.want || fact.kind == factScopedTool && (fact.tool == nil || fact.tool.Name != proposal.tool) {
						t.Fatalf("proposal %q produced fact %+v and error %v, want kind %v", proposal.tool, fact, result.err, proposal.want)
					}
				case err := <-serverErrors:
					t.Fatal(err)
				case <-ctx.Done():
					t.Fatal("no proposal result received")
				}
			})
		}
	}
}

func writeGenericProposal(ctx context.Context, ws *websocket.Conn, grok bool, name string) error {
	const response, call, item, args = "generic-response", "generic-call", "generic-item", "{}"
	if !grok {
		if err := writeJSONMessage(ctx, ws, responseCreated(response, "1")); err != nil {
			return err
		}
		return writeJSONMessage(ctx, ws, object{"type": "response.done", "response": object{
			"id": response, "status": "completed", "output": []object{
				{"id": item, "type": "function_call", "status": "completed", "call_id": call, "name": name, "arguments": args},
			},
		}})
	}
	if _, _, err := ws.Read(ctx); err != nil {
		return err
	}
	for _, message := range []object{
		{"type": "input_audio_buffer.committed", "item_id": "generic-pilot"},
		{"type": "response.created", "response": object{"id": response}},
		{"type": "response.function_call_arguments.done", "response_id": response, "name": name, "call_id": call, "arguments": args},
		{"type": "response.done", "response_id": response, "response": object{
			"status": "completed", "output": []object{{"id": item, "type": "function_call", "call_id": call}},
		}},
	} {
		if err := writeJSONMessage(ctx, ws, message); err != nil {
			return err
		}
	}
	return nil
}
