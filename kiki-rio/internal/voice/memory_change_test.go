package voice

import (
	"context"
	"encoding/json"
	"net"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
	"github.com/ryumiel/kiki/kiki-rio/internal/testgit"
)

const (
	addNote     = `{"action":"add","original":"","text":"Blue boat"}`
	correctNote = `{"action":"correct","original":"red bench","text":"blue bench"}`
	forgetNote  = `{"action":"forget","original":"red bench","text":""}`
)

// These integration tests own independent checkouts and origins. Cap
// concurrent Git workloads even on high-core hosts to avoid starving
// timeout-sensitive workers. Tests changing process state stay serial.
var gitTestSlots = make(chan struct{}, 5)

func parallelGitTest(t *testing.T) {
	t.Helper()
	t.Parallel()
	gitTestSlots <- struct{}{}
	t.Cleanup(func() { <-gitTestSlots })
}

func changeFixture(t *testing.T) (*memory.Registry, string) {
	t.Helper()
	p, origin := changeRepositories(t)
	return memoryFixture(t, p), origin
}

func freshChangeRepositories(t *testing.T) (*memory.Source, string) {
	t.Helper()
	p := freshPrimaryFixture(t)
	origin := t.TempDir()
	memoryGit(t, origin, "init", "--bare", "-b", "main")
	memoryGit(t, p.Root, "remote", "add", "origin", origin)
	memoryGit(t, p.Root, "push", "origin", "main")
	p.Permission = "read_write"
	return p, origin
}

var changeSeed testgit.Seed

func changeRepositories(t *testing.T) (*memory.Source, string) {
	t.Helper()
	return repositories(t, &changeSeed)
}

func repositories(t *testing.T, seed *testgit.Seed) (*memory.Source, string) {
	t.Helper()
	root, origin := seed.Repositories(t, func(t *testing.T) (string, string) {
		p, remote := freshChangeRepositories(t)
		return p.Root, remote
	})
	return &memory.Source{SourceRef: &sources.SourceRef{ID: "personal", Root: root, Kind: "primary", Branch: "main", Permission: "read_write"}}, origin
}

func admittedJob(t *testing.T, r *memory.Registry, id string) *memory.Job {
	t.Helper()
	j := r.Lookup("").ChangeJob("operation", id)
	if j == nil {
		t.Fatal("no job")
	}
	return j
}

// Recovery and transfer tests start from the single red-bench guide in
// freshPrimaryFixture. Only the initial search input is supplied. The patch
// still checks the base blob and mode before publishing.
func initialGuideJob(t *testing.T, r *memory.Registry, id string) *memory.Job {
	t.Helper()
	j := admittedJob(t, r, id)
	if j.Base() == "" {
		t.Fatal("missing initial commit")
	}
	j.Lookup().FixtureReader(guideInputs{j.Source(): {revision: j.Base(), body: initialGuide}})
	return j
}

// Only reuse the input before any transition, for the same registered
// Primary and the revision witnessed by the earlier search.
func priorGuideJob(t *testing.T, r *memory.Registry, id string, prior *memoryTurn, doc guideInput) *memory.Job {
	t.Helper()
	j := admittedJob(t, r, id)
	hit := prior.lookup.Hits()[0]
	if hit.Origin() != j.Source() || hit.Source != j.Source().ID || hit.Path != "guide.md" || hit.Generation != j.Source().Generation() || hit.Version != j.Base() {
		t.Fatal("initial citation belongs to another registration or commit")
	}
	ref, ok := prior.lookup.Pins()[j.Source()]
	if !ok || ref.Source() != j.Source() || !ref.Valid() || ref.Revision() != j.Base() ||
		ref.Generation() != j.Generation() || ref.Repository() != j.Repository() || !prior.scope.valid() {
		t.Fatal("initial recovery generation or repository changed")
	}
	doc.revision = j.Base()
	j.Lookup().FixtureReader(guideInputs{j.Source(): doc})
	return j
}

func requestSync(t *testing.T, r *memory.Registry, action, want string) {
	t.Helper()
	admittedJob(t, r, action)
	if got := syncMemory(t.Context(), r, `{"action":"`+action+`"}`)["status"]; got != want {
		t.Fatalf("%s got %s want %s", action, got, want)
	}
}

