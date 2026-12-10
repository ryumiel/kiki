package voice

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"net/url"
	"reflect"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

type trainingSetupAPI interface {
	connectTraining(context.Context) (map[string]*websocket.Conn, error)
}
type trainingOptionalSetupAPI interface {
	connectTrainingWithAssessor(context.Context) (map[string]*websocket.Conn, func(context.Context) (*websocket.Conn, error), error)
}

func TestTrainingDirectorRecoveryUsesAdmittedSource(t *testing.T) {
	var reads, mints atomic.Int32
	updates := make(chan object, 4)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/v1/realtime/client_secrets" {
			mints.Add(1)
			fmt.Fprintf(w, `{"value":"synthetic-ephemeral","expires_at":%d}`, time.Now().Add(time.Minute).Unix())
			return
		}
		c, err := websocket.Accept(w, r, &websocket.AcceptOptions{Subprotocols: []string{"realtime"}})
		if err != nil {
			return
		}
		defer c.CloseNow()
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		_, raw, err := c.Read(ctx)
		if err != nil {
			return
		}
		var update object
		if json.Unmarshal(raw, &update) != nil {
			return
		}
		updates <- update
		response, _ := json.Marshal(object{"type": "session.updated", "session": update["session"]})
		if c.Write(ctx, websocket.MessageText, response) != nil {
			return
		}
		c.Read(ctx)
	}))
	defer server.Close()
	u, _ := url.Parse(server.URL)
	s := newPersonalSetup("synthetic", func(context.Context, string) (string, error) { reads.Add(1); return "synthetic-token", nil }, trainingTestTransport{u, http.DefaultTransport}, time.Now)
	ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
	defer cancel()
	sockets, credential, err := s.connectTrainingWithCapabilities(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer func() {
		for _, c := range sockets {
			c.CloseNow()
		}
	}()
	conn, err := credential.openDirector(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.CloseNow()
	if reads.Load() != 1 || mints.Load() != 4 {
		t.Fatalf("reads=%d mints=%d", reads.Load(), mints.Load())
	}
	for i := 0; i < 3; i++ {
		<-updates
	}
	session := (<-updates)["session"].(map[string]any)
	tools := session["tools"].([]any)
	if len(tools) != 1 || tools[0].(map[string]any)["name"] != "radio_scene" || session["output_modalities"].([]any)[0] != "text" {
		t.Fatal("recovered Director was not configured")
	}
	credential.close()
	if c, err := credential.openDirector(ctx); err == nil {
		c.CloseNow()
		t.Fatal("closed credential reopened")
	}
	if reads.Load() != 1 || mints.Load() != 4 {
		t.Fatal("closed credential performed a read or mint")
	}
}

func TestTrainingOptionalAssessorSharesSingleSourceAndDoesNotGateRequiredSetup(t *testing.T) {
	var reads, mints atomic.Int32
	release := make(chan struct{})
	entered := make(chan struct{})
	updates := make(chan object, 4)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/v1/realtime/client_secrets" {
			if mints.Add(1) == 4 {
				close(entered)
				<-release
			}
			fmt.Fprintf(w, `{"value":"synthetic-ephemeral","expires_at":%d}`, time.Now().Add(time.Minute).Unix())
			return
		}
		ws, err := websocket.Accept(w, r, &websocket.AcceptOptions{Subprotocols: []string{"realtime"}})
		if err != nil {
			return
		}
		defer ws.CloseNow()
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		_, raw, err := ws.Read(ctx)
		if err != nil {
			return
		}
		var update object
		if json.Unmarshal(raw, &update) != nil {
			return
		}
		updates <- update
		data, _ := json.Marshal(object{"type": "session.updated", "session": update["session"]})
		if ws.Write(ctx, websocket.MessageText, data) != nil {
			return
		}
		ws.Read(ctx)
	}))
	defer server.Close()
	u, _ := url.Parse(server.URL)
	s := newPersonalSetup("synthetic", func(context.Context, string) (string, error) { reads.Add(1); return "synthetic-token", nil }, trainingTestTransport{u, http.DefaultTransport}, time.Now)
	api, ok := any(s).(trainingOptionalSetupAPI)
	if !ok {
		t.Fatal("optional assessor setup capability is missing")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
	defer cancel()
	sockets, open, err := api.connectTrainingWithAssessor(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer func() {
		for _, c := range sockets {
			c.CloseNow()
		}
	}()
	if reads.Load() != 1 || mints.Load() != 3 || len(sockets) != 3 || open == nil {
		t.Fatal("required setup did not return independently")
	}
	result := make(chan *websocket.Conn, 1)
	go func() { c, _ := open(ctx); result <- c }()
	select {
	case <-entered:
	case <-ctx.Done():
		t.Fatal("assessor mint did not start")
	}
	select {
	case <-result:
		t.Fatal("held optional setup unexpectedly completed")
	default:
	}
	close(release)
	var assessor *websocket.Conn
	select {
	case assessor = <-result:
	case <-ctx.Done():
		t.Fatal("assessor setup did not complete")
	}
	if assessor == nil {
		t.Fatal("assessor missing")
	}
	defer assessor.CloseNow()
	if reads.Load() != 1 || mints.Load() != 4 {
		t.Fatalf("reads=%d mints=%d", reads.Load(), mints.Load())
	}
	for i := 0; i < 3; i++ {
		<-updates
	}
	config := (<-updates)["session"].(map[string]any)
	tools := config["tools"].([]any)
	audio := config["audio"].(map[string]any)
	input := audio["input"].(map[string]any)
	if len(tools) != 1 || tools[0].(map[string]any)["name"] != "private_assessment" || config["output_modalities"].([]any)[0] != "text" || input["transcription"] != nil || input["turn_detection"] != nil {
		t.Fatalf("unexpected assessor config: %v", config)
	}
}

type trainingTestTransport struct {
	target *url.URL
	base   http.RoundTripper
}

func (tr trainingTestTransport) RoundTrip(r *http.Request) (*http.Response, error) {
	c := r.Clone(r.Context())
	u := *r.URL
	u.Scheme = tr.target.Scheme
	u.Host = tr.target.Host
	c.URL = &u
	return tr.base.RoundTrip(c)
}

func TestTrainingRequiredSetupUsesOneSourceAndSeparateSockets(t *testing.T) {
	for _, requested := range []string{"", "low", "minimal"} {
		name := requested
		wantDelay := requested
		if name == "" {
			name = "default"
			wantDelay = "low"
		}
		t.Run(name, func(t *testing.T) {
			t.Setenv("RIO_TRAINING_TRANSCRIPTION_DELAY", requested)
			checkTrainingRequiredSetup(t, wantDelay)
		})
	}
}

func checkTrainingRequiredSetup(t *testing.T, delay string) {
	t.Helper()
	var reads, mints atomic.Int32
	updates := make(chan object, 3)
	transcriptionMint := make(chan object, 1)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/v1/realtime/client_secrets" {
			n := mints.Add(1)
			var v object
			if json.NewDecoder(r.Body).Decode(&v) != nil {
				t.Error("invalid mint")
			}
			session, ok := v["session"].(map[string]any)
			if !ok || r.Header.Get("Authorization") != "Bearer synthetic-token" || (n == 1 && session["type"] != "transcription") || (n > 1 && (session["type"] != "realtime" || session["model"] != personalModel)) {
				t.Error("unexpected role mint")
			}
			if n == 1 {
				transcriptionMint <- session
			}
			fmt.Fprintf(w, `{"value":"synthetic-ephemeral","expires_at":%d}`, time.Now().Add(time.Minute).Unix())
			return
		}
		ws, err := websocket.Accept(w, r, &websocket.AcceptOptions{Subprotocols: []string{"realtime"}})
		if r.URL.RawQuery != "intent=transcription" && r.URL.RawQuery != "model="+personalModel {
			t.Error("unexpected websocket endpoint")
		}
		if err != nil {
			return
		}
		defer ws.CloseNow()
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		_, raw, err := ws.Read(ctx)
		if err != nil {
			return
		}
		var update object
		if json.Unmarshal(raw, &update) != nil {
			t.Error("invalid update")
			return
		}
		updates <- update
		data, _ := json.Marshal(object{"type": "session.updated", "session": update["session"]})
		ws.Write(ctx, websocket.MessageText, data)
		ws.Read(ctx)
	}))
	defer server.Close()
	u, _ := url.Parse(server.URL)
	s := newPersonalSetup("synthetic", func(context.Context, string) (string, error) { reads.Add(1); return "synthetic-token", nil }, trainingTestTransport{u, http.DefaultTransport}, time.Now)
	api, ok := any(s).(trainingSetupAPI)
	if !ok {
		t.Fatal("required role socket setup is missing")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
	defer cancel()
	sockets, err := api.connectTraining(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer func() {
		for _, ws := range sockets {
			ws.CloseNow()
		}
	}()
	if reads.Load() != 1 || mints.Load() != 3 || len(sockets) != 3 {
		t.Fatalf("reads=%d mints=%d sockets=%d", reads.Load(), mints.Load(), len(sockets))
	}
	minted := <-transcriptionMint
	seen := map[string]bool{}
	for i := 0; i < 3; i++ {
		update := <-updates
		session := update["session"].(map[string]any)
		typ, _ := session["type"].(string)
		if typ == "transcription" {
			seen["transcription"] = true
			audio := session["audio"].(map[string]any)
			input := audio["input"].(map[string]any)
			tr := input["transcription"].(map[string]any)
			if tr["model"] != "gpt-live-transcribe" || tr["delay"] != delay || !reflect.DeepEqual(minted, session) {
				t.Fatalf("transcription delay or mint/update mismatch for %q", delay)
			}
		} else if session["output_modalities"] != nil {
			seen["director"] = true
		} else {
			seen["instructor"] = true
		}
	}
	if len(seen) != 3 {
		t.Fatalf("missing roles: %v", seen)
	}
}

func TestTrainingSessionAcknowledgmentDelay(t *testing.T) {
	transcription := func(session object) object {
		return session["audio"].(object)["input"].(object)["transcription"].(object)
	}
	for _, tc := range []struct {
		name, role, delay string
		change            func(object)
		wantOK            bool
	}{
		{"omitted low", "transcription", "low", func(s object) { delete(transcription(s), "delay") }, true},
		{"omitted minimal", "transcription", "minimal", func(s object) { delete(transcription(s), "delay") }, true},
		{"matching echo", "transcription", "minimal", func(object) {}, true},
		{"wrong echo", "transcription", "minimal", func(s object) { transcription(s)["delay"] = "low" }, false},
		{"null echo", "transcription", "low", func(s object) { transcription(s)["delay"] = nil }, false},
		{"omitted model and delay", "transcription", "low", func(s object) {
			delete(transcription(s), "delay")
			delete(transcription(s), "model")
		}, false},
		{"wrong model and omitted delay", "transcription", "low", func(s object) {
			delete(transcription(s), "delay")
			transcription(s)["model"] = "other-model"
		}, false},
		{"omitted director instructions", "director", "low", func(s object) { delete(s, "instructions") }, false},
		{"omitted instructor instructions", "instructor", "low", func(s object) { delete(s, "instructions") }, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			trans, director, instructor, err := trainingSessionConfigs(tc.delay)
			if err != nil {
				t.Fatal(err)
			}
			expected := map[string]object{"transcription": trans, "director": director, "instructor": instructor}[tc.role]
			ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
			defer cancel()
			server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				ws, err := websocket.Accept(w, r, nil)
				if err != nil {
					t.Error(err)
					return
				}
				defer ws.CloseNow()
				_, raw, err := ws.Read(ctx)
				var update struct {
					Type    string `json:"type"`
					Session object `json:"session"`
				}
				if err != nil || json.Unmarshal(raw, &update) != nil || update.Type != "session.update" {
					t.Error("invalid session.update")
					return
				}
				tc.change(update.Session)
				ack, _ := json.Marshal(object{"type": "session.updated", "session": update.Session})
				if err := ws.Write(ctx, websocket.MessageText, ack); err != nil {
					t.Error(err)
				}
			}))
			defer server.Close()
			ws, _, err := websocket.Dial(ctx, server.URL, nil)
			if err != nil {
				t.Fatal(err)
			}
			defer ws.CloseNow()
			if err := configureActivitySession(ctx, ws, expected); (err == nil) != tc.wantOK {
				t.Fatalf("configureActivitySession() = %v, want success %t", err, tc.wantOK)
			}
		})
	}
}

