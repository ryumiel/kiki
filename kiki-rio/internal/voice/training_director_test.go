package voice

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
)

func TestTrainingProviderEmitsAssociatedDirectorFact(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer c.CloseNow()
		ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
		defer cancel()
		if r.URL.RawQuery != "director" {
			c.Read(ctx)
			return
		}
		_, raw, err := c.Read(ctx)
		if err != nil {
			return
		}
		var request object
		if json.Unmarshal(raw, &request) != nil {
			return
		}
		response := request["response"].(map[string]any)
		requestID := response["metadata"].(map[string]any)["request"]
		for _, v := range []object{
			{"type": "response.created", "response": object{"id": "response-1", "metadata": object{"request": requestID}}},
			{"type": "response.output_item.added", "response_id": "response-1", "item": object{"id": "call-1", "type": "function_call", "name": "radio_scene"}},
			{"type": "response.function_call_arguments.delta", "response_id": "response-1", "item_id": "call-1", "delta": `{"action":"clarify","speaker":"tower","slow":false,"context":"","dialogue":"Repeat the full call,`},
			{"type": "response.done", "response": object{"id": "response-1", "status": "completed", "metadata": object{"request": requestID}, "output": []object{{"type": "function_call", "id": "call-1", "name": "radio_scene", "arguments": `{"action":"clarify","speaker":"tower","slow":false,"context":"","dialogue":"Repeat the full call, please."}`}}}},
		} {
			b, _ := json.Marshal(v)
			if c.Write(ctx, websocket.MessageText, b) != nil {
				return
			}
		}
		c.Read(ctx)
	}))
	defer server.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	sockets := map[string]*websocket.Conn{}
	for _, role := range []string{"transcription", "director", "instructor"} {
		c, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http")+"?"+role, nil)
		if err != nil {
			t.Fatal(err)
		}
		sockets[role] = c
	}
	p, err := newTrainingProvider(sockets)
	if err != nil {
		t.Fatal(err)
	}
	defer p.close()
	installer, ok := any(p).(optionalAssessorInstaller)
	if !ok {
		t.Fatal("optional assessor lifetime is missing")
	}
	assessorStarted := make(chan struct{})
	installer.installAssessor(func(ctx context.Context) (*websocket.Conn, error) {
		close(assessorStarted)
		<-ctx.Done()
		return nil, ctx.Err()
	})
	facts := make(chan providerFact, 4)
	done := make(chan error, 1)
	go func() { done <- p.run(ctx, func(f providerFact) bool { facts <- f; return true }) }()
	op := &voiceOperation{ctx: ctx}
	peer := &voiceAttachment{}
	epoch := &deliveryEpoch{}
	if !p.acceptTrainingInput((&trainingOperationState{scene: newTrainingScene()}).input(op, peer, epoch, 9, "item-9", "ready")) {
		t.Fatal("input not admitted")
	}
	select {
	case <-assessorStarted:
	case <-ctx.Done():
		t.Fatal("optional setup did not start")
	}
	select {
	case fact := <-facts:
		if fact.kind != factTrainingStream || fact.stream == nil || fact.stream.input.Operation != op || fact.stream.input.Epoch != epoch || fact.stream.phrase != "Repeat the full call," {
			t.Fatal("missing streamed header event")
		}
	case err := <-done:
		t.Fatalf("provider ended: %v", err)
	case <-ctx.Done():
		t.Fatal("streamed header not emitted")
	}
	select {
	case fact := <-facts:
		if fact.kind != factTrainingDirection || fact.direction == nil || fact.direction.input.Operation != op || fact.direction.input.Peer != peer || fact.direction.input.Epoch != epoch || fact.direction.input.Turn != 9 || fact.direction.direction.Action != trainingClarify {
			t.Fatal("missing typed associated direction")
		}
	case err := <-done:
		t.Fatalf("provider ended: %v", err)
	case <-ctx.Done():
		t.Fatal("director decision not emitted")
	}
}

type directorCodec interface {
	directorRequest(trainingInput, string) ([]byte, error)
	directorTerminal([]byte, string, string) (trainingDirection, error)
}

type directorExchange interface {
	exchangeDirector(context.Context, trainingInput, string) (trainingDirection, error)
}

type optionalAssessorInstaller interface {
	installAssessor(func(context.Context) (*websocket.Conn, error))
}