func (g *gitRequests) changeGuide(r *memory.Registry, id, action, base, next string) *memory.Job {
	t := g.t
	t.Helper()
	g.Expect(r.Sources[0].Root, 1, "commit\n", "cat-file", "-t", base)
	j := initialGuideJob(t, r, id)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	edited, args := editedGuide(), forgetNote
	e := memory.Edit{Action: action, Original: "red bench"}
	if action == "correct" {
		args, e.Text = correctNote, "blue bench"
		edited.text = "# Station\n\n## Lobby\nblue bench\n"
	}
	g.publication(j, e, guide, edited, next, edited.entry())
	if got := applyFixture(j, t.Context(), args); got != memory.Committed || j.Source().Baseline() != next {
		t.Fatal(got)
	}
	g.Check()
	return j
}

// General realtime tests keep a single five-second connection deadline
// across lookup, publication and transcript delivery. Run them serially
// so other Git integrations cannot consume that budget.
func TestExplicitMemoryRealtime(t *testing.T) {
	for _, tc := range []struct{ name, args, want string }{
		{"add", addNote, memory.Committed}, {"correct", correctNote, memory.Committed}, {"forget", forgetNote, memory.Committed},
	} {
		t.Run(tc.name, func(t *testing.T) { testChangeRealtime(t, tc.args, tc.want) })
	}
}

func TestBlockedMemoryEditClock(t *testing.T) {
	t.Run("General", func(t *testing.T) { runChangeRealtime(t, "forget", "checkout_blocked", false) })
	t.Run("DCS", func(t *testing.T) { runChangeRealtime(t, "forget", "checkout_blocked", true) })
}

func TestMemoryEditAfterLookup(t *testing.T) {
	for _, action := range []string{"correct", "forget"} {
		t.Run(action, func(t *testing.T) { testChangeRealtime(t, action, memory.Committed) })
	}
}

func TestMemoryEditPartialAtDelivery(t *testing.T) {
	t.Parallel()
	primary := stationFiles(t, "personal", "red bench")
	primary.Kind, primary.Permission = "primary", "read_write"
	r := decisionRegistry(t, primary, stationFiles(t, "other", "garden"))
	m, _ := guideLookup(t, r, "", "red bench", "garden")
	turn := memoryTurn{lookup: m, scope: &memoryScope{registry: r}, change: m.ChangeJob("op", "1"), intent: "forget"}
	turn.ctx = t.Context()
	result := m.Read(t.Context(), memoryQuery("memory_search", `{"query":"bench"}`))
	turn.trackEdit("memory_search", result)
	if turn.editMatch != 1 || m.NegativeCount() != 1 {
		t.Fatal(result)
	}
	otherRoot := r.Sources[1].Root
	if err := os.Rename(otherRoot, filepath.Join(t.TempDir(), "away")); err != nil {
		t.Fatal(err)
	}
	if !turn.verifyReply(t.Context(), result) || result["partial"] != true {
		t.Fatal(result)
	}
	read := m.Read(t.Context(), memoryQuery("memory_read", `{"match":1}`))
	turn.trackEdit("memory_read", read)
	if read["text"] != "red bench" || turn.editTarget != "" {
		t.Fatal("partial coverage must permit reading only", read)
	}
}

func TestMemoryEditRetiredPreamble(t *testing.T) {
	ctx, retire := context.WithCancel(t.Context())
	author := &baseAuthor{ctx: ctx, retire: retire, peer: &voiceAttachment{}}
	p := &voiceAttachment{attachment: &attachment{session: &conversation{}, send: func(object) error { return nil }}, epoch: &deliveryEpoch{}}
	g := &generation{origin: p, epoch: p.epoch, base: &baseDefinition{general: true, author: author}, stop: func() {}}
	s := &voiceService{current: p, generation: g, operation: &voiceOperation{ctx: t.Context()}, events: make(chan any, 1)}
	ref := maintenancePin(t)
	r := ref.Source().Registry()
	m := r.LookupAt("", memory.Snapshot{ref.Source(): ref})
	g.memory = &memoryTurn{scope: &memoryScope{registry: r}, lookup: m, change: m.ChangeJob("op", "1")}
	if g.memory.change == nil {
		t.Fatal("missing write grant before retirement")
	}
	g.tools.QueueMemory(&calls.Call{Name: "memory_change", Arguments: addNote})
	retire()
	s.resumeToolAfterAudio(p)
	s.workers.Wait()
	if s.generation != nil || g.tools.MemoryPending() || len(s.events) != 0 {
		t.Fatal("retired proposal dispatched")
	}
}

