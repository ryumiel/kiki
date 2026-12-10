package externalmemory

import (
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestExternalMemoryCandidateKeepsEvictedObservation(t *testing.T) {
	root := t.TempDir()
	config := Config{
		Repository: filepath.Join(root, "fixture.git"), Branch: "main",
		Path: "preferences.md", StateFile: filepath.Join(root, "memory.db"),
	}
	initial := Observation{
		ID: "turn-1",
		Snapshot: Snapshot{Path: config.Path, Revision: strings.Repeat("a", 40), Detail: Brief,
			AcceptedAt: time.Date(2026, 1, 1, 0, 0, 0, 0, time.UTC)},
		ObservedAt: time.Date(2026, 1, 1, 0, 0, 1, 0, time.UTC),
	}
	if err := config.saveObservations([]Observation{initial}); err != nil {
		t.Fatal(err)
	}
	candidate := Candidate{ID: "retain-evidence", Base: initial.Revision, Source: initial.ID,
		Issue: "https://github.com/example/synthetic/issues/1", Detail: Detailed}
	if err := config.Submit(candidate); err != nil {
		t.Fatal(err)
	}

	recent := make([]Observation, recentTurnLimit)
	for i := range recent {
		recent[i] = initial
		recent[i].Revision = strings.Repeat("b", 40)
	}
	if err := config.saveObservations(recent); err != nil {
		t.Fatal(err)
	}
	observations, err := config.Observations()
	if err != nil || len(observations) != recentTurnLimit || observations[len(observations)-1].ID != "turn-2" {
		t.Fatalf("recent observation bounds: count %d, err %v", len(observations), err)
	}
	status, err := config.Status(candidate.ID)
	if err != nil || status.Candidate == nil || status.Candidate.ObservedTurn != initial {
		t.Fatalf("candidate after observation eviction = %+v, err %v", status.Candidate, err)
	}
}

func TestExternalMemoryStartupLoadsLatestDurableSnapshot(t *testing.T) {
	root := t.TempDir()
	config := Config{
		Repository: filepath.Join(root, "unavailable.git"), Branch: "main",
		Path: "preferences.md", StateFile: filepath.Join(root, "memory.db"),
	}
	previous := Snapshot{Path: config.Path, Revision: strings.Repeat("a", 40), Detail: Brief}
	if err := config.saveSnapshot("available", &previous); err != nil {
		t.Fatal(err)
	}
	replacement, err := New(config)
	if err != nil {
		t.Fatal(err)
	}
	newest := Snapshot{Path: config.Path, Revision: strings.Repeat("b", 40), Detail: Detailed}
	if err := config.saveSnapshot("available", &newest); err != nil {
		t.Fatal(err)
	}
	stop, err := replacement.Start(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer stop()
	if got := replacement.Snapshot(); got != newest {
		t.Fatalf("replacement served %+v instead of %+v", got, newest)
	}
}
