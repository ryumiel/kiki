package voice

import (
	"fmt"
	"reflect"
	"strings"
	"testing"
)

func TestTrainingSceneMeasuredLifecycle(t *testing.T) {
	s := newTrainingScene()
	if s.context().Pending != trainingBrief {
		t.Fatal("brief must start pending")
	}
	id := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: 1}
	if err := s.begin(id, "begin", false); err != nil {
		t.Fatal(err)
	}
	d, err := s.direct(id, trainingDirection{Action: trainingBrief, Speaker: trainingInstructor}, false)
	if err != nil {
		t.Fatal(err)
	}
	if s.delivered(d, trainingDelivery{ID: id, Output: "wrong", Complete: true, Samples: 1}) {
		t.Fatal("wrong output advanced")
	}
	d, _ = s.bindOutput(d, "out")
	if !s.delivered(d, trainingDelivery{ID: id, Output: "out", Complete: true, Validated: true, Samples: 1, ExpectedSamples: 1}) {
		t.Fatal("measured brief rejected")
	}
	if s.context().Pending != "" {
		t.Fatal("brief remains pending")
	}
}

func TestTrainingSceneRejectsReplayedTurnAndUnmeasuredDelivery(t *testing.T) {
	s := newTrainingScene()
	id := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: 1}
	if err := s.begin(id, "begin", false); err != nil {
		t.Fatal(err)
	}
	r, err := s.direct(id, trainingDirection{Action: trainingBrief, Speaker: trainingInstructor}, false)
	if err != nil {
		t.Fatal(err)
	}
	r, _ = s.bindOutput(r, "out")
	if s.delivered(r, trainingDelivery{ID: id, Output: "out", Complete: true, Samples: 1}) {
		t.Fatal("unvalidated delivery advanced")
	}
	s.interrupt(id)
	if err := s.begin(id, "again", false); err == nil {
		t.Fatal("replayed turn admitted")
	}
}

func TestTrainingSceneCannotCompleteOnHelp(t *testing.T) {
	s := newTrainingScene()
	s.stage = trainingReadback
	s.pending = ""
	id := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: 1}
	if err := s.begin(id, "review", false); err != nil {
		t.Fatal(err)
	}
	if _, err := s.direct(id, trainingDirection{Action: trainingFinish, Speaker: trainingTower, Dialogue: "complete"}, false); err == nil {
		t.Fatal("help advanced")
	}
}

func TestTrainingSceneInterruptionAndAttemptIsolation(t *testing.T) {
	s := newTrainingScene()
	turn := func(n uint64) trainingTurnID { return trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: n} }
	deliver := func(id trainingTurnID, action trainingAction, speaker trainingSpeaker, text string) trainingReservation {
		t.Helper()
		d, e := s.direct(id, trainingDirection{Action: action, Speaker: speaker, Dialogue: text}, false)
		if e != nil {
			t.Fatal(e)
		}
		d, ok := s.bindOutput(d, fmt.Sprintf("out-%d", id.Turn))
		if !ok {
			t.Fatal("bind")
		}
		return d
	}
	complete := func(d trainingReservation) {
		t.Helper()
		if !s.delivered(d, trainingDelivery{ID: d.ID, Output: d.Output, Complete: true, Validated: true, Samples: 5, ExpectedSamples: 5}) {
			t.Fatal("delivery")
		}
	}
	a := turn(1)
	s.begin(a, "begin", false)
	brief := deliver(a, trainingBrief, trainingInstructor, "")
	s.interrupt(a)
	if s.delivered(brief, trainingDelivery{ID: a, Output: brief.Output, Complete: true, Validated: true, Samples: 5, ExpectedSamples: 5}) || s.pending != trainingBrief {
		t.Fatal("retired brief")
	}
	b := turn(2)
	s.begin(b, "repeat", false)
	complete(deliver(b, trainingBrief, trainingInstructor, ""))
	c := turn(3)
	s.begin(c, trainingLessonInitial, true)
	deliver(c, trainingClearance, trainingTower, trainingLessonClearance)
	s.interrupt(c)
	if s.pending != trainingClearance || s.stage != trainingInitial {
		t.Fatal("clearance lost")
	}
	d := turn(4)
	s.begin(d, "repeat", false)
	complete(deliver(d, trainingClearance, trainingTower, trainingLessonClearance))
	e := turn(5)
	s.begin(e, trainingLessonReadback, true)
	finish := deliver(e, trainingFinish, trainingTower, trainingLessonComplete)
	s.interrupt(e)
	if s.stage != trainingReadback || s.delivered(finish, trainingDelivery{ID: e, Output: finish.Output, Complete: true, Validated: true, Samples: 5, ExpectedSamples: 5}) {
		t.Fatal("interrupted completion")
	}
	f := turn(6)
	s.begin(f, "Gunfighter One One, runway three one right, cleared for takeoff, heading zero four zero, frequency three six zero point two", true)
	correction := deliver(f, trainingClarify, trainingTower, "Runway incorrect. Repeat the complete readback.")
	if s.delivered(finish, trainingDelivery{ID: e, Output: finish.Output, Complete: true, Validated: true, Samples: 5, ExpectedSamples: 5}) {
		t.Fatal("old confirmation drained during correction")
	}
	complete(correction)
	if s.stage != trainingReadback {
		t.Fatal("correction advanced the scene")
	}
	if s.assess(e, trainingAssessed, nil, false) {
		t.Fatal("stale assessment")
	}
	if !s.assess(f, trainingUnavailable, nil, false) {
		t.Fatal("unavailable assessment")
	}
	g := turn(7)
	s.begin(g, "review", false)
	if got := s.context().Attempt; got == nil || got.ID != f || !strings.Contains(got.Transcript, "three one right") || got.State != trainingUnavailable {
		t.Fatalf("lost attempt: %+v", got)
	}
	if _, err := s.direct(g, trainingDirection{Action: trainingFinish, Speaker: trainingTower, Dialogue: "done"}, false); err == nil {
		t.Fatal("review completed")
	}
	h := turn(8)
	s.begin(h, trainingLessonReadback, true)
	complete(deliver(h, trainingFinish, trainingTower, trainingLessonComplete))
	if s.stage != trainingComplete {
		t.Fatal("not complete")
	}
}

