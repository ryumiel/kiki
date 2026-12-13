package voice

import (
	"context"
	"encoding/json"
	"net"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

const (
	addNote     = `{"action":"add","original":"","text":"Blue boat"}`
	correctNote = `{"action":"correct","original":"red bench","text":"blue bench"}`
	forgetNote  = `{"action":"forget","original":"red bench","text":""}`
)

func changeFixture(t *testing.T) (*memoryRegistry, string) {
	t.Helper()
	p, origin := changeRepositories(t)
	return memoryFixture(t, p), origin
}

func changeRepositories(t *testing.T) (*memorySource, string) {
	t.Helper()
	p := primaryFixture(t)
	p.Permission = "read_write"
	origin := t.TempDir()
	memoryGit(t, origin, "init", "--bare", "-b", "main")
	memoryGit(t, p.Root, "remote", "add", "origin", origin)
	memoryGit(t, p.Root, "push", "origin", "main")
	return p, origin
}

func admittedJob(t *testing.T, r *memoryRegistry, id string) *memoryJob {
	t.Helper()
	j := r.lookup("").changeJob("operation", id)
	if j == nil {
		t.Fatal("no job")
	}
	return j
}

func TestExplicitMemorySyncedTurn(t *testing.T) {
	r, remote := changeFixture(t)
	s := r.Sources[0]
	ctx := t.Context()
	prior := primaryReference(r.snapshot(ctx, "", false))
	if got := admittedJob(t, r, "correct").apply(ctx, correctNote); got != "published_pending_local_sync" {
		t.Fatal(got)
	}
	before := primaryReference(r.snapshot(ctx, "", false))
	if prior.valid() || !before.valid() || s.unblocked() {
		t.Fatal("withdrawal must remain active before sync")
	}
	memoryGit(t, s.Root, "pull", "--ff-only", "origin", "main")
	// Reuse the running service's registry. Admission takes a fresh snapshot.
	next := admittedJob(t, r, "forget")
	if before.valid() || !s.unblocked() {
		t.Fatal("stale scope or hold after sync")
	}
	if got := next.apply(ctx, strings.ReplaceAll(forgetNote, "red bench", "blue bench")); got != "published_pending_local_sync" {
		t.Fatalf("forget after sync: %s", got)
	}
	if before.valid() {
		t.Fatal("old scope revived")
	}
	memoryGit(t, s.Root, "pull", "--ff-only", "origin", "main")
	primarySearch(t, r, "bench", 0)
	if !s.unblocked() || memoryGit(t, remote, "rev-list", "--count", "main") != "3" || strings.Contains(memoryGit(t, remote, "show", "main:guide.md"), "bench") {
		t.Fatal("forget not reconciled")
	}
}

func TestExplicitMemoryUnrelatedTurn(t *testing.T) {
	r, remote := changeFixture(t)
	s := r.Sources[0]
	if got := admittedJob(t, r, "correct").apply(t.Context(), correctNote); got != "published_pending_local_sync" {
		t.Fatal(got)
	}
	// Identical file bytes on a different history do not prove sync.
	memoryWrite(t, filepath.Join(s.Root, "guide.md"), memoryGit(t, remote, "show", "main:guide.md")+"\n")
	memoryGit(t, s.Root, "commit", "-am", "Independent edit")
	r.snapshot(t.Context(), "", false)
	if s.unblocked() {
		t.Fatal("cleared withdrawal on a divergent branch")
	}
}

func TestExplicitMemoryEdit(t *testing.T) {
	for _, tc := range []struct{ name, args, want string }{
		{"add", addNote, "Blue boat"},
		{"correct", correctNote, "## Lobby\nblue bench"},
		{"forget", forgetNote, "## Lobby"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			r, remote := changeFixture(t)
			j := admittedJob(t, r, "1")
			got := j.apply(t.Context(), tc.args)
			path := "guide.md"
			if tc.name == "add" {
				path = "memories/" + j.id + ".md"
				if got != changePublished {
					t.Fatal(got)
				}
			} else if got != "published_pending_local_sync" || j.source.unblocked() {
				t.Fatalf("%s missing suppression", got)
			}
			if s := memoryGit(t, remote, "show", "main:"+path); !strings.Contains(s, tc.want) || strings.Contains(s, "red bench") {
				t.Fatal(s)
			}
			if memoryGit(t, remote, "rev-parse", "main^") != j.base || memoryGit(t, j.source.Root, "status", "--porcelain") != "" {
				t.Fatal("overwrote history or working tree")
			}
			if got := j.apply(t.Context(), strings.NewReplacer("bench", "chair", "boat", "cat").Replace(tc.args)); got != changeHeld {
				t.Fatal(got)
			}
		})
	}
}

