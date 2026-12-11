package voice

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/coder/websocket"
)

const (
	personalModel         = "gpt-realtime-2.1"
	personalMintURL       = "https://api.openai.com/v1/realtime/client_secrets"
	personalRealtimeURL   = "wss://api.openai.com/v1/realtime?model=" + personalModel
	personalTranscription = "gpt-4o-mini-transcribe"
	personalVoice         = "marin"
	personalRate          = 24000
)

var errPersonalSetup = errors.New("openai personal setup failed")

// ServeOpenAI reads the selected source only for a new operation that the
// common standalone service owner admits.
func ServeOpenAI(ctx context.Context, ln net.Listener, authPath string) error {
	return serveOpenAIGeneral(ctx, ln, authPath, nil)
}

// Share the slot across managed starts. A native read may outlive its caller.
var preflightSource = personalSource{read: readPlatformPersonalSource, slot: make(chan struct{}, 1)}

// CheckOpenAICredential checks the private source locally without contacting OpenAI.
func CheckOpenAICredential(ctx context.Context, authPath string) error {
	return preflightSource.checkCredential(ctx, authPath)
}

func (source personalSource) checkCredential(ctx context.Context, authPath string) error {
	if authPath == "" {
		return errPersonalSource
	}
	ctx, cancel := context.WithTimeout(ctx, 8*time.Second)
	defer cancel()
	_, err := source.load(ctx, authPath)
	return err
}

// ServeSupervisedRelayOpenAI uses the same provider transport with the
// launcher-owned activity and the foreground credential diagnostics.
func ServeSupervisedRelayOpenAI(ctx context.Context, ln net.Listener, authPath string, diagnostics bool) error {
	return serveOpenAI(ctx, ln, authPath, func(setup personalSetup) serviceConfig {
		config := realtimeConfig(setup.connect, nil, false, false)
		config.generalInstructions = true
		config.credentialDiagnostics = diagnostics
		return config
	})
}

func ServeManagedOpenAI(ctx context.Context, ln net.Listener, authPath string, lifecycle Lifecycle) error {
	return serveOpenAIGeneral(ctx, ln, authPath, &lifecycle)
}

func ServeManagedOpenAIOwnerRequired(ctx context.Context, ln net.Listener, authPath, requiredActivity string, lifecycle Lifecycle) error {
	return serveOpenAI(ctx, ln, authPath, func(setup personalSetup) serviceConfig {
		config := setup.serviceConfig(&lifecycle)
		config.requiredActivity = requiredActivity
		return config
	})
}

func serveOpenAIGeneral(ctx context.Context, ln net.Listener, authPath string, lifecycle *Lifecycle) error {
	return serveOpenAI(ctx, ln, authPath, func(setup personalSetup) serviceConfig {
		return setup.serviceConfig(lifecycle)
	})
}

func serveOpenAI(ctx context.Context, ln net.Listener, authPath string, compose func(personalSetup) serviceConfig) error {
	transport := personalHTTPTransport()
	defer transport.CloseIdleConnections()
	setup := newPersonalSetup(authPath, readPlatformPersonalSource, transport, time.Now)
	config := compose(setup)
	setup.installPrivateTaskModel(&config)
	return serveVoice(ctx, ln, config)
}

func (s personalSetup) installPrivateTaskModel(config *serviceConfig) {
	if personalSourceSupported {
		s.source.slot = make(chan struct{}, 1)
		config.privateTaskModel = s.runSessionPrivateModel
	}
}

func (s personalSetup) serviceConfig(lifecycle *Lifecycle) serviceConfig {
	config := realtimeConfig(s.connect, nil, false, true)
	config.lifecycle = lifecycle
	config.generalInstructions = true
	if swiftTrainingVoiceBuilt || windowsTrainingVoiceBuilt {
		// A stalled platform credential read in the advisory lane must
		// not consume the primary lane's native read slot.
		lanes := [2]personalSetup{s, s}
		for i := range lanes {
			lanes[i].source.slot = make(chan struct{}, 1)
		}
		config.activityModel = func(ctx context.Context, lane int, instructions, input string, schema object, preview func(string) bool) (object, error) {
			return lanes[lane].runClientActivityModel(ctx, instructions, input, schema, preview)
		}
		config.activitySpeech = synthesizeClientActivity
		audio := s
		audio.source.slot = make(chan struct{}, 1)
		config.activityAudio = audio.openActivityAudio
	}
	return config
}

