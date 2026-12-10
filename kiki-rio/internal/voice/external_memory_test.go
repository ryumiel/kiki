package voice

import (
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/externalmemory"
	"github.com/ryumiel/kiki/kiki-rio/internal/externalmemory/testfixture"

	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
	"github.com/ryumiel/kiki/kiki-rio/internal/riocomposition"
)

func TestExternalMemoryRefreshAppliesToNextGeneralTurn(t *testing.T) {
	fixture := testfixture.New(t)
	config := externalmemory.Config{
		Repository: fixture.Origin,
		Branch:     "main",
		Path:       testfixture.Path,
		StateFile:  filepath.Join(t.TempDir(), "memory.db"),
	}
	memory, err := externalmemory.New(config)
	if err != nil {
		t.Fatal(err)
	}
	stop, err := memory.Start(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(stop)
	waitRevision := func(want string) {
		t.Helper()
		ticker := time.NewTicker(20 * time.Millisecond)
		defer ticker.Stop()
		timeout := time.NewTimer(22 * time.Second)
		defer timeout.Stop()
		for memory.Snapshot().Revision != want {
			select {
			case <-ticker.C:
			case <-timeout.C:
				t.Fatalf("snapshot = %+v, want revision %s", memory.Snapshot(), want)
			}
		}
	}
	initial := fixture.Head()
	waitRevision(initial)

	f := newRealtimeTransportFixture(t, nil, nil, func(config *serviceConfig) {
		config.turnPolicy = riocomposition.MemoryPolicy(memory)
	}, realtimeTestTransport{timeout: 32 * time.Second})
	p := realPeer(t, f.ln)
	if err := p.c.SetDeadline(time.Now().Add(30 * time.Second)); err != nil {
		t.Fatal(err)
	}
	op := beginOperation(p)
	f.watch(f.peers)
	requestTurn(p, op, 4, 1, false)
	revised := fixture.Edit("# Reply preferences\n\nReply detail: detailed\n\nDo not transmit this line.\n")
	waitRevision(revised)
	f.wsBarrier()
	heartbeat(p) // A speculative output event would arrive before this reply.
	select {
	case command := <-f.commands:
		t.Fatalf("refresh wrote a provider command: %v", command)
	default:
	}

	finish := func(item, want string, request int, pcm []byte) {
		t.Helper()
		f.commit(pcm)
		f.provider(f.committed(item))
		p.reply(request)
		response := f.wsCommand("response.create")["response"].(object)
		instructions, _ := response["instructions"].(string)
		if !strings.Contains(instructions, want) || !strings.Contains(instructions, kikiapp.PersonalInstructions) ||
			strings.Contains(instructions, revised) || strings.Contains(instructions, "Do not transmit") {
			t.Fatalf("unexpected instructions for %s: %q", item, instructions)
		}
		finishEmptyResponse(f, p, op, "response-"+item, response["metadata"].(object)["turn"].(string))
	}

	pcm := testPCM(480, 3)
	sendInputFrame(p, op, 1, 0, pcm)
	endInput(p, op, 5, 1, len(pcm)/2)
	finish("old-revision", "prefer a concise answer", 5, pcm)
	sendTurn(p, op, 6, 2, pcm)
	finish("new-revision", "Prefer a detailed explanation", 7, pcm)
	stop()
	observations, err := config.Observations()
	if err != nil || len(observations) != 2 || observations[0].Revision != revised ||
		observations[1].Revision != initial || observations[1].Path != testfixture.Path {
		t.Fatalf("turn provenance = %+v, err %v", observations, err)
	}
	candidate := externalmemory.Candidate{
		ID: "old-turn-correction", Base: revised, Source: observations[1].ID,
		Detail: externalmemory.Detailed, Issue: "https://github.com/example/synthetic/issues/1",
	}
	if err := config.Submit(candidate); err == nil {
		t.Fatal("candidate accepted a revision its input turn never observed")
	}
	candidate.Base = initial
	if err := config.Submit(candidate); err != nil {
		t.Fatal(err)
	}
	if status, err := config.Status(candidate.ID); err != nil || status.Candidate.State != "held_disabled" ||
		status.Candidate.Base != initial {
		t.Fatalf("candidate provenance = %+v, err %v", status.Candidate, err)
	}
	config.Publisher = &externalmemory.Publisher{Name: testfixture.WorkerName, Email: testfixture.WorkerEmail}
	publisher, err := externalmemory.New(config)
	if err != nil {
		t.Fatal(err)
	}
	stopPublisher, err := publisher.Start(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer stopPublisher()
	timeout := time.NewTimer(5 * time.Second)
	defer timeout.Stop()
	poll := time.NewTicker(20 * time.Millisecond)
	defer poll.Stop()
	for {
		status, err := config.Status(candidate.ID)
		if err != nil {
			t.Fatal(err)
		}
		if status.Candidate.State == "held_stale" && status.Candidate.Revision == revised {
			break
		}
		select {
		case <-poll.C:
		case <-timeout.C:
			t.Fatalf("candidate from earlier turn = %+v", status.Candidate)
		}
	}
	if fixture.Head() != revised {
		t.Fatal("earlier turn's candidate displaced the human edit")
	}
	t.Logf("admitted turn %s used %s; following turn %s used %s",
		observations[1].ID, initial, observations[0].ID, revised)
}