func TestMemoryEditIntentBoundary(t *testing.T) {
	src := &memory.Source{}
	h := src.FixtureHit(memory.Hit{Match: 1, Target: "current"})
	for _, tc := range []struct {
		name   string
		result object
	}{
		{"partial", object{"matches": []memory.Hit{h}, "partial": true}},
		{"ambiguous", object{"matches": []memory.Hit{h, h}}},
		{"other", object{"matches": []memory.Hit{(&memory.Source{}).FixtureHit(memory.Hit{Match: 1, Target: "other"})}}},
	} {
		turn := memoryTurn{lookup: &memory.Lookup{}, scope: &memoryScope{}, change: src.FixtureJob(), intent: "forget"}
		turn.trackEdit("memory_search", tc.result)
		if turn.intent != "" {
			t.Fatal(tc.name)
		}
	}
	turn := memoryTurn{lookup: &memory.Lookup{}, scope: &memoryScope{}, change: src.FixtureJob()}
	if turn.searchArgs(`{"query":"bench","intent":"lookup"}`) != `{"query":"bench"}` || turn.intent != "" {
		t.Fatal("ordinary lookup enabled a change")
	}
	turn.calls = 1
	turn.searchArgs(`{"query":"bench","intent":"forget"}`)
	if turn.intent != "" {
		t.Fatal("late intent")
	}
	turn.scope.rememberTargets([]memory.Hit{h})
	turn.intent, turn.editTarget = "forget", "current"
	for _, args := range []string{correctNote, addNote, forgetNote, `{"action":"forget","original":"red bench","target":"old","text":""}`, `{"action":"correct","original":"red bench","target":"current","text":"changed"}`} {
		if turn.bindEdit(args) {
			t.Fatal(args)
		}
	}
}

func TestExplicitMemorySyncRealtime(t *testing.T) {
	testChangeRealtime(t, `{"action":"sync"}`, "per_source")
	testChangeRealtime(t, `{"action":"push"}`, "pushed")
}

func testChangeRealtime(t *testing.T, args, want string) {
	t.Helper()
	runChangeRealtime(t, args, want, false)
}

func expectMemoryRequest(t *testing.T, c *serviceConfig, r *memory.Registry, requests *atomic.Int32, toolName, expected, want string) {
	t.Helper()
	c.memoryRequest = func(job *memory.Job, ctx context.Context, name, raw string) object {
		pin, ok := job.Lookup().Pins()[job.Source()]
		if requests.Add(1) != 1 || ctx.Err() != nil ||
			!ok || !pin.Valid() || job.Source() != r.Sources[0] || job.ID() == "" ||
			job.Base() != pin.Revision() || job.Repository() != pin.Repository() || job.Generation() != pin.Generation() ||
			name != toolName || raw != expected {
			t.Errorf("unexpected memory request %q %q", name, raw)
			return object{"status": memory.Held}
		}
		reply := object{"status": want}
		if want == "per_source" {
			if _, shared := ctx.Deadline(); shared {
				t.Error("sources still share the provider deadline")
			}
			reply["results"] = object{"slow": "sync_failed", "offline": "local_only"}
		}
		if expected == recordFeedback {
			reply["sync_status"] = "pushed"
			if want == memory.Held {
				reply["sync_status"] = "skipped"
			}
		}
		return reply
	}
}