func personalHTTPTransport() *http.Transport {
	transport := http.DefaultTransport.(*http.Transport).Clone()
	transport.Proxy = nil
	transport.DisableKeepAlives = true
	return transport
}

type personalSetup struct {
	authPath string
	source   personalSource
	client   *http.Client
	now      func() time.Time
}

func newPersonalSetup(path string, read sourceReader, transport http.RoundTripper, now func() time.Time) personalSetup {
	return personalSetup{
		authPath: path,
		source:   personalSource{read: read, slot: make(chan struct{}, 1)},
		client: &http.Client{
			Transport:     transport,
			CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
		},
		now: now,
	}
}

type ephemeralCredential struct {
	Value   string  `json:"value"`
	Expires float64 `json:"expires_at"`
}

func (e ephemeralCredential) eligible(now time.Time) bool {
	if len(e.Value) == 0 || len(e.Value) > maxPersonalTokenBytes {
		return false
	}
	for _, c := range e.Value {
		if !(c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' ||
			c == 0x60 || strings.ContainsRune("!#$%&'*+.^_|~-", c)) {
			return false
		}
	}
	seconds := float64(now.Unix()) + float64(now.Nanosecond())/1e9
	return e.Expires <= 100_000_000_000 && e.Expires-seconds >= 10
}

func (s personalSetup) mint(ctx context.Context, access string) (ephemeralCredential, error) {
	return s.mintSession(ctx, access, object{"type": "realtime", "model": personalModel})
}