func TestExplicitMemoryGuards(t *testing.T) {
	r, remote := changeFixture(t)
	j := admittedJob(t, r, "1")
	s := j.source
	if got := j.apply(t.Context(), strings.Replace(correctNote, "red bench", "zebra", 1)); got != changeClarify {
		t.Fatal(got)
	}
	memoryGit(t, s.Root, "commit", "--allow-empty", "-m", "external")
	if got := j.apply(t.Context(), correctNote); got != changeHeld {
		t.Fatal(got)
	}
	j = admittedJob(t, r, "2")
	if err := s.advanceRecoveryGeneration(); err != nil {
		t.Fatal(err)
	}
	if got := j.apply(t.Context(), addNote); got != changeHeld {
		t.Fatal(got)
	}
	j = admittedJob(t, r, "3")
	if err := os.Rename(r.config, filepath.Join(filepath.Dir(r.config), "old")); err != nil {
		t.Fatal(err)
	}
	if got := j.apply(t.Context(), forgetNote); got != changeHeld {
		t.Fatal(got)
	}
	if memoryGit(t, remote, "rev-list", "--count", "main") != "1" {
		t.Fatal("unexpected publication")
	}
	secondary := memoryStation(t, "secondary", "blue")
	if memoryFixture(t, secondary).lookup("").changeJob("operation", "1") != nil {
		t.Fatal("secondary offered write")
	}
}

// A remote accepted the original object, but Rio did not durably record the
// response. A second writer has already advanced the branch at restart.
func TestExplicitMemoryLostReply(t *testing.T) {
	r, remote := changeFixture(t)
	j := admittedJob(t, r, "1")
	if got := j.apply(t.Context(), correctNote); got != "published_pending_local_sync" {
		t.Fatal(got)
	}
	s := j.source
	db, err := s.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	c, err := readCandidate(db, j.id)
	if err != nil || !c.Published || !c.Attempted {
		t.Fatal(err, c)
	}
	c.Published = false
	if err = c.save(db); err != nil {
		t.Fatal(err)
	}
	db.Close()
	memoryGit(t, s.Root, "pull", "--ff-only", "origin", "main")
	r.snapshot(t.Context(), "", false)
	if s.unblocked() {
		t.Fatal("turn preparation accepted an unconfirmed publication")
	}
	memoryGit(t, s.Root, "commit", "--allow-empty", "-m", "another writer")
	memoryGit(t, s.Root, "push", "origin", "main")
	r2, err := loadMemory(t.Context(), r.config)
	if err != nil {
		t.Fatal(err)
	}
	s = r2.Sources[0]
	if !s.unblocked() {
		t.Fatal("hold after confirmed sync")
	}
	db, err = s.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	receipt, err := readCandidate(db, j.id)
	if err != nil || !receipt.Published || receipt.Commit != c.Commit || memoryGit(t, remote, "rev-parse", "main^") != c.Commit {
		t.Fatal("missing original receipt", receipt)
	}
}

func TestExplicitMemoryFirstCreation(t *testing.T) {
	remote := t.TempDir()
	memoryGit(t, remote, "init", "--bare", "-b", "main")
	var jobs []*memoryJob
	for _, id := range []string{"a", "b"} {
		p := &memorySource{ID: id, Kind: "primary", Permission: "read_write", Branch: "main", Root: t.TempDir()}
		memoryGit(t, p.Root, "init", "-b", "main")
		memoryGit(t, p.Root, "remote", "add", "origin", remote)
		jobs = append(jobs, admittedJob(t, memoryFixture(t, p), id))
	}
	start := make(chan struct{})
	done := make(chan string, 2)
	for _, j := range jobs {
		go func() { <-start; done <- j.apply(t.Context(), addNote) }()
	}
	close(start)
	a, b := <-done, <-done
	if !(a == changeHeld && b == changePublished || a == changePublished && b == changeHeld) || memoryGit(t, remote, "rev-list", "--count", "main") != "1" {
		t.Fatal(a, b)
	}
}

func TestExplicitMemoryRealtime(t *testing.T) {
	for _, tc := range []struct{ name, args, want string }{
		{"add", addNote, changePublished}, {"correct", correctNote, "published_pending_local_sync"}, {"forget", forgetNote, "published_pending_local_sync"},
	} {
		t.Run(tc.name, func(t *testing.T) { testChangeRealtime(t, tc.args, tc.want) })
	}
}

