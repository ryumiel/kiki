package voice

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"runtime"
	"strings"
	"unicode/utf8"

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
				turn.catalog.captureObservations(in)
			}
			turn.missionVersion = op.dcsMissionVersion
			turn.missionEpoch = op.dcsMissionEpoch
			return turn
		}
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
		return grokOptions{}, errors.New("Grok profile requires an absolute KIKI_DATA_DIR")
	}
	config := filepath.Join(root, "config")
	path := filepath.Join(config, "settings.json")
	info, err := os.Lstat(path)
	if errors.Is(err, os.ErrNotExist) {
		if _, err := os.Lstat(filepath.Join(config, "settings.legacy-recovery.json")); errors.Is(err, os.ErrNotExist) {
			return options, nil
		} else if err != nil {
			return grokOptions{}, fmt.Errorf("check settings recovery: %w", err)
		}
		return grokOptions{}, errors.New("settings.json missing: preserve the recovery file and repair settings")
	}
	if err != nil {
		return grokOptions{}, fmt.Errorf("check settings.json: %w", err)
	}
	if !info.Mode().IsRegular() {
		return grokOptions{}, errors.New("settings.json must be a regular file")
	}
	data, err := os.ReadFile(path)
	if err != nil {
		return grokOptions{}, fmt.Errorf("read settings.json: %w", err)
	}
	// Integration validates the complete document. Read only the version and
	// provider options here, failing closed if the file changed after preflight.
	var settings map[string]json.RawMessage
	if !utf8.Valid(data) || json.Unmarshal(data, &settings) != nil || settings == nil {
		return grokOptions{}, errors.New("invalid settings.json")
	}
	switch string(settings["version"]) {
	case "", "1", "2":
		return grokOptions{}, errors.New("support for v1, v2 and unversioned settings has ended; initialization of v3 settings is required")
	case "3":
	default:
		return grokOptions{}, errors.New("invalid settings.json version: expected v3")
	}
	raw, present := settings["xai"]
	if !present {
		return options, nil
	}
	var xai map[string]json.RawMessage
	if json.Unmarshal(raw, &xai) != nil || xai == nil {
		return grokOptions{}, errors.New("invalid settings.json xai options")
	}
	var model, voice string
	if value, present := xai["model"]; present && json.Unmarshal(value, &model) != nil {
		return grokOptions{}, errors.New("invalid xai.model")
	}
	model = strings.TrimSpace(model)
	if model != "" && model != "grok-2-realtime" {
		if !grokModelIdentifier.MatchString(model) {
			return grokOptions{}, errors.New("invalid xAI model identifier")
		}
		options.model = model
	}
	if value, present := xai["voice"]; present && json.Unmarshal(value, &voice) != nil {
		return grokOptions{}, errors.New("invalid xai.voice")
	}
	if strings.TrimSpace(voice) != "" {
		options.voice = strings.TrimSpace(voice)
	}
	if value, present := xai["reasoning_effort"]; present {
		var reasoning string
		if json.Unmarshal(value, &reasoning) != nil || (reasoning != "high" && reasoning != "none") {
			return grokOptions{}, errors.New("invalid xai.reasoning_effort: expected high or none")
		}
		options.reasoning = reasoning
	}
	return options, nil
}

func SupervisedRelayGrok(key string, diagnostics bool) (Provider, error) {
	options, err := dcsGrokOptions(runtime.GOOS, os.Getenv)
	if err != nil {
		return Provider{}, err
	}
	return grokProvider(key, options, func(setup grokSetup) serviceConfig {
		config := setup.serviceConfig(nil)
		config.credentialDiagnostics = diagnostics
		return config
	}), nil
}
