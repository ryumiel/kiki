package voice

import (
	"context"
	"encoding/json"
	"errors"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"regexp"
	"runtime"
	"strings"
	"sync/atomic"

	"github.com/coder/websocket"
	"github.com/ryumiel/kiki/kiki-rio/internal/corewire"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

// PrepareStandaloneCore validates the manual Core endpoints before the CLI
// binds. The returned service composes the independently configured Core
// activity with the requested provider after the listener is announced.
func PrepareStandaloneCore(provider string, client ManualCoreTransport, turn func() corewire.Turn) func(context.Context, net.Listener, string, bool) error {
	route := &standaloneCoreRoute{client: client, turn: turn, gate: make(chan struct{}, 1)}
	if provider == "grok" {
		return func(ctx context.Context, ln net.Listener, credential string, diagnostics bool) error {
			return serveCoreGrok(ctx, ln, credential, route, diagnostics)
		}
	}
	return func(ctx context.Context, ln net.Listener, credential string, diagnostics bool) error {
		return serveOpenAI(ctx, ln, credential, func(setup personalSetup) serviceConfig {
			config := realtimeConfig(setup.connect, nil, false, false)
			config.mode, config.dcs = "dcs", route
			config.credentialDiagnostics = diagnostics
			return config
		})
	}
}

// ManualCoreTransport is composed only for the explicit loopback Core launch.
type ManualCoreTransport interface {
	ReadJSON(context.Context, string, map[string]any, int64, any) error
	OpenContextStream(context.Context) (*http.Response, error)
	Connect(context.Context, int64) (*websocket.Conn, error)
	VerifyProof([]byte, string) bool
}

type standaloneCoreRoute struct {
	client  ManualCoreTransport
	turn    func() corewire.Turn
	gate    chan struct{}
	readyAt atomic.Int64
}

func (r *standaloneCoreRoute) composeTurn(input coreTurnInput) *dcsTurn {
	return composeCoreTurn(r, input, r.turn())
}

func (s *voiceService) composeVoiceTurn(in *inputLease) *dcsTurn {
	op := s.operation
	if in.base != nil {
		ctx, cancel := context.WithCancel(op.ctx)
		return &dcsTurn{base: in.base, ctx: ctx, cancelCtx: cancel, commonOnly: true}
	}
	if in.origin.shared && in.clientTurn == nil {
		if turn := s.publicationTurnForFlight(in.origin, in.sharedFlightStart); turn != nil {
			turn.missionVersion = op.dcsMissionVersion
			turn.missionEpoch = op.dcsMissionEpoch
			return turn
		}
	} else if route := s.config.dcs; route != nil {
		attachment, _ := in.origin.conn.(*integrationDCSConn)
		var authority context.Context
		if in.origin.manualAuthenticated && op.origin == in.origin {
			authority = in.origin.manualAuthority
		}
		turn := route.composeTurn(coreTurnInput{
			operation: op.ctx, prompts: s.state.prompts, routing: in.routing,
			permit: op.dcsActions && in.origin.dcsActions, manualAuthority: authority, attachment: attachment,
			// Commit-driven turns settle unsupported proposals through the configured route.
			deferBinding: s.config.respondsOnCommit,
			baseline:     in.dcsStart, current: op.dcsCurrent, missionVersion: op.dcsMissionVersion, missionEpoch: op.dcsMissionEpoch,
			observe: func(current *coreContext) {
				s.post(op.ctx, dcsContextUpdate{operation: op, current: current})
			},
		})
		turn.integration = s.config.integration
		return turn
	}
	if in.clientTurn != nil || s.config.mode != "general" {
		return nil
	}
	if provider, ok := op.provider.(*realtimeProvider); ok && provider.grok {
		ctx, cancel := context.WithCancel(op.ctx)
		var instructions string
		if compose := s.config.turnPolicy.Compatibility; compose != nil {
			instructions = compose(interaction.CompatibilityTurn{Preferences: s.state.prompts})
		}
		return &dcsTurn{ctx: ctx, cancelCtx: cancel, commonOnly: true, commonInstructions: instructions, catalog: &publicationTurn{
			byName: make(map[string]*publishedTool), generalActivity: true,
		}, relayTools: []object{}}
	}
	return nil
}

func (r *standaloneCoreRoute) readJSON(ctx context.Context, path string, request object, limit int64, result any) error {
	return r.client.ReadJSON(ctx, path, request, limit, result)
}

func (r *standaloneCoreRoute) openContextStream(ctx context.Context) (*http.Response, error) {
	return r.client.OpenContextStream(ctx)
}

func (r *standaloneCoreRoute) connect(ctx context.Context, attachment *integrationDCSConn) (*websocket.Conn, error) {
	if attachment != nil {
		return nil, errors.New("manual Core route cannot use supervised authority")
	}
	return r.client.Connect(ctx, maxLine)
}

func (r *standaloneCoreRoute) coreReadyAt() *atomic.Int64             { return &r.readyAt }
func (r *standaloneCoreRoute) coreControlGate() chan struct{}         { return r.gate }
func (r *standaloneCoreRoute) manualProof() func([]byte, string) bool { return r.client.VerifyProof }

func serveCoreGrok(ctx context.Context, ln net.Listener, key string, route coreRoute, credentialDiagnostics bool) error {
	options, err := dcsGrokOptions(runtime.GOOS, os.Getenv)
	if err != nil {
		return err
	}
	return serveGrok(ctx, ln, key, options, func(setup grokSetup) serviceConfig {
		config := grokServiceConfig(setup.connect, nil)
		config.mode, config.dcs = "dcs", route
		config.credentialDiagnostics = credentialDiagnostics
		return config
	})
}

var grokModelIdentifier = regexp.MustCompile(`^[a-zA-Z0-9][a-zA-Z0-9._-]{0,127}$`)

// The configured Integration child receives KIKI_DATA_DIR from its launcher.
func dcsGrokOptions(platform string, lookup func(string) string) (grokOptions, error) {
	if (platform == "windows" || platform == "darwin") && lookup("KIKI_RIO_DCS_PROFILE_OPTIONS") == "1" {
		return readDCSGrokOptions(lookup("KIKI_DATA_DIR"))
	}
	return defaultGrokOptions(), nil
}

func readDCSGrokOptions(root string) (grokOptions, error) {
	options := defaultGrokOptions()
	if !filepath.IsAbs(root) {
		return options, nil
	}
	data, err := os.ReadFile(filepath.Join(root, "config", "settings.json"))
	var settings struct {
		XAI json.RawMessage `json:"xai"`
	}
	if err != nil || json.Unmarshal(data, &settings) != nil {
		return options, nil
	}
	var xai map[string]json.RawMessage
	if json.Unmarshal(settings.XAI, &xai) != nil {
		return options, nil
	}
	var model, voice string
	if json.Unmarshal(xai["model"], &model) == nil {
		model = strings.TrimSpace(model)
		if model != "" && model != "grok-2-realtime" {
			if !grokModelIdentifier.MatchString(model) {
				return grokOptions{}, errors.New("invalid xAI model identifier")
			}
			options.model = model
		}
	}
	if json.Unmarshal(xai["voice"], &voice) == nil && strings.TrimSpace(voice) != "" {
		options.voice = strings.TrimSpace(voice)
	}
	if value, present := xai["reasoning_effort"]; present {
		var reasoning *string
		if json.Unmarshal(value, &reasoning) != nil || (reasoning != nil && *reasoning != "high" && *reasoning != "none") {
			return grokOptions{}, errors.New("invalid xai.reasoning_effort: expected high or none")
		}
		if reasoning != nil {
			options.reasoning = *reasoning
		}
	}
	return options, nil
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