func TestMemoryEditAfterLookup(t *testing.T) {
	for _, action := range []string{"correct", "forget"} {
		t.Run(action, func(t *testing.T) { testChangeRealtime(t, action, "published_pending_local_sync") })
	}
}

func TestMemoryEditPartialAtDelivery(t *testing.T) {
	r, _ := changeFixture(t)
	other := memoryStation(t, "other", "garden")
	other.Kind = "git"
	memoryGit(t, other.Root, "init", "-q", "-b", "main")
	memoryGit(t, other.Root, "add", "guide.md")
	memoryGit(t, other.Root, "commit", "-qm", "unrelated")
	r = memoryFixture(t, r.Sources[0], other)
	m := r.lookup("")
	turn := memoryTurn{lookup: m, scope: &memoryScope{registry: r}, change: m.changeJob("op", "1"), intent: "forget"}
	m.scope = turn.scope
	result := m.call(t.Context(), "memory_search", `{"query":"bench"}`)
	turn.trackEdit("memory_search", result)
	if turn.editMatch != 1 || len(m.negative) != 1 {
		t.Fatal(result)
	}
	otherRoot := r.Sources[1].Root
	if err := os.Rename(otherRoot, filepath.Join(t.TempDir(), "away")); err != nil {
		t.Fatal(err)
	}
	if !m.verifyReply(t.Context(), result) || result["partial"] != true {
		t.Fatal(result)
	}
	read := m.call(t.Context(), "memory_read", `{"match":1}`)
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
	r, remote := changeFixture(t)
	m := r.lookup("")
	g.memory = &memoryTurn{scope: &memoryScope{registry: r}, lookup: m, change: m.changeJob("op", "1")}
	g.tools.memoryAfterAudio = &dcsToolCall{Name: "memory_change", Arguments: addNote}
	retire()
	s.resumeToolAfterAudio(p)
	s.workers.Wait()
	if s.generation != nil || g.memory.pending || memoryGit(t, remote, "rev-list", "--count", "main") != "1" {
		t.Fatal("retired proposal dispatched")
	}
}

func TestMemoryEditIntentBoundary(t *testing.T) {
	src := &memorySource{}
	h := memoryHit{Match: 1, Target: "current", source: src}
	for _, tc := range []struct {
		name   string
		result object
	}{
		{"partial", object{"matches": []memoryHit{h}, "partial": true}},
		{"ambiguous", object{"matches": []memoryHit{h, h}}},
		{"other", object{"matches": []memoryHit{{Match: 1, Target: "other", source: &memorySource{}}}}},
	} {
		turn := memoryTurn{lookup: &memoryLookup{}, scope: &memoryScope{}, change: &memoryJob{source: src}, intent: "forget"}
		turn.trackEdit("memory_search", tc.result)
		if turn.intent != "" {
			t.Fatal(tc.name)
		}
	}
	turn := memoryTurn{lookup: &memoryLookup{}, scope: &memoryScope{}, change: &memoryJob{source: src}}
	if turn.searchArgs(`{"query":"bench","intent":"lookup"}`) != `{"query":"bench"}` || turn.intent != "" {
		t.Fatal("ordinary lookup enabled a change")
	}
	turn.calls = 1
	turn.searchArgs(`{"query":"bench","intent":"forget"}`)
	if turn.intent != "" {
		t.Fatal("late intent")
	}
	turn.scope.rememberTargets([]memoryHit{h})
	turn.intent, turn.editTarget = "forget", "current"
	for _, args := range []string{correctNote, addNote, forgetNote, `{"action":"forget","original":"red bench","target":"old","text":""}`, `{"action":"correct","original":"red bench","target":"current","text":"changed"}`} {
		if turn.bindEdit(args) {
			t.Fatal(args)
		}
	}
}

