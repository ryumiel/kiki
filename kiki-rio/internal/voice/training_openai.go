package voice

import (
	"context"
	"encoding/json"
	"os"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/coder/websocket"

	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
)

func trainingSessionConfigs(delay string) (object, object, object, error) {
	if delay == "" {
		delay = "low"
	}
	if delay != "low" && delay != "minimal" {
		return nil, nil, nil, errPersonalSetup
	}
	format := object{"type": "audio/pcm", "rate": personalRate}
	trans := object{"type": "transcription", "audio": object{"input": object{"format": format, "transcription": object{"model": "gpt-live-transcribe", "prompt": "A training-only naval aviation radio conversation at Fallon.", "keywords": []string{"Navy Fallon Tower", "Gunfighter"}, "languages": []string{"en"}, "delay": delay}, "turn_detection": nil}}}
	directorText, instructorText := trainingRoleInstructions()
	tool := object{"type": "function", "name": "radio_scene", "description": "Choose the current released learner turn's scenario action and natural role dialogue.", "parameters": object{"type": "object", "properties": object{"action": object{"type": "string", "enum": []string{"brief", "clearance", "clarify", "complete", "instructor"}}, "speaker": object{"type": "string", "enum": []string{"tower", "instructor"}}, "slow": object{"type": "boolean"}, "context": object{"type": "string", "maxLength": 400}, "dialogue": object{"type": "string", "maxLength": 1600}}, "required": []string{"action", "speaker", "slow", "context", "dialogue"}}}
	makeRole := func(instructions string, tools []object) object {
		return object{"type": "realtime", "model": personalModel, "instructions": instructions, "tools": tools, "reasoning": object{"effort": "minimal"}, "audio": object{"input": object{"format": format, "transcription": nil, "turn_detection": nil}, "output": object{"format": format, "voice": personalVoice}}}
	}
	director := makeRole(directorText, []object{tool})
	director["output_modalities"] = []string{"text"}
	return trans, director, makeRole(instructorText, []object{}), nil
}

// connectTraining owns one credential read and independent required sockets.
// The optional assessor is deliberately not opened on this readiness path.
func (s personalSetup) connectTraining(ctx context.Context) (map[string]*websocket.Conn, error) {
	sockets, credential, err := s.connectTrainingWithCapabilities(ctx)
	if credential != nil {
		credential.close()
	}
	return sockets, err
}

func (s personalSetup) connectTrainingWithAssessor(ctx context.Context) (map[string]*websocket.Conn, func(context.Context) (*websocket.Conn, error), error) {
	sockets, credential, err := s.connectTrainingWithCapabilities(ctx)
	if err != nil {
		return nil, nil, err
	}
	open := func(ctx context.Context) (*websocket.Conn, error) {
		defer credential.close()
		return credential.openAssessor(ctx)
	}
	return sockets, open, nil
}

type trainingCredentials struct {
	mu       sync.Mutex
	access   string
	setup    personalSetup
	director object
}

func (c *trainingCredentials) close() { c.mu.Lock(); c.access = ""; c.mu.Unlock() }
func (c *trainingCredentials) open(ctx context.Context, config object) (*websocket.Conn, error) {
	c.mu.Lock()
	token := c.access
	c.mu.Unlock()
	if token == "" || ctx.Err() != nil {
		return nil, errPersonalSetup
	}
	return c.setup.openTrainingText(ctx, token, config)
}
func (c *trainingCredentials) openAssessor(ctx context.Context) (*websocket.Conn, error) {
	return c.open(ctx, trainingAssessorConfig())
}
func (c *trainingCredentials) openDirector(ctx context.Context) (*websocket.Conn, error) {
	return c.open(ctx, c.director)
}

func (s personalSetup) connectTrainingWithCapabilities(ctx context.Context) (map[string]*websocket.Conn, *trainingCredentials, error) {
	trans, director, instructor, err := trainingSessionConfigs(os.Getenv("RIO_TRAINING_TRANSCRIPTION_DELAY"))
	if err != nil {
		return nil, nil, errPersonalSetup
	}
	access, err := s.source.load(ctx, s.authPath)
	if err != nil {
		return nil, nil, errPersonalSetup
	}
	sockets := make(map[string]*websocket.Conn, 3)
	success := false
	defer func() {
		if !success {
			for _, c := range sockets {
				c.CloseNow()
			}
		}
	}()
	for _, role := range []struct {
		name, endpoint string
		config         object
		transcription  bool
	}{
		{"transcription", "wss://api.openai.com/v1/realtime?intent=transcription", trans, true},
		{"director", personalRealtimeURL, director, false}, {"instructor", personalRealtimeURL, instructor, false},
	} {
		mint := object{"type": "realtime", "model": personalModel}
		if role.transcription {
			mint = role.config
		}
		credential, e := s.mintSession(ctx, access, mint)
		if e != nil || setupExpiredAt(ctx, time.Now()) || !credential.eligible(s.now()) {
			return nil, nil, errPersonalSetup
		}
		protocols := []string{"realtime", "openai-insecure-api-key." + credential.Value}
		conn, resp, e := websocket.Dial(ctx, role.endpoint, &websocket.DialOptions{HTTPClient: s.client, Subprotocols: protocols, CompressionMode: websocket.CompressionDisabled})
		if e != nil {
			return nil, nil, errPersonalSetup
		}
		sockets[role.name] = conn
		selected := resp.Header.Values("Sec-WebSocket-Protocol")
		if len(selected) != 1 || (selected[0] != protocols[0] && selected[0] != protocols[1]) || configureTrainingSession(ctx, conn, role.config) != nil {
			return nil, nil, errPersonalSetup
		}
	}
	if setupExpiredAt(ctx, time.Now()) {
		return nil, nil, errPersonalSetup
	}
	success = true
	return sockets, &trainingCredentials{access: access, setup: s, director: director}, nil
}