func TestTrainingSceneRejectsForeignIdentity(t *testing.T) {
	s := newTrainingScene()
	id := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: 1}
	if err := s.begin(id, "begin", false); err != nil {
		t.Fatal(err)
	}
	for name, foreign := range map[string]trainingTurnID{
		"operation": {Operation: "other", Peer: "peer", Epoch: 1, Turn: 2},
		"peer":      {Operation: "op", Peer: "other", Epoch: 1, Turn: 2},
		"epoch":     {Operation: "op", Peer: "peer", Epoch: 2, Turn: 2},
	} {
		t.Run(name, func(t *testing.T) {
			if err := s.begin(foreign, "begin", false); err == nil {
				t.Fatal("foreign identity admitted")
			}
		})
	}
}

func TestTrainingSceneAdvisoryIsPrivateAndDoesNotVetoDirector(t *testing.T) {
	s := newTrainingScene()
	s.pending = ""
	s.stage = trainingInitial
	id := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: 3}
	if err := s.begin(id, "Fallon Tower, Gunfighter 11, holding short runway 31L, ready to depart", true); err != nil {
		t.Fatal(err)
	}
	if !s.assess(id, trainingAssessed, []trainingAdvisory{{Item: "Readiness", Reference: "ready for departure", Matched: false}}, false) {
		t.Fatal("assessment")
	}
	c := s.context()
	c.Attempt.Advisory[0].Reference = "changed"
	if s.context().Attempt.Advisory[0].Reference == "changed" {
		t.Fatal("context aliases private evidence")
	}
	if _, err := s.direct(id, trainingDirection{Action: trainingClearance, Speaker: trainingTower, Dialogue: trainingLessonClearance}, false); err != nil {
		t.Fatal("advisory vetoed Director", err)
	}
}

func TestTrainingLessonFacts(t *testing.T) {
	want := map[string]string{"Callsign": "Gunfighter One One", "Runway": "31 Left", "Clearance": "Cleared for takeoff", "Heading": "040 degrees", "Frequency": "360.2"}
	for k, v := range want {
		if trainingLessonFacts()[k] != v {
			t.Errorf("%s = %q, want %q", k, trainingLessonFacts()[k], v)
		}
	}
}

func TestTrainingSceneEpochRolloverAndCapacity(t *testing.T) {
	s := newTrainingScene()
	old := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: 1}
	if err := s.begin(old, "begin", false); err != nil {
		t.Fatal(err)
	}
	if !s.advanceEpoch("op", "peer", 2) {
		t.Fatal("authorized epoch rejected")
	}
	next := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 2, Turn: 2}
	if err := s.begin(next, "begin", false); err != nil {
		t.Fatal(err)
	}
	if err := s.begin(trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: 3}, "late", false); err == nil {
		t.Fatal("old epoch admitted")
	}
	s.pending = ""
	if err := s.begin(trainingTurnID{Operation: "op", Peer: "peer", Epoch: 2, Turn: 4}, strings.Repeat("x", 1601), true); err != nil {
		t.Fatal(err)
	}
	if a := s.context().Attempt; !a.TranscriptOmitted || a.Transcript != "" || a.State != trainingUnavailable {
		t.Fatal("capacity omission not explicit")
	}
}