func testChangeRealtime(t *testing.T, args, want string) {
	r, remote := changeFixture(t)
	t.Setenv("KIKI_RIO_MEMORY_SOURCES", r.config)
	// Git subprocess completion drives the provider reply. The fixture's
	// manual deadline channel stays under test control throughout the turn.
	f := newRealtimeTransportFixture(t, func(ln net.Listener) net.Listener { return &sharedFixtureListener{Listener: ln} }, nil, nil, realtimeTestTransport{eventDriven: true})
	hello := object{"type": "hello", "request_id": 1, "version": 3}
	p, snap := joinShared(t, f.ln, hello)
	expectSharedFrame(p, "conversation_ready", snap, "0")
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
	var offered bool
	for _, tool := range response["tools"].([]any) {
		if tool.(object)["name"] == "memory_change" {
			offered = true
		}
	}
	if !offered {
		t.Fatal("missing initial offer")
	}
	lookup := args == "correct" || args == "forget"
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
			edit := false
			for _, tool := range response["tools"].([]any) {
				n := tool.(object)["name"].(string)
				if n == "memory_change" {
					edit = true
				}
				if !memoryName(n) || n == "memory_observe" {
					t.Fatal(n)
				}
			}
			if edit != (i == 1) {
				t.Fatal(item, response)
			}
			if i == 1 {
				var read struct {
					Citation memoryHit
					Text     string
				}
				if json.Unmarshal([]byte(item["output"].(string)), &read) != nil || read.Citation.Target == "" || read.Text != "red bench" {
					t.Fatal(item)
				}
				text := ""
				if args == "correct" {
					text = "blue bench"
				}
				raw, _ := json.Marshal(memoryEdit{Action: args, Target: read.Citation.Target, Original: read.Text, Text: text})
				args = string(raw)
			}
		}
	}
	f.provider(object{"type": "response.created", "response": object{"id": "explicit", "metadata": response["metadata"]}})
	f.provider(object{"type": "response.done", "response": object{"id": "explicit", "status": "completed", "output": []object{{"id": "item", "type": "function_call", "status": "completed", "call_id": "call", "name": "memory_change", "arguments": args}}}})
	if lookup {
		p.reply(5)
		msg := expectSharedEvent(p, "conversation_event", snap, "2", "transcript")
		if status := p.read("status"); status["reason"] != "operation_ended" || status["operation_id"] != nil {
			t.Fatal(status)
		}
		if !strings.Contains(msg["text"].(string), want) || strings.Contains(memoryGit(t, remote, "show", "main:guide.md"), "red bench") {
			t.Fatal(msg)
		}
		return
	}
	item := f.wsCommand("conversation.item.create")["item"].(object)
	if !strings.Contains(item["output"].(string), want) {
		t.Fatal(item)
	}
	next := f.wsCommand("response.create")["response"].(object)
	if tools, _ := next["tools"].([]any); len(tools) > 0 {
		t.Fatal("reopened tools")
	}
	if memoryGit(t, remote, "rev-list", "--count", "main") != "2" {
		t.Fatal("no change")
	}
}

func TestExplicitMemoryOfflineGrant(t *testing.T) {
	r, remote := changeFixture(t)
	s := r.Sources[0]
	offline := remote + "-offline"
	if err := os.Rename(remote, offline); err != nil {
		t.Fatal(err)
	}
	j := admittedJob(t, r, "1")
	if got := j.apply(t.Context(), forgetNote); got != changePending || s.unblocked() {
		t.Fatal(got)
	}
	if err := os.Rename(offline, remote); err != nil {
		t.Fatal(err)
	}
	raw, err := os.ReadFile(r.config)
	if err != nil {
		t.Fatal(err)
	}
	if err = os.Rename(r.config, r.config+".previous"); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, r.config, strings.Replace(string(raw), "read_write", "read_only", 1))
	readOnly, err := loadMemory(t.Context(), r.config)
	if err != nil || readOnly.Sources[0].maintainable() || readOnly.Sources[0].unblocked() {
		t.Fatal(err)
	}
	memoryWrite(t, r.config, string(raw))
	if err = os.Chtimes(r.config, r.file.ModTime(), r.file.ModTime()); err != nil {
		t.Fatal(err)
	}
	next, err := loadMemory(t.Context(), r.config)
	if err != nil || next.Sources[0].unblocked() || memoryGit(t, remote, "rev-parse", "main") != j.base {
		t.Fatal("replacement grant retried old work", err)
	}
}

func TestExplicitMemoryRemoteConflict(t *testing.T) {
	r, remote := changeFixture(t)
	j := admittedJob(t, r, "1")
	other := t.TempDir()
	memoryGit(t, other, "clone", remote, ".")
	memoryWrite(t, filepath.Join(other, "guide.md"), "external")
	memoryGit(t, other, "commit", "-am", "user edit")
	memoryGit(t, other, "push", "origin", "main")
	if got := j.apply(t.Context(), correctNote); got != changeHeld || j.source.unblocked() {
		t.Fatal(got)
	}
	if got := memoryGit(t, remote, "show", "main:guide.md"); got != "external" {
		t.Fatal(got)
	}
}

