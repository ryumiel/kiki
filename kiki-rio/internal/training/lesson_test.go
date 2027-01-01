package training

import "testing"

func TestExerciseAdmission(t *testing.T) {
	var e Exercise
	if e.Admit(0, "start") || e.Admit(2, "  ") || !e.Admit(2, "repeat") || e.Admit(2, "again") || e.Admit(1, "late") || !e.Admit(3, "repeat") {
		t.Fatal("expected exactly one admission per fresh finalized turn")
	}
	var next Exercise
	if !next.Admit(2, "start") {
		t.Fatal("admission leaked across exercises")
	}
}
