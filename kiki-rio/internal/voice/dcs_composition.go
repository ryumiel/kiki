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
)

// ServeDCSOpenAI composes the local Integration operation with the OpenAI
// transport. The unpaired route has no protected activity owner.
func ServeDCSOpenAI(ctx context.Context, ln net.Listener, authPath string, route *DCSRoute, credentialDiagnostics bool) error {
	if route == nil {
		return errors.New("missing DCS route")
	}
	return serveOpenAI(ctx, ln, authPath, func(setup personalSetup) serviceConfig {
		config := realtimeConfig(setup.connect, nil, false, false)
		config.mode, config.dcs = "dcs", route
		config.credentialDiagnostics = credentialDiagnostics
		return config
	})
}

// ServeDCSGrok composes the same Integration route with the Grok transport.
func ServeDCSGrok(ctx context.Context, ln net.Listener, key string, route *DCSRoute, credentialDiagnostics bool) error {
	if route == nil {
		return errGrokSetup
	}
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