func TestExplicitMemoryRetarget(t *testing.T) {
	for _, linked := range []bool{false, true} {
		name := "direct"
		if linked {
			name = "configured link"
		}
		t.Run(name, func(t *testing.T) {
			r, remote := changeFixture(t)
			source := r.Sources[0]
			root := source.Root
			if linked {
				alias := filepath.Join(t.TempDir(), "configured")
				if err := os.Symlink(root, alias); err != nil {
					t.Skipf("directory links unavailable: %v", err)
				}
				registration := *source
				registration.Root = alias
				r = memoryFixture(t, &registration)
				root = alias
			}
			j := admittedJob(t, r, "link")
			if !j.source.writeBound() {
				t.Fatal("valid registration declined")
			}
			prior := filepath.Join(t.TempDir(), "original")
			if err := os.Rename(root, prior); err != nil {
				t.Fatal(err)
			}
			target := prior
			if linked {
				target = t.TempDir()
			}
			if err := os.Symlink(target, root); err != nil {
				t.Skipf("directory links unavailable: %v", err)
			}
			if j.source.writeBound() || j.apply(t.Context(), addNote) != changeHeld || memoryGit(t, remote, "rev-parse", "main") != j.base {
				t.Fatal("accepted a retargeted registration")
			}
		})
	}
}

func TestExplicitMemoryOriginOnce(t *testing.T) {
	r, remote := changeFixture(t)
	s := r.Sources[0]
	other := t.TempDir()
	memoryGit(t, other, "clone", "--bare", remote, ".")
	before := memoryGit(t, other, "rev-parse", "main")
	// A named origin expands once. Reusing the result as an argument would
	// send the update to a different repository with the same branch tip.
	memoryGit(t, s.Root, "remote", "set-url", "origin", "fixture:memory")
	memoryGit(t, s.Root, "config", "url."+remote+".insteadOf", "fixture:memory")
	memoryGit(t, s.Root, "config", "url."+other+".insteadOf", remote)
	if got := admittedJob(t, r, "origin").apply(t.Context(), addNote); got != changePublished {
		t.Fatal(got)
	}
	if memoryGit(t, other, "rev-parse", "main") != before || memoryGit(t, remote, "rev-parse", "main") == before {
		t.Fatal("publication did not use configured origin")
	}
}

func TestExplicitMemoryInterruptedWithdrawal(t *testing.T) {
	r, remote := changeFixture(t)
	j := admittedJob(t, r, "interrupt")
	stopped := make(chan struct{})
	j.source.primary.checkpoint = func(step string) {
		if step == "marker-synced" {
			close(stopped)
			runtime.Goexit()
		}
	}
	done := make(chan struct{})
	go func() {
		defer close(done)
		j.apply(t.Context(), correctNote)
	}()
	<-done
	select {
	case <-stopped:
	default:
		t.Fatal("did not reach durable marker")
	}
	if j.source.unblocked() || memoryGit(t, remote, "rev-parse", "main") != j.base {
		t.Fatal("invalid interruption point")
	}
	restarted, err := loadMemory(t.Context(), r.config)
	if err != nil {
		t.Fatal(err)
	}
	if restarted.Sources[0].unblocked() || !strings.Contains(memoryGit(t, remote, "show", "main:guide.md"), "blue bench") {
		t.Fatal("stranded withdrawal")
	}
}

func TestExplicitMemoryPrune(t *testing.T) {
	r, remote := changeFixture(t)
	s := r.Sources[0]
	offline := filepath.Join(t.TempDir(), "offline")
	if err := os.Rename(remote, offline); err != nil {
		t.Fatal(err)
	}
	j := admittedJob(t, r, "retained")
	if got := j.apply(t.Context(), addNote); got != changePending {
		t.Fatal(got)
	}
	memoryGit(t, s.Root, "gc", "--prune=now")
	if err := os.Rename(offline, remote); err != nil {
		t.Fatal(err)
	}
	if _, err := loadMemory(t.Context(), r.config); err != nil {
		t.Fatal(err)
	}
	if memoryGit(t, remote, "rev-parse", "main") == j.base {
		t.Fatal("pending object lost")
	}
	if memoryGit(t, s.Root, "for-each-ref", "refs/rio/pending/") != "" {
		t.Fatal("retained settled object")
	}
}

func TestExplicitMemoryDispatchDestination(t *testing.T) {
	r, origin := changeFixture(t)
	j := admittedJob(t, r, "retarget")
	other := t.TempDir()
	memoryGit(t, other, "clone", "--bare", origin, ".")
	dispatched := false
	j.source.primary.checkpoint = func(step string) {
		if step == "dispatch" {
			memoryGit(t, j.source.Root, "remote", "set-url", "origin", other)
			dispatched = true
		}
	}
	j.apply(t.Context(), addNote)
	if !dispatched || memoryGit(t, other, "rev-parse", "main") != j.base {
		t.Fatal("candidate reached retargeted destination")
	}
}