func TestTrainingRequiredSetupClosesEarlierSocketsOnFailure(t *testing.T) {
	var mints atomic.Int32
	closed := make(chan struct{}, 2)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/v1/realtime/client_secrets" {
			if mints.Add(1) == 3 {
				http.Error(w, "unavailable", http.StatusServiceUnavailable)
				return
			}
			fmt.Fprintf(w, `{"value":"synthetic-ephemeral","expires_at":%d}`, time.Now().Add(time.Minute).Unix())
			return
		}
		ws, err := websocket.Accept(w, r, &websocket.AcceptOptions{Subprotocols: []string{"realtime"}})
		if err != nil {
			return
		}
		defer ws.CloseNow()
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		_, raw, err := ws.Read(ctx)
		if err != nil {
			return
		}
		var update object
		if json.Unmarshal(raw, &update) != nil {
			return
		}
		data, _ := json.Marshal(object{"type": "session.updated", "session": update["session"]})
		if ws.Write(ctx, websocket.MessageText, data) != nil {
			return
		}
		_, _, err = ws.Read(ctx)
		if err != nil && ctx.Err() == nil {
			closed <- struct{}{}
		}
	}))
	defer server.Close()
	u, _ := url.Parse(server.URL)
	s := newPersonalSetup("synthetic", func(context.Context, string) (string, error) { return "synthetic-token", nil }, trainingTestTransport{u, http.DefaultTransport}, time.Now)
	ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
	defer cancel()
	sockets, err := s.connectTraining(ctx)
	if err == nil || sockets != nil {
		t.Fatal("partial setup was accepted")
	}
	for i := 0; i < 2; i++ {
		select {
		case <-closed:
		case <-ctx.Done():
			t.Fatal("partial socket was not closed")
		}
	}
}
