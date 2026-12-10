package main

import (
	"bytes"
	"encoding/json"
	"io"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/externalmemory"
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
