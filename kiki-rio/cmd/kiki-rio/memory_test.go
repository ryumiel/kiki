package main

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/externalmemory"
	"github.com/ryumiel/kiki/kiki-rio/internal/externalmemory/testfixture"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
)

func TestCommandExternalMemoryCandidateCustody(t *testing.T) {
	root := t.TempDir()
	cfg := externalmemory.Config{
		Repository: filepath.Join(root, "synthetic.git"),
		Branch:     "main",
		Path:       "preferences.md",
		StateFile:  filepath.Join(root, "memory.db"),
	}
	filename := filepath.Join(root, "memory.json")
	data, err := json.Marshal(cfg)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filename, data, 0600); err != nil {
		t.Fatal(err)
	}
	var output bytes.Buffer
	command := func(args ...string) error {
		t.Helper()
		return run(t.Context(), append([]string{"memory"}, args...), strings.NewReader(""),
			&output, io.Discard, func(key string) string {
				if key != memoryConfigSetting {
					t.Fatalf("memory command read unrelated setting %s", key)
				}
				return filename
			}, nil, nil, nil)
	}
	base := strings.Repeat("a", 40)
	runtime, err := externalmemory.New(cfg)
	if err != nil {
		t.Fatal(err)
	}
	stop, err := runtime.Start(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	runtime.Observe(externalmemory.Snapshot{Path: cfg.Path, Revision: base, Detail: externalmemory.Detailed})
	stop()
	if err := command("observations"); err != nil {
		t.Fatal(err)
	}
	var observations []externalmemory.Observation
	if err := json.NewDecoder(&output).Decode(&observations); err != nil || len(observations) != 1 {
		t.Fatalf("observations = %+v, err %v", observations, err)
	}
	output.Reset()
	const id = "fixture-candidate"
	if err := command("submit", "-id", id, "-base", base, "-source", observations[0].ID,
		"-issue", "https://github.com/example/synthetic/issues/1", "-detail", "brief"); err != nil {
		t.Fatal(err)
	}
	if err := command("status", id); err != nil {
		t.Fatal(err)
	}
	var status externalmemory.Status
	if err := json.NewDecoder(&output).Decode(&status); err != nil {
		t.Fatal(err)
	}
	if status.AutoPublish || status.Pending != 1 || status.Candidate == nil ||
		status.Candidate.ID != id || status.Candidate.State != "held_disabled" {
		t.Fatalf("memory status = %+v, candidate %+v", status, status.Candidate)
	}
	if err := command("retry", id); err == nil {
		t.Fatal("retry accepted a held candidate")
	}
}

func TestCommandForegroundOpenAIMemoryPolicy(t *testing.T) {
	fixture := testfixture.New(t)
	cfg := externalmemory.Config{
		Repository: fixture.Origin, Branch: "main", Path: testfixture.Path,
		StateFile: filepath.Join(t.TempDir(), "memory.db"),
	}
	filename := filepath.Join(t.TempDir(), "memory.json")
	data, err := json.Marshal(cfg)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filename, data, 0600); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 8*time.Second)
	defer cancel()
	err = runTest(ctx, []string{"-provider", "openai"}, io.Discard, io.Discard,
		func(key string) string {
			if key == memoryConfigSetting {
				return filename
			}
			return ""
		}, func(ctx context.Context, _ net.Listener, _ string) error {
			policy := interaction.PolicyFrom(ctx)
			if policy.Define == nil || policy.Capture == nil {
				t.Fatal("foreground OpenAI did not install the configured memory policy")
			}
			timer := time.NewTicker(20 * time.Millisecond)
			defer timer.Stop()
			for {
				preference := policy.Capture()
				if preference.Observe != nil {
					got := policy.Define(interaction.Turn{UseGeneralInstructions: true, Preference: preference}).Instructions
					if !strings.HasPrefix(got, kikiapp.PersonalInstructions) || !strings.Contains(got, "prefer a concise answer") {
						t.Fatalf("unexpected projected preference: %q", got)
					}
					preference.Observe()
					return nil
				}
				select {
				case <-ctx.Done():
					return ctx.Err()
				case <-timer.C:
				}
			}
		}, unreachableProvider)
	if err != nil {
		t.Fatal(err)
	}
	observations, err := cfg.Observations()
	if err != nil || len(observations) != 1 || observations[0].Revision != fixture.Head() ||
		observations[0].Path != testfixture.Path {
		t.Fatalf("launch observation = %+v, error = %v", observations, err)
	}
}
