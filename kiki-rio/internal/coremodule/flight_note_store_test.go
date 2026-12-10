package coremodule

import (
	"errors"
	"os"
	"path/filepath"
	"testing"
)

func TestFlightNotesSurviveRestartAndStayInTheirProfileAndSortie(t *testing.T) {
	dir := t.TempDir()
	store := FlightNoteStore{Dir: dir}
	if notes, err := store.Previous("new-flight"); err != nil || len(notes) != 0 {
		t.Fatalf("empty profile: %v %v", notes, err)
	}
	if _, err := os.Stat(filepath.Join(dir, "flight-notes.db")); !errors.Is(err, os.ErrNotExist) {
		t.Fatal("read created note database")
	}
	record := NoteRecord{ID: "note", SortieID: "sortie-1", MissionID: "same-mission", Kind: "note", Text: "practice"}
	for i := 0; i < 2; i++ {
		if err := store.Save(record); err != nil {
			t.Fatal(err)
		}
	}
	restarted := FlightNoteStore{Dir: dir}
	if notes, err := restarted.Previous("sortie-2"); err != nil || len(notes) != 1 || notes[0].Text != "practice" {
		t.Fatalf("after restart: %v %v", notes, err)
	}
	record.Text = "conflict"
	if err := store.Save(record); err == nil {
		t.Fatal("conflicting write overwrote retained note")
	}
	record.SortieID = "sortie-2"
	if err := store.Save(record); err != nil {
		t.Fatal(err)
	}
	if notes, err := restarted.Previous("sortie-2"); err != nil || len(notes) != 1 || notes[0].Text != "practice" {
		t.Fatalf("wrong previous sortie: %v %v", notes, err)
	}
	if notes, err := restarted.Query("sortie-2"); err != nil || len(notes) != 1 || notes[0].Text != "conflict" {
		t.Fatalf("wrong current sortie: %v %v", notes, err)
	}
	other := FlightNoteStore{Dir: t.TempDir()}
	if notes, err := other.Query("sortie-1"); err != nil || len(notes) != 0 {
		t.Fatalf("profile leaked: %v %v", notes, err)
	}
}