func TestExplicitMemoryInterruptedStage(t *testing.T) {
	for _, step := range []string{"marker-created", "journaled"} {
		t.Run(step, func(t *testing.T) {
			r, remote := changeFixture(t)
			j := admittedJob(t, r, "stage")
			reached := false
			j.source.primary.checkpoint = func(at string) {
				if at == step {
					reached = true
					runtime.Goexit()
				}
			}
			done := make(chan struct{})
			go func() { defer close(done); j.apply(t.Context(), correctNote) }()
			<-done
			if !reached || memoryGit(t, remote, "rev-parse", "main") != j.base {
				t.Fatal("missed cut point")
			}
			memoryGit(t, j.source.Root, "gc", "--prune=now")
			restarted, err := loadMemory(t.Context(), r.config)
			if err != nil {
				t.Fatal(err)
			}
			if restarted.Sources[0].unblocked() || !strings.Contains(memoryGit(t, remote, "show", "main:guide.md"), "blue bench") {
				t.Fatal("did not recover staged correction")
			}
		})
	}
}

func TestExplicitMemoryReceiverPolicy(t *testing.T) {
	r, remote := changeFixture(t)
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("XDG_CONFIG_HOME", home)
	memoryGit(t, remote, "config", "--file", filepath.Join(home, ".gitconfig"), "core.hooksPath", filepath.ToSlash(home))
	if err := os.WriteFile(filepath.Join(home, "pre-receive"), []byte("#!/bin/sh\ntouch receiver-checked\nexit 1\n"), 0700); err != nil {
		t.Fatal(err)
	}
	j := admittedJob(t, r, "receiver")
	if got := j.apply(t.Context(), addNote); got != changeHeld {
		t.Fatal(got)
	}
	if _, err := os.Stat(filepath.Join(remote, "receiver-checked")); err != nil {
		t.Fatal(err)
	}
	if memoryGit(t, remote, "rev-parse", "main") != j.base {
		t.Fatal("receiver rejected the change but main advanced")
	}
}

func TestExplicitMemoryObjectStore(t *testing.T) {
	r, remote := changeFixture(t)
	j := admittedJob(t, r, "store")
	s := j.source
	objects := filepath.Join(s.common, "objects")
	moved := filepath.Join(t.TempDir(), "moved")
	before := memoryGit(t, s.Root, "count-objects", "-v")
	if err := os.Rename(objects, moved); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(moved, objects); err != nil {
		t.Skipf("directory links unavailable: %v", err)
	}
	got := j.apply(t.Context(), addNote)
	if got != changeHeld || memoryGit(t, s.Root, "count-objects", "-v") != before || memoryGit(t, remote, "rev-parse", "main") != j.base {
		t.Fatalf("object store changed after admission, result %s", got)
	}
}

func TestExplicitMemoryDispatchPermission(t *testing.T) {
	r, origin := changeFixture(t)
	j := admittedJob(t, r, "grant")
	s := j.source
	s.primary.checkpoint = func(step string) {
		if step == "dispatch" {
			sourceCommand(t, r.config, true, "", "permission", s.ID, "read_only")
		}
	}
	if got := j.apply(t.Context(), addNote); got != changeHeld || memoryGit(t, origin, "rev-parse", "main") != j.base {
		t.Fatalf("publication after permission change: %s", got)
	}
	fresh := sourceSnapshot(t, r.config)
	if !fresh.Sources[0].readable() || fresh.lookup("").changeJob("operation", "next") != nil {
		t.Fatal("read-only grant must retain lookup without offering a change")
	}
}

func TestExplicitMemoryDispatchTip(t *testing.T) {
	r, origin := changeFixture(t)
	j := admittedJob(t, r, "local-tip")
	j.source.primary.checkpoint = func(step string) {
		if step == "dispatch" {
			memoryGit(t, j.source.Root, "commit", "--allow-empty", "-m", "external")
		}
	}
	if got := j.apply(t.Context(), addNote); got != changeHeld || memoryGit(t, origin, "rev-parse", "main") != j.base || memoryGit(t, j.source.Root, "rev-parse", "main") == j.base {
		t.Fatalf("local tip advanced before dispatch: %s", got)
	}
}

