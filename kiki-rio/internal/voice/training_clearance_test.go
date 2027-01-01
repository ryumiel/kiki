package voice

import (
	"encoding/json"
	"strings"
	"testing"
)

// Script the replies. The assertions concern the provider's actual inputs,
// independent of how a live instructor phrases a correction.
func TestTrainingClearanceHistory(t *testing.T) {
	const readback = "Runway 31 Right, cleared for takeoff, heading 040, Departure 360.2, Gunfighter One One."
	const ready = "Fallon Tower, Gunfighter One One, holding short of Runway 31 Left, ready for takeoff."
	f := newLessonFixture(t)
	f.endFallonActivity()
	f.memory = memoryFixture(t, fallonSource(t))
	agent := &primaryScript{setupFixture: newSetupFixture(t, setupFixtureOptions{})}
	f.config.trainingSession = func(l *trainingMaterials) trainingSession {
		return l.newPrimary(agent.setup.openTrainingPrimary)
	}
	start := func() *trainingMaterials {
		t.Helper()
		l, err := f.startFallon(f.ctx)
		if err != nil || !f.beginFallonActivity() {
			t.Fatal("could not start exercise", err)
		}
		return l
	}
	turn := func(input, role, line string, first, priorRadio bool) {
		t.Helper()
		f.turn(input, nil)
		if first {
			agent.connect()
		}
		agent.message("user", input)
		request := agent.wsCommand("response.create")["response"].(object)
		instructions := request["instructions"].(string)
		if _, explicit := request["input"]; explicit || request["conversation"] != "none" ||
			strings.Contains(instructions, noRadioHistory) == priorRadio ||
			!strings.Contains(instructions, "before Tower has issued a clearance") {
			t.Fatal("wrong exercise context or missing lesson guidance")
		}
		resp := object{"id": "response", "metadata": request["metadata"]}
		agent.provider(object{"type": "response.created", "response": resp})
		args, _ := json.Marshal(lessonResult(role, line))
		agent.sendResult(resp, primaryCall("final_line", string(args)))
		f.event()
		f.audio()
		f.heard()
		agent.message("assistant", line)
	}
	defer f.endFallonActivity()
	first := start()
	turn(readback, "instructor", "The lesson uses 31 Left.", true, false)
	turn(ready, "tower", sampleClearance, false, false)
	turn(readback, "instructor", "Tower assigned 31 Left.", false, true)
	if agent.upgradeCount.Load() != 1 {
		t.Fatal("lost the issued clearance across roles")
	}
	f.endFallonActivity()
	next := start()
	if first.ctx.Err() == nil || first.snapshot.Revision != next.snapshot.Revision {
		t.Fatal("expected a retired exercise and the same lesson revision")
	}
	turn(readback, "instructor", "Check the lesson runway side.", true, false)
	if agent.upgradeCount.Load() != 2 {
		t.Fatal("expected a fresh provider conversation")
	}
}