func TestTrainingDirectorExchangeJoinsCreatedAndTerminal(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer c.CloseNow()
		ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
		defer cancel()
		_, raw, err := c.Read(ctx)
		if err != nil {
			return
		}
		var request object
		if json.Unmarshal(raw, &request) != nil {
			t.Error("invalid request")
			return
		}
		response := request["response"].(map[string]any)
		if response["conversation"] != "none" {
			t.Error("request was not isolated")
		}
		created := object{"type": "response.created", "response": object{"id": "response-1", "metadata": object{"request": "request-1"}}}
		terminal := object{"type": "response.done", "response": object{"id": "response-1", "status": "completed", "metadata": object{"request": "request-1"}, "output": []object{{"type": "function_call", "id": "call-1", "name": "radio_scene", "arguments": `{"action":"clarify","speaker":"tower","slow":false,"context":"","dialogue":"Repeat your full call."}`}}}}
		for _, v := range []object{created, terminal} {
			b, _ := json.Marshal(v)
			if c.Write(ctx, websocket.MessageText, b) != nil {
				return
			}
		}
	}))
	defer server.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	conn, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http"), nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.CloseNow()
	p := &trainingProvider{director: conn}
	exchange, ok := any(p).(directorExchange)
	if !ok {
		t.Fatal("director exchange is missing")
	}
	direction, err := exchange.exchangeDirector(ctx, trainingInput{Turn: 1, Item: "item-1", Text: "ready", Scene: trainingSceneContext{Stage: trainingInitial}}, "request-1")
	if err != nil || direction.Action != trainingClarify {
		t.Fatalf("direction=%+v err=%v", direction, err)
	}
}

func TestTrainingDirectorIsolatedRequestAndStrictTerminal(t *testing.T) {
	codec, ok := any(&trainingProvider{}).(directorCodec)
	if !ok {
		t.Fatal("isolated director codec is missing")
	}
	input := trainingInput{Turn: 7, Item: "item-7", Text: "ready for departure", Scene: trainingSceneContext{Stage: trainingInitial, Pending: trainingBrief}}
	raw, err := codec.directorRequest(input, "request-7")
	if err != nil {
		t.Fatal(err)
	}
	var request object
	if json.Unmarshal(raw, &request) != nil {
		t.Fatal("invalid request JSON")
	}
	response := request["response"].(map[string]any)
	if request["type"] != "response.create" || response["conversation"] != "none" || response["metadata"].(map[string]any)["request"] != "request-7" || response["tool_choice"].(map[string]any)["name"] != "radio_scene" {
		t.Fatalf("unexpected request: %v", request)
	}
	if len(response["input"].([]any)) != 1 {
		t.Fatal("missing isolated input")
	}
	terminal := object{"type": "response.done", "response": object{"id": "response-7", "status": "completed", "metadata": object{"request": "request-7"}, "output": []object{{"type": "function_call", "id": "call-7", "name": "radio_scene", "arguments": `{"action":"clarify","speaker":"tower","slow":false,"context":"","dialogue":"Repeat your full call."}`}}}}
	encode := func(v object) []byte {
		b, e := json.Marshal(v)
		if e != nil {
			t.Fatal(e)
		}
		return b
	}
	direction, err := codec.directorTerminal(encode(terminal), "request-7", "response-7")
	if err != nil || direction.Action != trainingClarify || direction.Speaker != trainingTower || direction.Dialogue != "Repeat your full call." {
		t.Fatalf("direction=%+v err=%v", direction, err)
	}
	for _, tc := range []struct {
		name, request, response string
		mutate                  func(object)
	}{
		{"wrong request", "request-old", "response-7", func(object) {}},
		{"wrong response", "request-7", "response-old", func(object) {}},
		{"preamble", "request-7", "response-7", func(r object) {
			r["output"] = []object{{"type": "message"}, {"type": "function_call", "id": "call-7", "name": "radio_scene", "arguments": `{"action":"clarify","speaker":"tower","slow":false,"context":"","dialogue":"Repeat."}`}}
		}},
		{"wrong speaker", "request-7", "response-7", func(r object) {
			r["output"].([]object)[0]["arguments"] = `{"action":"clarify","speaker":"instructor","slow":false,"context":"","dialogue":"Repeat."}`
		}},
		{"null slow", "request-7", "response-7", func(r object) {
			r["output"].([]object)[0]["arguments"] = `{"action":"clarify","speaker":"tower","slow":null,"context":"","dialogue":"Repeat."}`
		}},
		{"repeated field", "request-7", "response-7", func(r object) {
			r["output"].([]object)[0]["arguments"] = `{"action":"clarify","speaker":"tower","slow":false,"context":"","dialogue":"Repeat.","context":""}`
		}},
		{"unknown field", "request-7", "response-7", func(r object) {
			r["output"].([]object)[0]["arguments"] = `{"action":"clarify","speaker":"tower","slow":false,"context":"","dialogue":"Repeat.","other":true}`
		}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var copy object
			json.Unmarshal(encode(terminal), &copy)
			r := copy["response"].(map[string]any) // Rebuild as object for mutation helpers.
			copyResponse := object{}
			for k, v := range r {
				copyResponse[k] = v
			}
			copy["response"] = copyResponse
			if a, ok := copyResponse["output"].([]any); ok {
				items := make([]object, len(a))
				for i, v := range a {
					items[i] = object(v.(map[string]any))
				}
				copyResponse["output"] = items
			}
			tc.mutate(copyResponse)
			if _, err := codec.directorTerminal(encode(copy), tc.request, tc.response); err == nil {
				t.Fatal("invalid terminal accepted")
			}
		})
	}
}
