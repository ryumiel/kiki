package voice

import (
	"context"
	"os"
	"sync"
	"time"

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
	prompt, keywords, languages := trainingTranscriptionHints()
	trans := object{"type": "transcription", "audio": object{"input": object{"format": format, "transcription": object{"model": "gpt-live-transcribe", "prompt": prompt, "keywords": keywords, "languages": languages, "delay": delay}, "turn_detection": nil}}}
	directorText, instructorText := trainingRoleInstructions()
	tool := trainingDirectorToolDefinition()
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
	return c.setup.openActivityText(ctx, token, config)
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
		if len(selected) != 1 || (selected[0] != protocols[0] && selected[0] != protocols[1]) || configureActivitySession(ctx, conn, role.config) != nil {
			return nil, nil, errPersonalSetup
		}
	}
	if setupExpiredAt(ctx, time.Now()) {
		return nil, nil, errPersonalSetup
	}
	success = true
	return sockets, &trainingCredentials{access: access, setup: s, director: director}, nil
}

func trainingAssessorConfig() object {
	format := object{"type": "audio/pcm", "rate": personalRate}
	instructions := kikiapp.TrainingAssessmentInstructions(trainingPromptFacts(), trainingLessonPolicy)
	tool := trainingAssessorToolDefinition()
	return object{"type": "realtime", "model": personalModel, "instructions": instructions, "tools": []object{tool}, "reasoning": object{"effort": "minimal"}, "output_modalities": []string{"text"}, "audio": object{"input": object{"format": format, "transcription": nil, "turn_detection": nil}, "output": object{"format": format, "voice": personalVoice}}}
}
