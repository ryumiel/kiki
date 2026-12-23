package voice

import (
	"bytes"
	"context"
	"encoding/json"
	"net"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"testing/synctest"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
)

func conflictingAgentConfig(t *testing.T, h *agentHarness) string {
	t.Helper()
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("XDG_CONFIG_HOME", home)
	// Simulate a user URL rewrite to another local repository.
	other := t.TempDir()
	memoryGit(t, other, "init", "--bare", "-b", "main")
	memoryGit(t, home, "config", "--file", filepath.Join(home, ".gitconfig"), "url."+other+".insteadOf", h.remote)
	memoryGit(t, home, "config", "--file", filepath.Join(home, ".gitconfig"), "core.hooksPath", filepath.ToSlash(home))
	if err := os.WriteFile(filepath.Join(home, "pre-receive"), []byte("#!/bin/sh\nexit 1\n"), 0700); err != nil {
		t.Fatal(err)
	}
	return other
}

func TestAgentGitIsolation(t *testing.T) {
	h := newAgent(t)
	other := conflictingAgentConfig(t, h)
	ctx := context.WithValue(t.Context(), memory.FixtureOriginKey{}, h.remote)
	r, err := loadMemory(ctx, os.Getenv("KIKI_RIO_MEMORY_SOURCES"))
	if err != nil {
		t.Fatal(err)
	}
	s := r.Sources[0]
	if dest, err := s.FixtureDestination(ctx); err != nil || dest != h.remote {
		t.Fatalf("fixture destination changed: %q %v", dest, err)
	}
	j := admittedJob(t, r, "isolated")
	if got := applyFixture(j, ctx, addNote); got != memory.Committed || memoryGit(t, h.remote, "rev-list", "--count", "main") != "1" {
		t.Fatal(got)
	}
	requestSync(t, r, "push", "pushed")
	if got := memoryGit(t, h.remote, "rev-parse", "main"); memoryGit(t, h.remote, "rev-list", "--count", "main") != "2" {
		t.Fatal(got)
	}
	memoryGit(t, s.Root, "remote", "set-url", "origin", other)
	if _, err := s.FixtureDestination(ctx); err == nil {
		t.Fatal("accepted a different origin")
	}
}

func TestAgentLifecycle(t *testing.T) {
	t.Setenv("RIO_AGENT_LIVE", "")
	// The offline harness reports these paths without accessing either repository.
	t.Setenv("KIKI_RIO_MEMORY_SOURCES", "")
	h := agentWithPaths(t, t.TempDir(), t.TempDir(), t.TempDir())
	input := strings.NewReader(`{"command":"start"}
{"command":"say","pcm":"AAAAAA=="}
{"command":"wait-idle"}
{"command":"new-conversation"}
{"command":"restart"}
{"command":"switch-provider","provider":"grok"}
{"command":"status"}
{"command":"say","pcm":"AA=="}
{"command":"stop"}
`)
	var output bytes.Buffer
	h.serve(input, &output)
	replies := json.NewDecoder(&output)
	var prev string
	for i, ok := range []bool{true, true, true, true, true, false, true, false, true} {
		var m object
		if err := replies.Decode(&m); err != nil || m["ok"] != ok {
			t.Fatalf("step %d: %v %v", i, m, err)
		}
		if i == 1 && m["samples"] != float64(maxFrame+1) {
			t.Fatal(m)
		}
		if i == 0 || i == 3 || i == 4 || i == 6 {
			id := m["conversation"].(string)
			if (id == prev) != (i == 6) || m["primary"] != h.primary || m["remote"] != h.remote {
				t.Fatal(m)
			}
			prev = id
		}
	}
	if h.agentSession != nil || h.turns != 1 {
		t.Fatal("unexpected session state")
	}
}

func TestAgentIdleAndBudget(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		h := &agentHarness{}
		h.budget.Store(1)
		s := &agentSession{changed: make(chan struct{}, 1)}
		s.state.Store(&agentState{Busy: true})
		cfg := h.configure(s, serviceConfig{respondsOnCommit: true})
		if !cfg.beforeProviderWrite(t.Context(), providerActionID{kind: providerCommit}) || cfg.beforeProviderWrite(t.Context(), providerActionID{kind: providerCreate}) {
			t.Fatal("provider budget")
		}
		done := make(chan error, 1)
		go func() { done <- s.idle(t.Context()) }()
		synctest.Wait()
		select {
		case <-done:
			t.Fatal("early idle")
		default:
		}
		cfg.observeVoiceStep(false, true, memory.Committed)
		if err := <-done; err != nil || !s.snapshot().SyncPending {
			t.Fatal(err)
		}
	})
}