func TestExplicitMemoryCommittedMatches(t *testing.T) {
	r, origin := changeFixture(t)
	root := r.Sources[0].Root
	duplicate := filepath.Join(root, "duplicate.md")
	memoryWrite(t, duplicate, "red bench")
	memoryGit(t, root, "add", "duplicate.md")
	memoryGit(t, root, "commit", "-m", "second match")
	memoryGit(t, root, "push", "origin", "main")
	j := admittedJob(t, r, "duplicate")
	if err := os.Remove(duplicate); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(filepath.Join(root, "guide.md"), duplicate); err != nil {
		t.Skipf("file links unavailable: %v", err)
	}
	if got := j.apply(t.Context(), forgetNote); got != changeClarify || memoryGit(t, origin, "rev-parse", "main") != j.base {
		t.Fatalf("ambiguous committed excerpt: %s", got)
	}
}

func TestExplicitMemoryCancelRecovery(t *testing.T) {
	r, _ := changeFixture(t)
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	s := r.Sources[0]
	memoryGit(t, s.Root, "remote", "set-url", "origin", "git://"+ln.Addr().String()+"/memory")
	j := admittedJob(t, r, "cancel")
	s.primary.checkpoint = func(step string) {
		if step == "marker-synced" {
			runtime.Goexit()
		}
	}
	staged := make(chan struct{})
	go func() { defer close(staged); j.apply(t.Context(), correctNote) }()
	<-staged
	if s.unblocked() {
		t.Fatal("missing durable withdrawal")
	}
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	done := make(chan error, 1)
	go func() {
		_, err := loadMemory(ctx, r.config)
		done <- err
	}()
	accepted := make(chan net.Conn, 1)
	go func() {
		conn, _ := ln.Accept()
		accepted <- conn
	}()
	select {
	case err := <-done:
		t.Fatalf("recovery finished before connecting: %v", err)
	case conn := <-accepted:
		if conn == nil {
			t.Fatal("accept failed")
		}
		defer conn.Close()
		cancel()
		<-done
	}
	db, err := s.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	c, err := readCandidate(db, j.id)
	if err != nil || c.Commit == "" || c.Published || s.unblocked() {
		t.Fatal("cancelled recovery lost the pending correction")
	}
}

func TestExplicitMemoryConversationTarget(t *testing.T) {
	for _, tc := range []struct{ name, args, want string }{
		{"correct", correctNote, "blue bench"},
		{"forget", forgetNote, ""},
		{"stale", correctNote, ""},
		{"revoked", forgetNote, ""},
	} {
		t.Run(tc.name, func(t *testing.T) {
			r, origin := changeFixture(t)
			s := r.Sources[0]
			const original = "# Park\n## East\nred bench\n## West\nnear red bench today\n"
			memoryWrite(t, filepath.Join(s.Root, "park.md"), original)
			memoryWrite(t, filepath.Join(s.Root, "broken.md"), "\xff")
			memoryGit(t, s.Root, "add", "park.md", "broken.md")
			memoryGit(t, s.Root, "commit", "-m", "duplicate and unrelated unreadable document")
			memoryGit(t, s.Root, "push", "origin", "main")
			base := memoryGit(t, origin, "rev-parse", "main")
			service := &voiceService{memory: r, operation: &voiceOperation{state: conversation{id: "operation"}}}
			service.config.mode = "general"
			prior := service.admitMemory(&inputLease{utterance: 1})
			result := prior.lookup.call(t.Context(), "memory_search", `{"query":"red bench"}`)
			if !prior.bindSources() || !prior.lookup.verifyReply(t.Context(), result) || result["partial"] != true {
				t.Fatal(result)
			}
			var target string
			for _, h := range result["matches"].([]memoryHit) {
				if h.Section == "West" {
					target = h.Target
				}
			}
			if target == "" {
				t.Fatal("no verified West citation")
			}
			service.operation.generalMemory = prior.scope
			job := service.admitMemory(&inputLease{utterance: 2}).change
			if job == nil || job.apply(t.Context(), tc.args) != changeClarify {
				t.Fatal("guessed from partial results")
			}
			withTarget := func(id string) string {
				return strings.TrimSuffix(tc.args, "}") + `,"target":"` + id + `"}`
			}
			if job.apply(t.Context(), withTarget("park.md")) != changeClarify {
				t.Fatal("accepted a model path")
			}
			switch tc.name {
			case "stale":
				memoryGit(t, s.Root, "commit", "--allow-empty", "-m", "external change")
			case "revoked":
				sourceCommand(t, r.config, true, "", "permission", s.ID, "read_only")
			}
			got := job.apply(t.Context(), withTarget(target))
			if tc.name == "stale" || tc.name == "revoked" {
				if got != changeHeld || memoryGit(t, origin, "rev-parse", "main") != base {
					t.Fatal(got)
				}
				return
			}
			if got != "published_pending_local_sync" || prior.scope.valid() {
				t.Fatal(got)
			}
			want := strings.TrimSpace(strings.Replace(original, "near red bench today", "near "+tc.want+" today", 1))
			if memoryGit(t, origin, "show", "main:park.md") != want || memoryGit(t, origin, "diff", "--name-only", base, "main") != "park.md" {
				t.Fatal("changed another passage or document")
			}
		})
	}
}

