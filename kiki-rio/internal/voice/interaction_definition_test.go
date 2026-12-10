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

	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
)

type genericInteractionRoute struct {
	realtimeTurnRoute
	ctx  context.Context
	tool object
}

func (r genericInteractionRoute) turnContext() context.Context                 { return r.ctx }
func (genericInteractionRoute) prepareWrite() error                            { return nil }
func (genericInteractionRoute) contextUpdate(revision uint64) (uint64, string) { return revision, "" }
func (r genericInteractionRoute) interactionContext(first, _, _ bool) *kikiapp.TurnContext {
	return &kikiapp.TurnContext{First: first, Instructions: "Read the published workspace status.", Tools: []object{r.tool}}
}

func TestGenericInteractionDefinitionAcrossAdapters(t *testing.T) {
	tool := object{"type": "function", "name": "workspace_status"}
	for _, provider := range []struct {
		name, message, field string
		grok                 bool
		action               providerActionKind
	}{
		{"OpenAI", "response.create", "response", false, providerCreate},
		{"Grok", "session.update", "session", true, providerCommit},
	} {
		t.Run(provider.name, func(t *testing.T) {
			ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
			received := make(chan object, 1)
			server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				ws, err := websocket.Accept(w, r, nil)
				if err != nil {
					return
				}
				defer ws.CloseNow()
				_, raw, err := ws.Read(ctx)
				var message object
				if err == nil && json.Unmarshal(raw, &message) == nil {
					received <- message
				}
				// Keep the transport alive while Grok writes the commit after the update.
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
			route := genericInteractionRoute{ctx: ctx, tool: tool}
			action := providerAction{providerActionID: providerActionID{kind: provider.action, turn: 1}, dispatch: &providerDispatch{}, route: route}
			if err := p.writeAction(ctx, action); err != nil {
				t.Fatal(err)
			}
			select {
			case message := <-received:
				definition, _ := message[provider.field].(map[string]any)
				if message["type"] != provider.message || definition["instructions"] != "Read the published workspace status." ||
					!reflect.DeepEqual(definition["tools"], []any{tool}) {
					t.Fatalf("generic definition = %#v", message)
				}
			case <-ctx.Done():
				t.Fatal("no interaction definition received")
			}
		})
	}
}