func TestTrainingSceneHelpRepeatsClearanceAndPreservesAttempt(t *testing.T) {
	s := newTrainingScene()
	s.stage = trainingReadback
	s.pending = ""
	s.clearanceIssued = true
	id := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: 1}
	if err := s.begin(id, "repeat clearance", false); err != nil {
		t.Fatal(err)
	}
	if _, err := s.direct(id, trainingDirection{Action: trainingClearance, Speaker: trainingTower, Dialogue: trainingLessonClearance}, false); err != nil {
		t.Fatal(err)
	}
}

func TestTrainingSceneRetiredAssessmentUnavailable(t *testing.T) {
	s := newTrainingScene()
	s.pending = ""
	id := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: 1}
	if err := s.begin(id, "attempt", true); err != nil {
		t.Fatal(err)
	}
	if !s.advanceEpoch("op", "peer", 2) {
		t.Fatal("epoch")
	}
	if s.assess(id, trainingAssessed, nil, false) {
		t.Fatal("retired assessment admitted")
	}
	if s.context().Attempt.State != trainingUnavailable {
		t.Fatal("retired evidence remains pending")
	}
}

func TestTrainingLessonAcceptancePolicy(t *testing.T) {
	for _, phrase := range []string{"Fallon Tower", "ready to depart", "cleared to take off", "one current transmission", "correction", "ROGER", "WILCO", "Good morning"} {
		if !strings.Contains(trainingLessonPolicy, phrase) {
			t.Errorf("policy missing %q", phrase)
		}
	}
}

func TestTrainingSceneInterruptRetiresAssessment(t *testing.T) {
	s := newTrainingScene()
	s.pending = ""
	id := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: 1}
	if err := s.begin(id, "attempt", true); err != nil {
		t.Fatal(err)
	}
	s.interrupt(id)
	if s.assess(id, trainingAssessed, nil, false) || s.context().Attempt.State != trainingUnavailable {
		t.Fatal("retired assessment remained live")
	}
}

func TestTrainingSceneDeliveredTurnCannotAuthorizeAnotherDirection(t *testing.T) {
	for _, tc := range []struct {
		name                string
		stage               trainingStage
		pending             trainingAction
		attempt             bool
		direction, conflict trainingDirection
	}{
		{"brief", trainingInitial, trainingBrief, false, trainingDirection{Action: trainingBrief, Speaker: trainingInstructor}, trainingDirection{Action: trainingCoach, Speaker: trainingInstructor}},
		{"clearance", trainingInitial, "", true, trainingDirection{Action: trainingClearance, Speaker: trainingTower, Dialogue: trainingLessonClearance}, trainingDirection{Action: trainingClarify, Speaker: trainingTower, Dialogue: "Say again"}},
		{"clarify", trainingReadback, "", true, trainingDirection{Action: trainingClarify, Speaker: trainingTower, Dialogue: "Say again"}, trainingDirection{Action: trainingFinish, Speaker: trainingTower, Dialogue: trainingLessonComplete}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			s := newTrainingScene()
			s.stage = tc.stage
			s.pending = tc.pending
			id := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: 1}
			if err := s.begin(id, "attempt", tc.attempt); err != nil {
				t.Fatal(err)
			}
			r, err := s.direct(id, tc.direction, false)
			if err != nil {
				t.Fatal(err)
			}
			r, ok := s.bindOutput(r, "out")
			if !ok {
				t.Fatal("bind")
			}
			if !s.delivered(r, trainingDelivery{ID: id, Output: "out", Complete: true, Validated: true, Samples: 5, ExpectedSamples: 5, Text: "heard"}) {
				t.Fatal("deliver")
			}
			if _, ok := s.bindOutput(r, "another-output"); ok {
				t.Fatal("retired output rebound")
			}
			if s.delivered(r, trainingDelivery{ID: id, Output: "out", Complete: true, Validated: true, Samples: 5, ExpectedSamples: 5, Text: "heard"}) {
				t.Fatal("duplicate delivery admitted")
			}
			before := s.context()
			for _, direction := range []trainingDirection{tc.direction, tc.conflict} {
				if _, err := s.direct(id, direction, false); err == nil {
					t.Fatalf("replayed direction %+v", direction)
				}
			}
			if !reflect.DeepEqual(before, s.context()) {
				t.Fatalf("replay mutated scene: before=%+v after=%+v", before, s.context())
			}
			if tc.attempt && !s.assess(id, trainingAssessed, nil, false) {
				t.Fatal("associated late private assessment rejected")
			}
		})
	}
}