func TestAgentGeneralMemory(t *testing.T) {
	g := newGitRequests(t)
	base, nextPin := strings.Repeat("a", 40), strings.Repeat("c", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	h := agentWithPaths(t, root, t.TempDir(), t.TempDir())
	g.Expect(root, 3, "commit\n", "cat-file", "-t", base)
	ref := memory.PrimaryReference(r.Snapshot(t.Context(), ""))
	s := &agentSession{frames: make(chan object, 64), changed: make(chan struct{}, 1)}
	s.state.Store(&agentState{Busy: true})
	release := make(chan struct{})
	f := newRealtimeTransportFixture(t, func(ln net.Listener) net.Listener { return &sharedFixtureListener{Listener: ln} }, nil, func(cfg *serviceConfig) {
		cfg.textModel = func(ctx context.Context, r textRequest) (object, error) {
			if strings.Contains(r.messages[0].Text, "red bench") {
				return fixtureProposal(ctx, r)
			}
			return retentionAnswer("retain"), nil
		}
		*cfg = h.configure(s, *cfg)
		cfg.fixtureMemory = r
		cfg.maintenanceCheckpoint = func(step string) {
			if step == "running" {
				select {
				case <-release:
				case <-t.Context().Done():
				}
			}
		}
	}, realtimeTestTransport{eventDriven: true})
	conn, err := net.Dial("tcp", f.ln.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	s.Conn = conn
	s.peer, err = dialVoicePeer(t.Context(), conn)
	if err != nil {
		t.Fatal(err)
	}
	go s.receive(t.Context())
	if err = s.connect(t.Context()); err != nil {
		t.Fatal(err)
	}
	f.watch(f.peers)
	pcm := testPCM(maxFrame*(providerQueueSize+1), 3)
	done := make(chan error, 1)
	go func() { done <- s.say(t.Context(), pcm, object{}) }()
	token := f.create(pcm)
	const quote = "My home is Seoul"
	f.provider(pilotFinal("pilot-1", quote))
	f.provider(responseCreated("observation", token))
	f.provider(responsePCM("observation", pcm[:maxFrame*2]))
	f.provider(responsePartDone("observation"))
	msg := assistantTerminalText("observation", "One moment.")
	resp := msg["response"].(object)
	resp["output"] = append(resp["output"].([]object), object{"id": "item", "type": "function_call", "status": "completed", "call_id": "call", "name": "memory_observe", "arguments": observationArgs("home", quote, "durable")})
	f.provider(msg)
	item := f.wsCommand("conversation.item.create")["item"].(object)
	if !strings.Contains(item["output"].(string), "queued") {
		t.Fatal(item)
	}
	next := f.wsCommand("response.create")["response"].(object)
	f.provider(object{"type": "response.created", "response": object{"id": "answer", "metadata": next["metadata"]}})
	f.provider(responsePCM("answer", pcm[:maxFrame*2]))
	f.provider(responsePartDone("answer"))
	f.provider(assistantTerminalText("answer", "Thanks."))
	if err := <-done; err != nil {
		t.Fatal(err)
	}
	if !s.snapshot().Busy {
		t.Fatal("premature idle")
	}
	g.Check()
	g.observationCommit(ref, observation{Topic: "home", Quote: quote, Status: "new"}, gitDocument{observationPath, strings.Repeat("2", 40), "- My home is Seoul\n"}, nextPin, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
	close(release)
	if err := s.idle(t.Context()); err != nil || s.snapshot().Maintenance != memory.Committed {
		t.Fatal(err, s.snapshot())
	}
	g.Check()
	if ref.Source().Baseline() != nextPin {
		t.Fatal("maintenance result did not advance the agent's primary")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if len(s.results) != 1 || s.results[0]["name"] != "memory_observe" || s.results[0]["status"] != "queued" {
		t.Fatal(s.results)
	}
	if len(s.transcripts) != 3 || s.transcripts[0]["text"] != quote || s.transcripts[1]["text"] != "One moment." || s.transcripts[2]["text"] != "Thanks." {
		t.Fatal(s.transcripts)
	}
}
