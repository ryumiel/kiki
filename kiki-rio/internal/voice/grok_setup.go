package voice

import (
	"context"
	"encoding/json"
	"errors"
	"net"
	"net/http"
	"net/url"
	"os"
	"runtime"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/coder/websocket"

	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
)

const (
	grokModel        = "grok-voice-3.0"
	grokVoice        = "Sal"
	grokURL          = "wss://api.x.ai/v1/realtime"
	grokPreludeLimit = 8
	// Live responses can carry several seconds of base64-encoded PCM.
	// App-facing output_audio frames are still split at maxFrame samples.
	grokStreamReadLimit = 256 * 1024
)

var errGrokSetup = errors.New("grok realtime setup failed")
var errGrokKeyRequired = errors.New("grok local key is required")

type grokOptions struct {
	model, voice, reasoning string
}

func defaultGrokOptions() grokOptions {
	return grokOptions{model: grokModel, voice: grokVoice, reasoning: "high"}
}

// ServeGrok configures one provider session per admitted Start.
func ServeGrok(ctx context.Context, ln net.Listener, key string) error {
	return serveGrokGeneral(ctx, ln, key, nil)
}

// ServeSupervisedRelayGrok preserves the foreground provider options.
func ServeSupervisedRelayGrok(ctx context.Context, ln net.Listener, key string, diagnostics bool) error {
	options, err := dcsGrokOptions(runtime.GOOS, os.Getenv)
	if err != nil {
		return err
	}
	return serveGrok(ctx, ln, key, options, func(setup grokSetup) serviceConfig {
		config := setup.serviceConfig(nil)
		config.credentialDiagnostics = diagnostics
		return config
	})
}

func ServeManagedGrok(ctx context.Context, ln net.Listener, key string, lifecycle Lifecycle) error {
	return serveGrokGeneral(ctx, ln, key, &lifecycle)
}

func serveGrokGeneral(ctx context.Context, ln net.Listener, key string, lifecycle *Lifecycle) error {
	return serveGrok(ctx, ln, key, defaultGrokOptions(), func(setup grokSetup) serviceConfig {
		return setup.serviceConfig(lifecycle)
	})
}

func serveGrok(ctx context.Context, ln net.Listener, key string, options grokOptions, compose func(grokSetup) serviceConfig) error {
	transport := http.DefaultTransport.(*http.Transport).Clone()
	transport.Proxy = nil
	defer transport.CloseIdleConnections()
	client := &http.Client{
		Transport: transport,
		CheckRedirect: func(*http.Request, []*http.Request) error {
			return http.ErrUseLastResponse
		},
	}
	setup := grokSetup{key: strings.TrimSpace(key), url: grokURL, client: client, options: options}
	return serveVoice(ctx, ln, compose(setup))
}

func (s grokSetup) serviceConfig(lifecycle *Lifecycle) serviceConfig {
	config := grokServiceConfig(s.connect, nil)
	config.lifecycle = lifecycle
	return config
}

type grokSetup struct {
	key     string
	url     string
	client  *http.Client
	options grokOptions
}

func (s grokSetup) connect(ctx context.Context, prompts object) (*websocket.Conn, error) {
	if setupExpiredAt(ctx, time.Now()) {
		return nil, errGrokSetup
	}
	if s.key == "" {
		return nil, errGrokKeyRequired
	}
	conn, _, err := websocket.Dial(ctx, s.url+"?model="+url.QueryEscape(s.options.model), &websocket.DialOptions{
		HTTPClient:      providerUpgradeClient(ctx, s.client),
		HTTPHeader:      http.Header{"Authorization": {"Bearer " + s.key}},
		CompressionMode: websocket.CompressionDisabled,
	})
	if err != nil {
		return nil, errGrokSetup
	}
	if !configureGrokSession(ctx, conn, kikiapp.StandaloneInstructions(prompts), s.options) {
		conn.CloseNow()
		return nil, errGrokSetup
	}
	return conn, nil
}

func configureGrokSession(ctx context.Context, conn *websocket.Conn, instructions string, options grokOptions) bool {
	conn.SetReadLimit(maxLine)
	format := object{"type": "audio/pcm", "rate": 24000}
	update, err := json.Marshal(object{
		"type": "session.update",
		"session": object{
			"voice": options.voice, "instructions": instructions, "tools": []object{},
			"reasoning":      object{"effort": options.reasoning},
			"audio":          object{"input": object{"format": format}, "output": object{"format": format}},
			"turn_detection": object{"type": nil},
		},
	})
	if err != nil || setupExpiredAt(ctx, time.Now()) || conn.Write(ctx, websocket.MessageText, update) != nil {
		return false
	}
	notices := 0
	for !setupExpiredAt(ctx, time.Now()) {
		kind, raw, err := conn.Read(ctx)
		var event struct {
			Type    string `json:"type"`
			Session object `json:"session"`
		}
		if err != nil || kind != websocket.MessageText || !utf8.Valid(raw) || json.Unmarshal(raw, &event) != nil {
			return false
		}
		switch event.Type {
		case "session.created", "conversation.created":
			continue
		case "session.updated":
			return matchesGrokSession(event.Session, instructions, options) && !setupExpiredAt(ctx, time.Now())
		default:
			if notices == grokPreludeLimit || !grokSetupNotice(event.Type) {
				return false
			}
			notices++
		}
	}
	return false
}

func grokSetupNotice(kind string) bool {
	if kind == "" || kind == "error" || len(kind) > 96 || strings.ContainsAny(kind, " \r\n\t") {
		return false
	}
	for _, prefix := range []string{"response.", "conversation.", "input_audio_buffer.", "output_audio_buffer.", "audio."} {
		if strings.HasPrefix(kind, prefix) {
			return false
		}
	}
	return true
}

func matchesGrokSession(session object, instructions string, options grokOptions) bool {
	format := object{"type": "audio/pcm", "rate": float64(24000)}
	required := object{
		"model": options.model, "instructions": instructions, "tools": []any{},
		"reasoning": object{"effort": options.reasoning},
		"audio":     object{"input": object{"format": format}, "output": object{"format": format}},
	}
	if !matchesSessionFields(session, required) {
		return false
	}
	turn, present := session["turn_detection"]
	if !present || !manualGrokTurn(turn) {
		return false
	}
	audio := session["audio"].(object)
	for _, direction := range []string{"input", "output"} {
		side := audio[direction].(object)
		if transport := side["transport"]; transport != nil && transport != "json" {
			return false
		}
	}
	input := audio["input"].(object)
	turn, present = input["turn_detection"]
	return !present || manualGrokTurn(turn)
}

func manualGrokTurn(value any) bool {
	if value == nil {
		return true
	}
	turn, ok := value.(object)
	return ok && (turn["type"] == nil || turn["type"] == "client_controlled")
}
