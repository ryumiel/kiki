package voice

import (
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/externalmemory"
	"github.com/ryumiel/kiki/kiki-rio/internal/externalmemory/testfixture"
)

func TestExternalMemoryRefreshAppliesToNextGeneralTurn(t *testing.T) {
	fixture := testfixture.New(t)
	memory, err := externalmemory.New(externalmemory.Config{
		Repository: fixture.Origin,
		Branch:     "main",
		Path:       testfixture.Path,
		StateFile:  filepath.Join(t.TempDir(), "memory.db"),
	})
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
		config.memory = memory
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
		if !strings.Contains(instructions, want) || !strings.Contains(instructions, personalInstructions) ||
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
	finish("new-revision", "prefer a detailed explanation", 7, pcm)
	t.Logf("admitted turn used %s; following turn used %s", initial, revised)
}