func (s personalSetup) openTrainingText(ctx context.Context, access string, config object) (*websocket.Conn, error) {
	ctx, cancel := context.WithTimeout(ctx, realtimeSetupTimeout)
	defer cancel()
	credential, err := s.mint(ctx, access)
	if err != nil || setupExpiredAt(ctx, time.Now()) || !credential.eligible(s.now()) {
		return nil, errPersonalSetup
	}
	protocols := []string{"realtime", "openai-insecure-api-key." + credential.Value}
	conn, resp, err := websocket.Dial(ctx, personalRealtimeURL, &websocket.DialOptions{HTTPClient: s.client, Subprotocols: protocols, CompressionMode: websocket.CompressionDisabled})
	if err != nil {
		return nil, errPersonalSetup
	}
	selected := resp.Header.Values("Sec-WebSocket-Protocol")
	if len(selected) != 1 || (selected[0] != protocols[0] && selected[0] != protocols[1]) || configureTrainingSession(ctx, conn, config) != nil {
		conn.CloseNow()
		return nil, errPersonalSetup
	}
	return conn, nil
}

func trainingAssessorConfig() object {
	format := object{"type": "audio/pcm", "rate": personalRate}
	instructions := kikiapp.TrainingAssessmentInstructions(trainingPromptFacts(), trainingLessonPolicy)
	tool := object{"type": "function", "name": "private_assessment", "description": "Privately assess current shared transcript by meaning, without changing the scenario.", "parameters": object{"type": "object", "properties": object{"summary": object{"type": "string", "maxLength": 600}, "result": object{"type": "string", "enum": []string{"correct", "needs_practice", "unclear", "conversation"}}}, "required": []string{"summary", "result"}}}
	return object{"type": "realtime", "model": personalModel, "instructions": instructions, "tools": []object{tool}, "reasoning": object{"effort": "minimal"}, "output_modalities": []string{"text"}, "audio": object{"input": object{"format": format, "transcription": nil, "turn_detection": nil}, "output": object{"format": format, "voice": personalVoice}}}
}

func configureTrainingSession(ctx context.Context, conn *websocket.Conn, expected object) error {
	conn.SetReadLimit(maxLine)
	update, err := json.Marshal(object{"type": "session.update", "session": expected})
	if err != nil || setupExpiredAt(ctx, time.Now()) || conn.Write(ctx, websocket.MessageText, update) != nil {
		return errPersonalSetup
	}
	for !setupExpiredAt(ctx, time.Now()) {
		typ, raw, e := conn.Read(ctx)
		if e != nil || typ != websocket.MessageText || !utf8.Valid(raw) {
			return errPersonalSetup
		}
		var event struct {
			Type    string          `json:"type"`
			Session json.RawMessage `json:"session"`
		}
		if json.Unmarshal(raw, &event) != nil {
			return errPersonalSetup
		}
		if event.Type == "session.created" {
			continue
		}
		var actual, want object
		encoded, _ := json.Marshal(expected)
		if event.Type == "session.updated" && json.Unmarshal(event.Session, &actual) == nil && json.Unmarshal(encoded, &want) == nil && matchesTrainingSessionFields(actual, want) && !setupExpiredAt(ctx, time.Now()) {
			return nil
		}
		return errPersonalSetup
	}
	return errPersonalSetup
}

func matchesTrainingSessionFields(actual, want object) bool {
	if want["type"] == "transcription" && actual["type"] == "transcription" {
		transcription := func(session object) object {
			audio, _ := session["audio"].(object)
			input, _ := audio["input"].(object)
			fields, _ := input["transcription"].(object)
			return fields
		}
		if _, echoed := transcription(actual)["delay"]; !echoed {
			// The transcription ACK can omit the requested delay. Keep the
			// comparison strict when it is present, including a null value.
			delete(transcription(want), "delay")
		}
	}
	return matchesSessionFields(actual, want)
}