func TestExplicitMemoryHeading(t *testing.T) {
	r, origin := changeFixture(t)
	root := r.Sources[0].Root
	memoryWrite(t, filepath.Join(root, "park.md"), "# Park\nred bench\n")
	memoryGit(t, root, "add", "park.md")
	memoryGit(t, root, "commit", "-m", "duplicate")
	memoryGit(t, root, "push", "origin", "main")
	j := admittedJob(t, r, "heading")
	if got := j.apply(t.Context(), correctNote); got != changeClarify {
		t.Fatal(got)
	}
	got := j.apply(t.Context(), `{"action":"correct","original":"red bench","text":"green bench","heading":"Park"}`)
	if got != "published_pending_local_sync" || memoryGit(t, origin, "show", "main:park.md") != "# Park\ngreen bench" || memoryGit(t, origin, "diff", "--name-only", j.base, "main") != "park.md" {
		t.Fatal(got)
	}
}

func TestExplicitMemoryRestoredRead(t *testing.T) {
	r, origin := changeFixture(t)
	root := r.Sources[0].Root
	memoryWrite(t, filepath.Join(root, "guide.md"), "# Station\n## Lobby\nred bench\nred bench\n")
	memoryGit(t, root, "commit", "-am", "two identical lines")
	memoryGit(t, root, "push", "origin", "main")
	turn := primarySearch(t, r, "Lobby", 1)
	searchID := turn.lookup.hits[0].Target
	reply := turn.lookup.call(t.Context(), "memory_read", `{"match":1,"first":4,"last":4}`)
	if !turn.lookup.verifyReply(t.Context(), reply) || reply["text"] != "red bench" {
		t.Fatal(reply)
	}
	h := reply["citation"].(memoryHit)
	if h.Target == "" || h.Target == searchID {
		t.Error("narrowed read reused section identity")
	}
	service := &voiceService{memory: r, config: serviceConfig{mode: "general"}}
	service.shared.open()
	for i, scope := range []*memoryScope{primarySearch(t, r, "Station", 1).scope, turn.scope} {
		service.recordExchange(object{"type": "transcript", "speaker": "rio", "text": "Lobby seating", "final": true}, scope, uint64(i+1))
	}
	op := &voiceOperation{sharedID: service.shared.id, origin: &voiceAttachment{attachment: &attachment{shared: true}}, state: conversation{id: "replacement"}}
	history := service.workingHistory(op)
	if !strings.Contains(history.text, h.Target) || strings.Contains(history.text, "red bench") {
		t.Errorf("expected citation metadata only: %s", history.text)
	}
	op.generalMemory = history.scope
	service.operation = op
	job := service.admitMemory(&inputLease{utterance: 1}).change
	args := strings.TrimSuffix(correctNote, "}") + `,"target":"` + h.Target + `"}`
	if got := job.apply(t.Context(), args); got != "published_pending_local_sync" || memoryGit(t, origin, "show", "main:guide.md") != "# Station\n## Lobby\nred bench\nblue bench" {
		t.Fatal(got)
	}
	if history.scope.valid() || strings.Contains(service.workingHistory(op).text, h.Target) {
		t.Fatal("withdrawn citation survived")
	}
}

func TestExplicitMemoryMultiline(t *testing.T) {
	r, origin := changeFixture(t)
	root := r.Sources[0].Root
	const note = "# Trip\nEast gate\nGreen pass\nEast gate\nBlue pass\nKeep this\n"
	memoryWrite(t, filepath.Join(root, "guide.md"), note)
	memoryGit(t, root, "commit", "-am", "passages with shared first line")
	memoryGit(t, root, "push", "origin", "main")
	j := admittedJob(t, r, "multiline")
	const args = `{"action":"forget","original":"East gate\nBlue pass","text":"","heading":"Trip"}`
	if got := j.apply(t.Context(), args); got != "published_pending_local_sync" || memoryGit(t, origin, "show", "main:guide.md") != "# Trip\nEast gate\nGreen pass\n\nKeep this" {
		t.Fatal(got)
	}
}
