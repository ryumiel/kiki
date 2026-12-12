package voice

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

func TestSharedWireProfile(t *testing.T) {
	data, err := os.ReadFile(filepath.Join("..", "..", "..", "contracts", "rio-voice-v3.json"))
	if err != nil {
		t.Fatal(err)
	}
	var profile struct {
		GeneralFeature string `json:"general_settings_feature"`
		Version        int
		Audio          struct {
			MaxFrame int `json:"max_frame_samples"`
		}
		Limits struct {
			MaxLine      int `json:"max_line_bytes"`
			MaxUtterance int `json:"max_utterance_samples"`
			MaxPrompt    int `json:"max_prompt_field_bytes"`
		}
	}
	if err := json.Unmarshal(data, &profile); err != nil {
		t.Fatal(err)
	}
	if profile.GeneralFeature != generalFeature {
		t.Fatal(profile.GeneralFeature)
	}
	for _, field := range []struct {
		name      string
		got, want int
	}{
		{"version", wireVersion, profile.Version},
		{"max_frame_samples", maxFrame, profile.Audio.MaxFrame},
		{"max_line_bytes", maxLine, profile.Limits.MaxLine},
		{"max_utterance_samples", maxUtterance, profile.Limits.MaxUtterance},
		{"max_prompt_field_bytes", maxPromptBytes, profile.Limits.MaxPrompt},
	} {
		if field.got != field.want {
			t.Errorf("%s: Go uses %d, shared profile specifies %d", field.name, field.got, field.want)
		}
	}
}
