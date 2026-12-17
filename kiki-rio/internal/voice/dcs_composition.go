package voice

import (
	"context"
	"encoding/json"
	"errors"
	"net"
	"os"
	"path/filepath"
	"regexp"
	"runtime"
	"strings"

	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

func (s *voiceService) composeVoiceTurn(in *inputLease) *dcsTurn {
	op := s.operation
	if in.base != nil {
		ctx, cancel := context.WithCancel(op.ctx)
		speaker, epoch := in.origin, in.epoch
		return &dcsTurn{base: in.base, catalog: generalSpatialCatalog(in), ctx: ctx, cancelCtx: cancel, commonOnly: true,
			baseSpeakerActive: func() bool {
				return epoch != nil && !epoch.revoked.Load() && speaker.baseSpeakerActive()
			}}
	}
	if in.origin.shared && in.clientTurn == nil {
		if turn := s.publicationTurnForFlight(in.origin, in.sharedFlightStart); turn != nil {
			if in.activityRevision == turn.catalog.revision {
				turn.catalog.captureObservations(in.routing)
			}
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