func runChangeRealtime(t *testing.T, args, want string, dcs bool) {
	blockedEdit := want == "checkout_blocked"
	deviceTime := !dcs && (args == recordFeedback || blockedEdit)
	// For edits of a live citation, exercise lookup, delivery and publication
	// against exact command responses. ExplicitMemoryPrune checks the checkout.
	controlled := want == "per_source" || args == recordFeedback || args == addNote || args == correctNote || args == forgetNote || dcs && want == "pushed"
	var r *memory.Registry
	lookup := args == "correct" || args == "forget"
	var g *gitRequests
	base, nextOID := strings.Repeat("a", 40), strings.Repeat("b", 40)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	if controlled {
		r = maintenancePin(t).Source().Registry()
	} else if want == "pushed" {
		g = newGitRequests(t)
		r = g.primary(nextOID)
		g.Expect(r.Sources[0].Root, 2, "commit\n", "cat-file", "-t", nextOID)
		t.Cleanup(g.expectPush(r.Sources[0], "https://example.invalid/turn", nextOID, base))
	} else if lookup {
		g = newGitRequests(t)
		r = g.primary(base)
		root := r.Sources[0].Root
		g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
		g.search(root, base, true, guide)
		g.read(root, base, guide)
	} else {
		t.Fatal("unexpected realtime scenario")
	}
	toolName := "memory_change"
	if want == "pushed" || want == "per_source" {
		toolName = "memory_sync"
	}
	var requests atomic.Int32
	var armed, paused atomic.Int32
	expired := make(chan time.Time, 1)
	expected := args
	f := newRealtimeTransportFixture(t, func(ln net.Listener) net.Listener {
		if dcs || deviceTime {
			return &capabilityFixtureListener{Listener: ln}
		}
		return &sharedFixtureListener{Listener: ln}
	}, nil, func(c *serviceConfig) {
		c.fixtureMemory = r
		if controlled {
			expectMemoryRequest(t, c, r, &requests, toolName, expected, want)
			if want == "per_source" {
				c.deadline = func() (<-chan time.Time, func()) {
					n := armed.Add(1)
					if requests.Load() != 0 {
						return make(chan time.Time), func() { paused.Store(n) }
					}
					return expired, func() { paused.Store(n) }
				}
				request := c.memoryRequest
				c.memoryRequest = func(job *memory.Job, ctx context.Context, name, raw string) object {
					if paused.Load() != armed.Load() || armed.Load() == 0 {
						t.Error("provider timer still armed during sync")
					}
					// Exercise the stale delivery while a source is outstanding.
					expired <- time.Now()
					return request(job, ctx, name, raw)
				}
			}
		}
		if dcs {
			c.coreRelayGrant = func(e capabilityEnrollment) (coreRelayGrant, bool) {
				return coreRelayGrant{coreRef: fixtureCoreRef, name: "Fixture"}, e.device == ([16]byte{1})
			}
		}
	}, realtimeTestTransport{eventDriven: true})
	var p peer
	var snap object
	if dcs {
		p, snap = joinMemoryActivity(t, f.ln)
	} else if deviceTime {
		p, snap = capabilityPeer(t, f.ln)
		expectSharedFrame(p, "conversation_ready", snap, "0")
		p.read("capability_availability")
		if got := publishClock(p, 20, true); got["result"] != "ok" {
			t.Fatal(got)
		}
		p.read("capability_availability")
	} else {
		p, snap = joinShared(t, f.ln, object{"type": "hello", "request_id": 1, "version": 3})
		expectSharedFrame(p, "conversation_ready", snap, "0")
	}
	p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	p.reply(2)
	p.status(nil, false, false)
	p.send(object{"type": "start", "request_id": 3})
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	expectSharedEvent(p, "conversation_event", snap, "1", "state")
	f.watch(f.peers)
	pcm := testPCM(4, 1)
	sendTurn(p, op, 4, 1, pcm)
	f.commit(pcm)
	f.provider(f.committed("pilot-1"))
	response := f.wsCommand("response.create")["response"].(object)
	if lookup {
		checkSearchIntent(t, response, true)
	}
	offers := make(map[string]int)
	for _, tool := range response["tools"].([]any) {
		offers[tool.(object)["name"].(string)]++
	}
	if dcs && offers["memory_observe"] != 0 {
		t.Fatal(offers)
	}
	for _, name := range []string{toolName, "memory_sync"} {
		if offers[name] != 1 {
			t.Fatalf("initial response offered %s %d times, want exactly once", name, offers[name])
		}
	}
	mixed := deviceTime || dcs && (args == recordFeedback || args == addNote || blockedEdit)
	if blockedEdit {
		question := "What is the real-world time?"
		if dcs {
			question = "What is the mission time?"
		}
		f.provider(pilotFinal("pilot-1", question+" Forget the red bench."))
	} else if deviceTime {
		if offers[deviceClockCapability] != 1 {
			t.Fatal(offers)
		}
		f.provider(pilotFinal("pilot-1", "What is the real-world time? Record that units were missing and sync it."))
	} else if mixed {
		request := "What is the mission time? Record that units were missing and sync it."
		if args == addNote {
			request = "What is the mission time? Remember Blue boat."
		}
		f.provider(pilotFinal("pilot-1", request))
	} else if want == memory.Held {
		f.provider(pilotFinal("pilot-1", "What is two plus two? Record that units were missing and sync it."))
	}
	if lookup {
		for i, name := range []string{"memory_search", "memory_read"} {
			arg := `{"match":1}`
			if i == 0 {
				arg = `{"query":"bench","intent":"` + args + `"}`
			}
			f.provider(object{"type": "response.created", "response": object{"id": name, "metadata": response["metadata"]}})
			f.provider(object{"type": "response.done", "response": object{"id": name, "status": "completed", "output": []object{{"id": "item-" + name, "type": "function_call", "status": "completed", "call_id": "call-" + name, "name": name, "arguments": arg}}}})
			item := f.wsCommand("conversation.item.create")["item"].(object)
			response = f.wsCommand("response.create")["response"].(object)
			checkSearchIntent(t, response, false)
			edit := false
			for _, tool := range response["tools"].([]any) {
				n := tool.(object)["name"].(string)
				if n == "memory_change" {
					edit = true
				}
				if !memoryName(n) || n == "memory_observe" || n == "memory_sync" {
					t.Fatal(n)
				}
			}
			if edit != (i == 1) {
				t.Fatal(item, response)
			}
			if i == 1 {
				var read struct {
					Citation memory.Hit
					Text     string
				}
				if json.Unmarshal([]byte(item["output"].(string)), &read) != nil || read.Citation.Target == "" || read.Text != "red bench" {
					t.Fatal(item)
				}
				text := ""
				if args == "correct" {
					text = "blue bench"
				}
				e := memory.Edit{Action: args, Target: read.Citation.Target, Original: read.Text, Text: text}
				raw, _ := json.Marshal(e)
				g.Check()
				root := r.Sources[0].Root
				if blockedEdit {
					g.Tip(root, "main", base, 1)
					g.document(root, base, guide)
					g.Expect(root, 1, guide.entry(), "ls-tree", "-z", base, "--", guide.path)
					g.Expect(root, 1, "refs/heads/main\n", "symbolic-ref", "--quiet", "HEAD")
					g.Expect(root, 1, root+"\n", "rev-parse", "--show-toplevel")
					g.Expect(root, 1, " M guide.md\n", "status", "--porcelain=v1", "--untracked-files=normal", "--ignore-submodules=none")
				} else {
					g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
					job := r.Lookup("").ChangeJob(op.(string), "1")
					if job == nil {
						t.Fatal("missing turn pin")
					}
					edited := editedGuide()
					if args == "correct" {
						edited.text = "# Station\n\n## Lobby\nblue bench\n"
					}
					g.publication(job, e, guide, edited, nextOID, edited.entry())
				}
				args = string(raw)
			}
		}
	}
	if blockedEdit {
		memoryWrite(t, filepath.Join(r.Sources[0].Root, "guide.md"), "operator edit")
	}
	f.provider(object{"type": "response.created", "response": object{"id": "explicit", "metadata": response["metadata"]}})
	f.provider(object{"type": "response.done", "response": object{"id": "explicit", "status": "completed", "output": []object{{"id": "item", "type": "function_call", "status": "completed", "call_id": "call", "name": toolName, "arguments": args}}}})
	if lookup && !blockedEdit {
		p.reply(5)
		msg := expectSharedEvent(p, "conversation_event", snap, "2", "transcript")
		if status := p.read("status"); status["reason"] != "operation_ended" || status["operation_id"] != nil {
			t.Fatal(status)
		}
		if !strings.Contains(msg["text"].(string), want) || r.Sources[0].Baseline() != nextOID {
			t.Fatal(msg)
		}
		return
	}
	item := f.wsCommand("conversation.item.create")["item"].(object)
	if want == "per_source" {
		if armed.Load() <= paused.Load() {
			t.Fatal("no response deadline after sync")
		}
		var result struct{ Results map[string]string }
		if json.Unmarshal([]byte(item["output"].(string)), &result) != nil || result.Results["slow"] != "sync_failed" || result.Results["offline"] != "local_only" {
			t.Fatal(item)
		}
	}
	if !strings.Contains(item["output"].(string), want) {
		t.Fatal(item)
	}
	next := f.wsCommand("response.create")["response"].(object)
	if want == "per_source" && !strings.Contains(next["instructions"].(string), "Never claim a record was saved by sync") {
		t.Fatal("standalone sync must not imply a save")
	}
	if deviceTime {
		tools, _ := next["tools"].([]any)
		if len(tools) != 1 || tools[0].(object)["name"] != deviceClockCapability || next["tool_choice"] != "auto" {
			t.Fatal("expected only the device clock", tools)
		}
		p.reply(5)
		expectSharedEvent(p, "conversation_event", snap, "2", "transcript")
		f.provider(object{"type": "response.created", "response": object{"id": "device-clock", "metadata": next["metadata"]}})
		f.provider(clockTerminal("device-clock"))
		call := p.read("capability_invoke")
		if call["capability_id"] != deviceClockCapability || call["read_only"] != true {
			t.Fatal(call)
		}
		p.send(object{"type": capabilityResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"], "call_id": call["call_id"], "conversation_id": call["conversation_id"], "result": "executed", "output": object{"local_time": "2026-12-12T01:01:01Z"}})
		if event := expectSharedEvent(p, "conversation_event", snap, "3", "outcome"); event["record"].(object)["result"] != "executed" {
			t.Fatal(event)
		}
		read := f.wsCommand("conversation.item.create")["item"].(object)
		if !strings.Contains(read["output"].(string), "01:01:01") {
			t.Fatal(read)
		}
		next = f.wsCommand("response.create")["response"].(object)
	} else if mixed {
		tools, _ := next["tools"].([]any)
		if len(tools) != 1 || tools[0].(object)["name"] != "read_simulator_clock" || next["tool_choice"] != "auto" {
			t.Fatal("expected only the authorized clock read", tools)
		}
		p.reply(5)
		expectSharedEvent(p, "conversation_event", snap, "2", "transcript")
		f.provider(object{"type": "response.created", "response": object{"id": "first-clock", "metadata": next["metadata"]}})
		f.provider(dcsToolTerminal("clock", "read_simulator_clock", "{}"))
		call := p.read("core_relay_invoke")
		if call["capability_id"] != "fixture-clock" || call["read_only"] != true {
			t.Fatal(call)
		}
		clock := object{"status": "current", "data": object{
			"local_date": "2026-12-12", "local": "01:01:01",
			"zulu_date": "2026-12-12", "zulu": "01:01:01", "elapsed": 3661,
		}}
		p.send(object{"type": coreRelayResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"], "call_id": call["call_id"], "conversation_id": call["conversation_id"], "result": "executed", "output": object{"data": clock, "observation": object{"binding": memoryClockBinding(), "scopes": object{"test": "v1"}}}})
		read := f.wsCommand("conversation.item.create")["item"].(object)
		if !strings.Contains(read["output"].(string), "01:01:01") {
			t.Fatal(read)
		}
		next = f.wsCommand("response.create")["response"].(object)
		if event := expectSharedEvent(p, "conversation_event", snap, "3", "outcome"); event["record"].(object)["result"] != "executed" {
			t.Fatal(event)
		}
	}
	if tools, _ := next["tools"].([]any); len(tools) > 0 {
		t.Fatal("reopened tools", tools)
	}
	if want == memory.Held || mixed {
		if want == memory.Held && !strings.Contains(item["output"].(string), "skipped") {
			t.Fatal(item)
		}
		if !mixed {
			p.reply(5)
			expectSharedEvent(p, "conversation_event", snap, "2", "transcript")
		}
		f.provider(object{"type": "response.created", "response": object{"id": "answer", "metadata": next["metadata"]}})
		f.provider(responsePCM("answer", pcm))
		p.status(op, false, true)
		p.read("output_audio")
		f.provider(responsePartDone("answer"))
		terminal := responseTerminal("answer")
		answer := "Four. The note was not saved."
		seq := "3"
		if mixed {
			seq = "4"
			answer = "01:01:01. The note was not saved."
			if want == memory.Committed {
				answer = "01:01:01. Saved and synchronized."
				if args == addNote {
					answer = "01:01:01. Saved locally."
				}
			}
		}
		terminal["response"].(object)["output"].([]object)[0]["content"].([]object)[0]["transcript"] = answer
		f.provider(terminal)
		p.read("output_done")
		if event := expectSharedEvent(p, "conversation_event", snap, seq, "transcript"); event["text"] != answer {
			t.Fatal(event)
		}
		f.noCreate()
	}
	if args == recordFeedback && want == memory.Committed {
		var result object
		if json.Unmarshal([]byte(item["output"].(string)), &result) != nil || result["sync_status"] != "pushed" {
			t.Fatal(item)
		}
	}
	if controlled {
		if requests.Load() != 1 {
			t.Fatal("expected exactly one memory request")
		}
		return
	}
	if blockedEdit {
		body, err := os.ReadFile(filepath.Join(r.Sources[0].Root, "guide.md"))
		if err != nil || string(body) != "operator edit" || r.Sources[0].Baseline() != base {
			t.Fatal("overwrote operator edit", err)
		}
		return
	}
	if want != "pushed" || r.Sources[0].Baseline() != nextOID {
		t.Fatal("wrong synchronized revision")
	}
}

func TestExplicitMemoryConversationTarget(t *testing.T) {
	t.Parallel()
	for _, tc := range []struct{ name, args, want string }{
		{"correct", correctNote, "blue bench"},
		{"forget", forgetNote, ""},
		{"stale", correctNote, ""},
		{"revoked", forgetNote, ""},
	} {
		t.Run(tc.name, func(t *testing.T) {
			g := newGitRequests(t)
			base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
			r := g.primary(base)
			s := r.Sources[0]
			const original = "# Park\n## East\nred bench\n## West\nnear red bench today\n"
			broken := gitDocument{"broken.md", strings.Repeat("1", 40), "\xff"}
			guide := gitDocument{"guide.md", strings.Repeat("2", 40), initialGuide}
			park := gitDocument{"park.md", strings.Repeat("3", 40), original}
			g.search(s.Root, base, true, broken, guide, park)
			service := &voiceService{memory: r, operation: &voiceOperation{state: conversation{id: "operation"}}}
			service.config.mode = "general"
			prior := service.admitMemory(&inputLease{utterance: 1})
			result := prior.lookup.Read(t.Context(), memoryQuery("memory_search", `{"query":"red bench"}`))
			if !prior.scope.valid() || !prior.verifyReply(t.Context(), result) || result["partial"] != true {
				t.Fatal(result)
			}
			var target string
			for _, h := range result["matches"].([]memory.Hit) {
				if h.Section == "West" {
					target = h.Target
				}
			}
			if target == "" {
				t.Fatal("no verified West citation")
			}
			service.operation.generalMemory = prior.scope
			g.Expect(s.Root, 1, "commit\n", "cat-file", "-t", base)
			job := service.admitMemory(&inputLease{utterance: 2}).change
			if job == nil || job.Base() != base {
				t.Fatal("missing original revision")
			}
			g.Tip(s.Root, "main", base, 2)
			g.enumerate(s.Root, base, true, broken, guide, park)
			if applyFixture(job, t.Context(), tc.args) != memory.Clarify {
				t.Fatal("guessed from partial results")
			}
			withTarget := func(id string) string {
				return strings.TrimSuffix(tc.args, "}") + `,"target":"` + id + `"}`
			}
			if applyFixture(job, t.Context(), withTarget("park.md")) != memory.Clarify {
				t.Fatal("accepted a model path")
			}
			g.Check()
			switch tc.name {
			case "stale":
				g.Tip(s.Root, "main", next, 1)
			case "revoked":
				sourceCommand(t, r.Path(), true, "", "permission", s.ID, "read_only")
			default:
				updated := gitDocument{"park.md", strings.Repeat("4", 40), strings.Replace(original, "near red bench today", "near "+tc.want+" today", 1)}
				e := memory.Edit{Action: tc.name, Original: "red bench", Text: tc.want, Target: target}
				g.publication(job, e, park, updated, next, broken.entry()+guide.entry()+updated.entry())
			}
			got := applyFixture(job, t.Context(), withTarget(target))
			if tc.name == "stale" || tc.name == "revoked" {
				if got != memory.Held || s.Baseline() != base {
					t.Fatal(got)
				}
				return
			}
			if got != memory.Committed || prior.scope.valid() || s.Baseline() != next {
				t.Fatal(got)
			}
		})
	}
}

func TestExplicitMemoryRestoredRead(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	const guide = "# Station\n## Lobby\nred bench\nred bench\n"
	original := gitDocument{"guide.md", strings.Repeat("1", 40), guide}
	g.search(root, base, true, original)
	g.read(root, base, original)
	turn := primarySearch(t, r, "Lobby", 1)
	searchID := turn.lookup.Hits()[0].Target
	reply := turn.lookup.Read(t.Context(), memoryQuery("memory_read", `{"match":1,"first":4,"last":4}`))
	if !turn.verifyReply(t.Context(), reply) || reply["text"] != "red bench" {
		t.Fatal(reply)
	}
	h := reply["citation"].(memory.Hit)
	if h.Target == "" || h.Target == searchID {
		t.Error("narrowed read reused section identity")
	}
	service := &voiceService{memory: r, config: serviceConfig{mode: "general"}}
	service.shared.Open()
	g.search(root, base, true, original)
	g.Expect(root, 2, "commit\n", "cat-file", "-t", base)
	for i, scope := range []*memoryScope{primarySearch(t, r, "Station", 1).scope, turn.scope} {
		service.recordExchange(object{"type": "transcript", "speaker": "rio", "text": "Lobby seating", "final": true}, scope, uint64(i+1))
	}
	op := &voiceOperation{sharedID: service.shared.ID(), origin: &voiceAttachment{attachment: &attachment{shared: true}}, state: conversation{id: "replacement"}}
	history := service.workingHistory(op)
	if !strings.Contains(history.text, h.Target) || strings.Contains(history.text, "red bench") {
		t.Errorf("expected citation metadata only: %s", history.text)
	}
	op.generalMemory = history.scope
	service.operation = op
	job := service.admitMemory(&inputLease{utterance: 1}).change
	args := strings.TrimSuffix(correctNote, "}") + `,"target":"` + h.Target + `"}`
	updated := gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n## Lobby\nred bench\nblue bench\n"}
	g.publication(job, memory.Edit{Action: "correct", Original: "red bench", Text: "blue bench", Target: h.Target}, original, updated, next, updated.entry())
	if got := applyFixture(job, t.Context(), args); got != memory.Committed {
		t.Fatal(got)
	}
	g.Expect(root, 1, "commit\n", "cat-file", "-t", next)
	if history.scope.valid() || strings.Contains(service.workingHistory(op).text, h.Target) {
		t.Fatal("withdrawn citation survived")
	}
}

func TestExplicitMemorySyncArguments(t *testing.T) {
	// Invalid requests must be rejected before any checkout access.
	j := &memory.Registry{}
	for _, raw := range []string{`{"action":"merge"}`, `{"action":"push","force":true}`, `{"action":"pull","origin":"other"}`, `{"action":"push","action":"pull"}`} {
		if syncMemory(t.Context(), j, raw)["status"] != memory.Clarify {
			t.Fatal(raw)
		}
	}
}