func (s personalSetup) mintSession(ctx context.Context, access string, session object) (ephemeralCredential, error) {
	var credential ephemeralCredential
	if setupExpiredAt(ctx, time.Now()) {
		return credential, errPersonalSetup
	}
	body, err := json.Marshal(object{"session": session})
	if err != nil {
		return credential, errPersonalSetup
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, personalMintURL, strings.NewReader(string(body)))
	if err != nil {
		return credential, errPersonalSetup
	}
	req.Header.Set("Authorization", "Bearer "+access)
	req.Header.Set("Content-Type", "application/json")
	resp, err := s.client.Do(req)
	if err != nil {
		return credential, errPersonalSetup
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK || len(resp.Header.Values("Location")) != 0 {
		return credential, errPersonalSetup
	}
	raw, err := io.ReadAll(io.LimitReader(resp.Body, maxLine+1))
	if err != nil || len(raw) > maxLine || !utf8.Valid(raw) {
		return credential, errPersonalSetup
	}
	var shape map[string]json.RawMessage
	if json.Unmarshal(raw, &shape) != nil {
		return credential, errPersonalSetup
	}
	// The v2 route accepts a nested credential when client_secret is an object.
	if nested := shape["client_secret"]; len(nested) > 0 && nested[0] == '{' {
		shape = nil
		if json.Unmarshal(nested, &shape) != nil {
			return credential, errPersonalSetup
		}
	}
	var expires *float64
	if json.Unmarshal(shape["value"], &credential.Value) != nil ||
		json.Unmarshal(shape["expires_at"], &expires) != nil || expires == nil {
		return ephemeralCredential{}, errPersonalSetup
	}
	credential.Expires = *expires
	if !credential.eligible(s.now()) {
		return ephemeralCredential{}, errPersonalSetup
	}
	return credential, nil
}

type personalAudioFormat struct {
	Type string `json:"type"`
	Rate int    `json:"rate"`
}

type personalInputConfig struct {
	Format        personalAudioFormat `json:"format"`
	Turn          json.RawMessage     `json:"turn_detection"`
	Transcription struct {
		Model string `json:"model"`
	} `json:"transcription"`
}

type personalOutputConfig struct {
	Format personalAudioFormat `json:"format"`
	Voice  string              `json:"voice"`
}

type personalSessionConfig struct {
	Type         string            `json:"type"`
	Model        string            `json:"model"`
	Instructions string            `json:"instructions"`
	Tools        []json.RawMessage `json:"tools"`
	Include      []string          `json:"include,omitempty"`
	Audio        struct {
		Input  personalInputConfig  `json:"input"`
		Output personalOutputConfig `json:"output"`
	} `json:"audio"`
}

func expectedPersonalSession() personalSessionConfig {
	cfg := personalSessionConfig{
		Type: "realtime", Model: personalModel,
		Tools: []json.RawMessage{},
	}
	format := personalAudioFormat{Type: "audio/pcm", Rate: personalRate}
	cfg.Audio.Input.Format = format
	cfg.Audio.Input.Turn = json.RawMessage("null")
	cfg.Audio.Input.Transcription.Model = personalTranscription
	cfg.Audio.Output = personalOutputConfig{Format: format, Voice: personalVoice}
	return cfg
}

func (expected personalSessionConfig) matches(raw []byte) bool {
	var actual, want object
	data, err := json.Marshal(expected)
	if err != nil || json.Unmarshal(data, &want) != nil || json.Unmarshal(raw, &actual) != nil {
		return false
	}
	// Some session acknowledgements omit optional returned event fields.
	// A reply can only approve a program if its ASR evidence actually arrives.
	delete(want, "include")
	return matchesSessionFields(actual, want)
}

func matchesSessionFields(actual, expected any) bool {
	switch want := expected.(type) {
	case object:
		got, ok := actual.(object)
		if !ok || got == nil {
			return false
		}
		for key, value := range want {
			found, present := got[key]
			if !present || !matchesSessionFields(found, value) {
				return false
			}
		}
		return true
	case []any:
		got, ok := actual.([]any)
		if !ok || len(got) != len(want) {
			return false
		}
		for i, value := range want {
			if !matchesSessionFields(got[i], value) {
				return false
			}
		}
		return true
	case string, float64, bool, nil:
		return actual == want
	default:
		return false
	}
}

func configurePersonalSession(ctx context.Context, conn *websocket.Conn, expected personalSessionConfig) error {
	conn.SetReadLimit(maxLine)
	update, err := json.Marshal(object{"type": "session.update", "session": expected})
	if err != nil || setupExpiredAt(ctx, time.Now()) {
		return errPersonalSetup
	}
	if conn.Write(ctx, websocket.MessageText, update) != nil {
		return errPersonalSetup
	}
	for !setupExpiredAt(ctx, time.Now()) {
		messageType, raw, err := conn.Read(ctx)
		if err != nil || messageType != websocket.MessageText || !utf8.Valid(raw) {
			return errPersonalSetup
		}
		var event map[string]json.RawMessage
		var kind string
		if json.Unmarshal(raw, &event) != nil || json.Unmarshal(event["type"], &kind) != nil {
			return errPersonalSetup
		}
		switch kind {
		case "session.created":
			continue
		case "session.updated":
			if expected.matches(event["session"]) && !setupExpiredAt(ctx, time.Now()) {
				return nil
			}
		}
		return errPersonalSetup
	}
	return errPersonalSetup
}

type savedProgramASRContextKey struct{}

func (s personalSetup) connect(ctx context.Context, _ object) (*websocket.Conn, error) {
	access, err := s.source.load(ctx, s.authPath)
	if err != nil {
		if errors.Is(err, errOpenAIAuthRequired) {
			return nil, errOpenAIAuthRequired
		}
		return nil, errPersonalSetup
	}
	credential, err := s.mint(ctx, access)
	if err != nil || setupExpiredAt(ctx, time.Now()) || !credential.eligible(s.now()) {
		return nil, errPersonalSetup
	}
	protocols := []string{"realtime", "openai-insecure-api-key." + credential.Value}
	conn, resp, err := websocket.Dial(ctx, personalRealtimeURL, &websocket.DialOptions{
		HTTPClient: providerUpgradeClient(ctx, s.client), Subprotocols: protocols, CompressionMode: websocket.CompressionDisabled,
	})
	if err != nil {
		return nil, errPersonalSetup
	}
	selected := resp.Header.Values("Sec-WebSocket-Protocol")
	expected := expectedPersonalSession()
	if ctx.Value(savedProgramASRContextKey{}) == true {
		expected.Include = []string{"item.input_audio_transcription.logprobs"}
	}
	if len(selected) != 1 || (selected[0] != protocols[0] && selected[0] != protocols[1]) ||
		configurePersonalSession(ctx, conn, expected) != nil {
		conn.CloseNow()
		return nil, errPersonalSetup
	}
	return conn, nil
}
