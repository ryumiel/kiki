package voice

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

type instructionReplay struct {
	source      chan *memory.Source
	observation chan worldmodel.Projection
}

func (r *instructionReplay) observe(relay *attachedCoreRelay) {
	r.observation <- relay.world.ReadClock(worldmodel.Key{Field: "mission.elapsed_s"}, time.Now(), nil)
}

func TestInstructionsWorldRecovery(t *testing.T) {
	if os.Getenv("KIKI_TEST_CORE_REPLAY_BINARY") == "" {
		t.Skip("set KIKI_TEST_CORE_REPLAY_BINARY to runtime tests")
	}
	instructionFixture(t, "dcs")
	raw, err := json.Marshal([]instructionRef{guideRef})
	if err != nil {
		t.Fatal(err)
	}
	t.Setenv("KIKI_DCS_INSTRUCTION_REFS", string(raw))
	replayWorld(t, worldFeature, &instructionReplay{source: make(chan *memory.Source, 1), observation: make(chan worldmodel.Projection, 1)})
}
func (r *instructionReplay) loaded(registry *memory.Registry) { r.source <- registry.Sources[0] }
func (r *instructionReplay) start(t *testing.T, p peer, initial, pub object) {
	if pub["activity_definition"].(object)["instruction_refs"] == nil {
		t.Fatal("Integration omitted required reference")
	}
	p.send(object{"type": activityRequest, "request_id": 31, "conversation_id": initial["conversation_id"], "activity": "dcs", "op": "start", "activity_revision": "0"})
	if reply := fixtureReadUntil(p, "activity_reply", nil); reply["result"] != "ok" {
		t.Fatal(reply)
	}
	s := <-r.source
	memoryWrite(t, filepath.Join(s.Root, "guide.md"), "successor-marker")
	memoryGit(t, s.Root, "commit", "-qam", "successor")
	if !s.FixtureAdopt(memoryGit(t, s.Root, "rev-parse", "HEAD")) {
		t.Fatal("baseline advance failed")
	}
}
func (r *instructionReplay) check(t *testing.T, p peer, f *realtimeFixture) {
	p.send(object{"type": "media_ready", "request_id": 32, "ready": true})
	fixtureReadUntil(p, "reply", nil)
	p.send(object{"type": "start", "request_id": 33})
	reply := fixtureReadUntil(p, "reply", nil)
	if reply["result"] != "ok" {
		t.Fatal(reply)
	}
	op := reply["operation_id"]
	f.watch(f.peers)
	p.send(object{"type": "utterance_start", "request_id": 34, "operation_id": op, "utterance_id": 1, "interruption": object{"kind": "none"}})
	if ack := fixtureReadUntil(p, "reply", nil); ack["result"] != "ok" {
		t.Fatal(ack)
	}
	pcm := testPCM(4, 1)
	sendInputFrame(p, op, 1, 0, pcm)
	endInput(p, op, 35, 1, 4)
	f.commit(pcm)
	f.provider(f.committed("after-recovery"))
	response := f.wsCommand("response.create")["response"].(object)
	got := awaitTestValue(t, f.ctx, r.observation)
	if !got.HasMeasurement || got.Measured != 3600.4 || got.Sample.AtMS != 200 {
		t.Fatal("selected relay did not recover", got)
	}
	text, _ := response["instructions"].(string)
	if strings.Count(text, "scope-marker") != 1 || strings.Contains(text, "successor-marker") {
		t.Fatal("Snapshot recovery replaced guidance", text)
	}
}
