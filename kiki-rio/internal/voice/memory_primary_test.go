package voice

import (
	"context"
	"encoding/json"
	"fmt"
	"net"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"testing/synctest"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

func freshPrimaryFixture(t *testing.T) *memory.Source {
	t.Helper()
	p := memoryStation(t, "personal", "red bench")
	p.Kind, p.Branch = "primary", "main"
	return p
}

func TestGeneralHistoryRetainsDocumentOnce(t *testing.T) {
	g := newGitRequests(t)
	src := stationFiles(t, "station", "red bench")
	gitDirectory(t, src)
	r := g.openSources(memoryConfig(t, src), map[string]string{src.ID: noticePin})
	g.search(src.Root, noticePin, true, gitDocument{"guide.md", strings.Repeat("1", 40), "red bench"})
	scope := primarySearch(t, r, "bench", 1).scope
	s := &voiceService{memory: r, config: serviceConfig{mode: "general"}}
	s.shared.Open()
	op := &voiceOperation{origin: &voiceAttachment{attachment: &attachment{shared: true}}, sharedID: s.shared.ID()}
	s.operation = op
	const rounds = 4
	g.Expect(src.Root, rounds, "commit\n", "cat-file", "-t", noticePin)
	for i := 1; i <= rounds; i++ {
		s.recordExchange(object{"type": "transcript", "final": true, "speaker": "rio", "text": "answer"}, s.completedMemory(scope), uint64(i))
		op.start.memoryPins = r.Snapshot(t.Context(), "")
		h := s.workingHistory(op)
		if strings.Count(h.text, "answer") != i || h.scope == nil || h.scope.documents.Load() == nil {
			t.Fatalf("round %d: incomplete history: %s", i, h.text)
		}
		if docs := *h.scope.documents.Load(); len(docs) != 1 || docs[0] != (instructionKey{src.ID, "guide.md"}) {
			t.Errorf("round %d: restored documents %v", i, docs)
		}
		op.generalMemory = h.scope
		next := s.admitMemory(&inputLease{utterance: 1, memoryPins: op.start.memoryPins})
		if next == nil {
			t.Fatalf("round %d: memory admission failed", i)
		}
		scope = next.scope
	}
}

func primarySearch(t *testing.T, r *memory.Registry, query string, want int) *memoryTurn {
	t.Helper()
	r.Limits.Millis = 60000
	return checkedSearch(t, r.Lookup(""), query, want)
}

func checkedSearch(t *testing.T, m *memory.Lookup, query string, want int) *memoryTurn {
	t.Helper()
	r := m.Registry()
	out := m.Read(t.Context(), memoryQuery("memory_search", `{"query":"`+query+`"}`))
	turn := &memoryTurn{ctx: t.Context(), scope: &memoryScope{registry: r}, lookup: m}
	if !turn.scope.valid() || !turn.verifyReply(t.Context(), out) || len(m.Hits()) != want || want > 0 && m.Hits()[0].Origin() == nil {
		t.Fatalf("search %s: %v", query, out)
	}
	return turn
}

func TestMemoryReconciledSecondary(t *testing.T) {
	g := newGitRequests(t)
	base, clean := strings.Repeat("a", 40), strings.Repeat("b", 40)
	p := stationFiles(t, "personal", "red bench")
	p.Kind, p.Permission = "primary", "read_write"
	gitDirectory(t, p)
	ref := &memory.Source{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root, Activity: "tour"}}
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	park := gitDocument{"park.md", strings.Repeat("2", 40), "park"}
	memoryWrite(t, filepath.Join(p.Root, park.path), park.text)
	r := g.openSources(memoryConfig(t, p, ref), map[string]string{p.ID: base, ref.ID: base})
	g.Expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	r.Limits.Millis = 60000
	service := &voiceService{memory: r}
	service.config.mode = "general"
	service.activities.selection.ID = "tour"
	turn := service.admitMemory(&inputLease{})
	m := turn.lookup
	notes := r.Sources[1]
	g.enumerate(p.Root, base, true, guide, park)
	out := m.Read(t.Context(), memoryQuery("memory_search", `{"source":"notes","query":"bench"}`))
	if !turn.scope.valid() || !turn.verifyReply(t.Context(), out) || out["partial"] == true || len(m.Hits()) != 1 || m.Hits()[0].Origin() != notes || m.Hits()[0].Path != "guide.md" {
		t.Fatal(out)
	}
	g.Repository(p.Root, 2)
	g.Expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	g.document(p.Root, base, guide)
	delayed := m.Read(t.Context(), memoryQuery("memory_read", `{"match":1}`))
	provider := providerAction{dispatch: &providerDispatch{inherited: turn.scope}}
	if !provider.memoryValid() || delayed["text"] == nil {
		t.Fatal("initial answer")
	}
	src := r.Sources[0]
	g.withdrawalInput(p.Root, base, guide)
	w, err := src.FixtureWithdraw(t.Context(), base, guide.path, "")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.Remove(filepath.Join(p.Root, guide.path)); err != nil {
		t.Fatal(err)
	}
	g.CheckTree(p.Root, base, clean, park.entry())
	g.Tip(p.Root, "main", clean, 2)
	if err := src.FixtureReconcile(t.Context(), w, clean); err != nil {
		t.Fatal(err)
	}
	g.Check()
	// No scope or lookup check occurred during the entire hold.
	if provider.memoryValid() || turn.scope.valid() || turn.verifyReply(t.Context(), delayed) || delayed["text"] != nil {
		t.Fatal("old answer revived")
	}
	g.Expect(p.Root, 2, "commit\n", "cat-file", "-t", clean)
	g.enumerate(p.Root, clean, false, park)
	g.enumerate(p.Root, clean, true, park)
	fresh := service.admitMemory(&inputLease{})
	if fresh == nil || fresh.scope == turn.scope || !fresh.scope.valid() {
		t.Fatal("expired Activity scope reused")
	}
	result := fresh.lookup.Read(t.Context(), memoryQuery("memory_search", `{"source":"notes","query":"bench"}`))
	if !fresh.scope.valid() || !fresh.verifyReply(t.Context(), result) || len(fresh.lookup.Hits()) != 0 {
		t.Fatal("fresh Activity lookup failed")
	}
	result = fresh.lookup.Read(t.Context(), memoryQuery("memory_search", `{"source":"notes","query":"park"}`))
	if !fresh.verifyReply(t.Context(), result) || len(fresh.lookup.Hits()) != 1 {
		t.Fatal("unrelated note unavailable after reconciliation", result)
	}
}

func TestMemoryPinnedTurn(t *testing.T) {
	g := newGitRequests(t)
	p := stationFiles(t, "personal", "red bench")
	p.Kind = "primary"
	gitDirectory(t, p)
	notes := &memory.Source{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root}}
	name := memoryConfig(t, p, notes)
	base, external := strings.Repeat("a", 40), strings.Repeat("b", 40)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	r := g.openSources(name, map[string]string{p.ID: base, notes.ID: base})
	r.Limits.Millis = 60000
	g.search(p.Root, base, true, guide)
	g.search(p.Root, base, true, guide)
	pins := r.Snapshot(t.Context(), "")
	update := func(text string) {
		memoryWrite(t, filepath.Join(p.Root, "guide.md"), text)
	}
	update("external edit")
	service := &voiceService{memory: r, config: serviceConfig{mode: "general"}}
	turn := service.admitMemory(&inputLease{memoryPins: pins})
	m := turn.lookup
	out := m.Read(t.Context(), memoryQuery("memory_search", `{"query":"bench"}`))
	update("supporting task")
	if !turn.scope.valid() || !turn.verifyReply(t.Context(), out) || len(m.Hits()) != 2 {
		t.Fatal(out)
	}
	for i, h := range m.Hits() {
		if h.Version != base {
			t.Fatal("mixed revisions", h)
		}
		g.read(p.Root, base, guide)
		read := m.Read(t.Context(), memoryQuery("memory_read", fmt.Sprintf(`{"match":%d}`, i+1)))
		update(fmt.Sprintf("advance %d", i))
		if !turn.verifyReply(t.Context(), read) || read["text"] != "red bench" {
			t.Fatal(read)
		}
	}
	action := providerAction{dispatch: &providerDispatch{inherited: turn.scope}}
	update("queued")
	g.Expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	if !action.memoryValid() || !turn.scope.valid() || !turn.scope.reusable(r.Snapshot(t.Context(), "")) {
		t.Fatal("wrong delivery or next-turn eligibility")
	}
	g.search(p.Root, base, true, guide)
	g.search(p.Root, base, true, guide)
	primarySearch(t, r, "bench", 2)
	reloaded := g.openSources(name, map[string]string{p.ID: external, notes.ID: external})
	queued := gitDocument{"guide.md", strings.Repeat("2", 40), "queued"}
	g.search(p.Root, external, true, queued)
	g.search(p.Root, external, true, queued)
	primarySearch(t, reloaded, "queued", 2)
}

func TestMemoryPreparationEnd(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		ctx, cancel := context.WithCancel(t.Context())
		defer cancel()
		conn, client := net.Pipe()
		defer conn.Close()
		defer client.Close()
		s := &voiceService{ctx: ctx, memoryConfigured: true, memory: &memory.Registry{}, events: make(chan any, 12)}
		go s.readAttachment(&voiceAttachment{conn: conn, socket: &voiceSocket{Conn: conn}}, false)
		p := upgradePeer(t, client)
		id := newConversationID()
		p.send(object{"type": "hello", "request_id": 1, "version": 4})
		p.send(object{"type": "utterance_start", "request_id": 2, "operation_id": id, "utterance_id": 1, "interruption": object{"kind": "none"}})
		expect := func(kind string) command {
			t.Helper()
			event := <-s.events
			c, ok := event.(readCommand)
			if !ok || c.cmd.kind != kind {
				t.Fatalf("expected %s, got %v", kind, event)
			}
			return c.cmd
		}
		expect("hello")
		slow := (<-s.events).(memoryPreparation)
		peerDeadline, stop := context.WithTimeout(t.Context(), 7*time.Second)
		defer stop()
		sent := make(chan error, 1)
		go func() {
			err := p.c.(*socketPeer).control(object{"type": "end", "request_id": 3, "operation_id": id})
			if err == nil {
				err = p.c.(*socketPeer).control(object{"type": "start", "request_id": 4})
			}
			sent <- err
		}()
		// Queue End while preparation is held. Only the virtual clock can
		// release the decoder when all goroutines are blocked.
		synctest.Wait()
		if slow.ctx.Err() != nil || len(s.events) != 0 {
			t.Fatal("preparation did not hold the ordered input")
		}
		<-slow.ctx.Done()
		if slow.ctx.Err() != context.DeadlineExceeded {
			t.Fatal(slow.ctx.Err())
		}
		if pins := expect("utterance_start").memoryPins; pins == nil || len(pins) != 0 {
			t.Fatal("timed-out input could repin or reuse stale data")
		}
		expect("end")
		if peerDeadline.Err() != nil {
			t.Fatal("native peer expired before End reached the owner")
		}
		if err := <-sent; err != nil {
			t.Fatal(err)
		}
		client.Close()
		slow.ready <- memory.Snapshot{nil: memory.FixtureRevision(memory.Reference{}, "late")}
		fresh := (<-s.events).(memoryPreparation)
		fresh.ready <- memory.Snapshot{nil: memory.FixtureRevision(memory.Reference{}, "new")}
		if expect("start").memoryPins[nil].Revision() != "new" {
			t.Fatal("late result escaped into next admission")
		}
		if _, ok := (<-s.events).(readEnd); !ok {
			t.Fatal("missing EOF")
		}
	})
}

func TestMemoryScopeWithdrawal(t *testing.T) {
	g := newGitRequests(t)
	base := strings.Repeat("a", 40)
	r := g.primary(base)
	p := copyInstructionSource(r.Sources[0])
	g.Expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	g.Repository(p.Root, 1)
	turn := initialGuideScope(t, r)
	if !r.Sources[0].FixtureAdopt(strings.Repeat("b", 40)) {
		t.Fatal("ordinary advance")
	}
	if !turn.scope.valid() {
		t.Fatal("lost pinned delivery")
	}
	p.Disabled = true
	config := memoryConfig(t, &p)
	checked, release := make(chan bool, 1), make(chan struct{})
	result := make(chan bool, 1)
	go func() {
		result <- turn.scope.validate(func(ref memory.Reference) bool {
			valid := ref.Valid()
			checked <- valid
			<-release
			return valid
		})
	}()
	select {
	case valid := <-checked:
		if !valid {
			close(release)
			t.Fatal("dependency unavailable before disable")
		}
	case <-result:
		t.Fatal("missing dependency check")
	}
	err := os.Rename(config, r.Path())
	close(release)
	if err != nil || <-result {
		t.Fatal("disabled source remained valid through metadata reads", err)
	}
}

func TestMemoryLinkedDelivery(t *testing.T) {
	g := newGitRequests(t)
	p := stationFiles(t, "personal", "red bench")
	p.Kind = "primary"
	linked, admin := p.Root, t.TempDir()
	if err := os.Mkdir(filepath.Join(admin, "objects"), 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(linked, ".git"), "gitdir: "+filepath.ToSlash(admin)+"\n")
	notes := stationFiles(t, "notes", "red bench")
	notes.Activity = "tour"
	gitDirectory(t, notes)
	base := strings.Repeat("a", 40)
	checkout := gitCheckoutPath(t, linked)
	g.Expect(checkout, 2, admin+"\n"+admin+"\n", "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir")
	g.Expect(checkout, 2, checkout+"\n", "rev-parse", "--show-toplevel")
	g.Expect(checkout, 1, "", "check-ref-format", "refs/heads/main")
	g.Tip(checkout, "main", base, 1)
	g.Bind(notes.Root, "main")
	g.Tip(notes.Root, "main", base, 1)
	r, err := loadMemory(g.context(), memoryConfig(t, p, notes))
	if err != nil {
		t.Fatal(err)
	}
	g.Expect(checkout, 3, "commit\n", "cat-file", "-t", base)
	g.search(notes.Root, base, true, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
	turn := initialGuideScope(t, r)
	continuation := providerAction{dispatch: &providerDispatch{inherited: turn.scope}}
	audio := &deliveryPCM{pcm: testPCM(4, 1), state: &deliveryState{memory: turn.scope}}
	epoch := &deliveryEpoch{}
	queue := make(chan deliveryItem, 1)
	queue <- deliveryItem{memory: turn.scope, epoch: epoch, transcript: object{"type": "transcript"}}
	close(queue)

	independent := r.Lookup("tour")
	result := independent.Read(t.Context(), memoryQuery("memory_search", `{"source":"notes","query":"bench"}`))
	unaffected := &memoryTurn{ctx: t.Context(), scope: &memoryScope{registry: r, activity: "tour"}, lookup: independent}
	if !unaffected.scope.valid() || !unaffected.verifyReply(t.Context(), result) || len(independent.Hits()) != 1 {
		t.Fatal(result)
	}
	g.Check()
	if !r.Sources[0].FixtureAdopt(strings.Repeat("b", 40)) || !continuation.memoryValid() || !audio.state.memory.valid() {
		t.Fatal("moving the branch interrupted pinned delivery")
	}

	// Retarget the clone to an unsupported checkout during delivery.
	linkedPointer(t, linked, filepath.Join(notes.Root, ".git"))
	// A closed pipe makes any attempted write an observable failure.
	conn, peer := net.Pipe()
	conn.Close()
	peer.Close()
	if err := writeAudio(&voiceSocket{Conn: conn}, epoch, audio); err != nil {
		t.Error("attempted stale audio", err)
	}
	if err := (&voiceService{}).writeDelivery(&voiceAttachment{conn: conn, out: queue}); err != nil {
		t.Error("attempted stale transcript", err)
	}
	if continuation.memoryValid() {
		t.Error("continued with a different worktree")
	}
	if !unaffected.scope.valid() {
		t.Error("retired an independent checkout")
	}
}

type memoryTranscriptConn struct {
	net.Conn
	onWrite func()
	written strings.Builder
}

func (c *memoryTranscriptConn) Write(b []byte) (int, error) {
	if c.onWrite != nil {
		c.onWrite()
		c.onWrite = nil
	}
	return c.written.Write(b)
}

func TestMemoryEndBeforeCompletion(t *testing.T) {
	ref := maintenancePin(t)
	m, _ := guideLookup(t, ref.Source().Registry(), "", "red bench")
	turn := checkedSearch(t, m, "bench", 1)
	epoch := &deliveryEpoch{}
	state := &deliveryState{mediaEpoch: epoch, memory: turn.scope}
	conn, other := net.Pipe()
	defer conn.Close()
	defer other.Close()
	wire := &memoryTranscriptConn{Conn: conn}
	peer := &voiceAttachment{conn: wire, epoch: epoch, delivery: state, out: make(chan deliveryItem, 1), attachment: &attachment{}}
	s := &voiceService{ctx: t.Context(), current: peer, events: make(chan any, 1), fences: make(map[*deliveryEpoch]*voiceAttachment)}
	peer.out <- deliveryItem{epoch: epoch, completed: state, memory: turn.scope,
		transcript: object{"type": "transcript"}, message: object{"type": "output_done"}}
	close(peer.out)
	s.config.beforeWriterFinal = func() {
		// The writer is draining its original queue. Let End enqueue its fence.
		peer.out = make(chan deliveryItem, 1)
		if err := s.revoke(peer, true); err != nil {
			t.Fatal(err)
		}
	}
	if err := s.writeDelivery(peer); err != nil {
		t.Fatal(err)
	}
	if !epoch.revoked.Load() || state.complete.Load() || len(s.events) != 0 || strings.TrimSpace(wire.written.String()) != `{"type":"transcript"}` {
		t.Fatalf("retired=%v complete=%v sent=%q", epoch.revoked.Load(), state.complete.Load(), wire.written.String())
	}
}

func TestMemorySuppressedCompletion(t *testing.T) {
	t.Parallel()
	t.Run("queued", func(t *testing.T) { checkMemoryCompletion(t, false, false) })
	t.Run("during transcript", func(t *testing.T) { checkMemoryCompletion(t, true, false) })
	t.Run("ordinary update", func(t *testing.T) { checkMemoryCompletion(t, true, true) })
}

func checkMemoryCompletion(t *testing.T, duringTranscript, advance bool) {
	var turn *memoryTurn
	if advance {
		g := newGitRequests(t)
		base := strings.Repeat("a", 40)
		r := g.primary(base)
		g.search(r.Sources[0].Root, base, true, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
		turn = primarySearch(t, r, "bench", 1)
	} else {
		ref := maintenancePin(t)
		m, _ := guideLookup(t, ref.Source().Registry(), "", "red bench")
		turn = checkedSearch(t, m, "bench", 1)
	}
	p := turn.lookup.Sources()[0]
	epoch := &deliveryEpoch{}
	state := &deliveryState{mediaEpoch: epoch, memory: turn.scope}
	state.published.Store(true)
	s := &voiceService{ctx: t.Context(), events: make(chan any, 1), fences: make(map[*deliveryEpoch]*voiceAttachment), operation: &voiceOperation{memoryContext: turn.scope, cancel: func() {}}, state: conversation{id: "op", nextInput: 2}}
	var reply object
	peer := &voiceAttachment{epoch: epoch, delivery: state, out: make(chan deliveryItem, 1), attachment: &attachment{session: &s.state, hello: true, ready: true, output: 1, outputSamples: 4, busy: s.admissionBlocked, send: func(m object) error {
		if m["type"] == "reply" {
			reply = m
		}
		return nil
	}}}
	peer.admit = func(c command) bool { return s.admitInput(peer, c) }
	s.current = peer
	// The generation has already finished. Only the writer holds completion.
	item := deliveryItem{epoch: epoch, completed: state, memory: turn.scope, message: object{"type": "output_done"}}
	pending := filepath.Join(p.Root, ".git", pendingName)
	wire := &memoryTranscriptConn{}
	if duringTranscript {
		conn, other := net.Pipe()
		defer conn.Close()
		defer other.Close()
		wire.Conn = conn
		wire.onWrite = func() {
			if advance {
				if !p.FixtureAdopt(strings.Repeat("b", 40)) {
					t.Error("ordinary update")
				}
			} else {
				memoryWrite(t, pending, "pending")
			}
		}
		peer.conn = wire
		item.transcript = object{"type": "transcript"}
	} else {
		memoryWrite(t, pending, "pending")
	}
	peer.out <- item
	close(peer.out)
	if err := s.writeDelivery(peer); err != nil {
		t.Fatal(err)
	}
	got := wire.written.String()
	if strings.Contains(got, "transcript") != duringTranscript || strings.Contains(got, "output_done") != advance {
		t.Fatalf("unexpected delivery %q", got)
	}
	if advance {
		if !state.complete.Load() || len(s.events) != 1 || (<-s.events).(writerFinal).state != state {
			t.Fatal("ordinary branch update interrupted completion")
		}
		return
	}
	if len(s.events) != 1 || reply != nil || state.complete.Load() {
		t.Fatal("expected suppressed completion to request retirement")
	}
	event := (<-s.events).(memoryOutputExpired)
	peer.out = make(chan deliveryItem, 4)
	peer.delivery = &deliveryState{mediaEpoch: epoch}
	s.retireMemoryOutput(event)
	if peer.output != 1 || len(peer.out) != 0 {
		t.Fatal("stale event retired replacement output")
	}
	peer.delivery = state
	s.retireMemoryOutput(event)
	if peer.output != 0 || peer.delivery != nil || len(peer.out) != 2 {
		t.Fatal("output not retired")
	}
	abort, fence := <-peer.out, <-peer.out
	if abort.abort != state || abort.message["type"] != "output_abort" || fence.fence != epoch {
		t.Fatal("wrong playback settlement")
	}
	delete(s.fences, fence.fence)
	cmd := command{kind: "utterance_start", data: object{"operation_id": "op", "request_id": float64(4), "utterance_id": float64(2), "interruption": object{"kind": "none"}}}
	if err := peer.handle(cmd); err != nil || reply["reason"] != "operation_ended" || s.operation != nil {
		t.Fatal("stale provider remained busy", err, reply)
	}
}

func TestMemoryPrimarySync(t *testing.T) {
	g := newGitRequests(t)
	const dest = "https://example.invalid/primary"
	base, green, silver, deleted := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40), strings.Repeat("d", 40)
	initial := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	changed := gitDocument{"guide.md", strings.Repeat("2", 40), "green clock"}
	external := gitDocument{"guide.md", strings.Repeat("3", 40), "silver lamp"}
	start := func(oid, body string) *memory.Registry {
		t.Helper()
		p := stationFiles(t, "personal", "red bench")
		p.Kind, p.Permission = "primary", "read_write"
		gitDirectory(t, p)
		memoryWrite(t, filepath.Join(p.Root, "guide.md"), body)
		g.Bind(p.Root, "main")
		g.Tip(p.Root, "main", oid, 1)
		r, err := loadMemory(g.context(), memoryConfig(t, p))
		if err != nil {
			t.Fatal(err)
		}
		g.Check()
		return r
	}
	r := start(base, initialGuide)
	root := r.Sources[0].Root
	for _, dir := range []string{"inbox", ".rio", "drafts", "pending"} {
		if err := os.Mkdir(filepath.Join(root, dir), 0700); err != nil {
			t.Fatal(err)
		}
		memoryWrite(t, filepath.Join(root, dir, "private.md"), "hidden")
	}
	// The reserved paths are present in Git's listing. A read of any of
	// them is an unexpected request, even if the resulting text is masked.
	g.Repository(root, 2)
	g.Expect(root, 3, "commit\n", "cat-file", "-t", base)
	g.Expect(root, 1, ".rio/private.md\x00drafts/private.md\x00guide.md\x00inbox/private.md\x00pending/private.md\x00", "ls-tree", "-r", "-z", "--name-only", base, "--")
	g.document(root, base, initial)
	primarySearch(t, r, "hidden", 0)
	memoryWrite(t, filepath.Join(root, "guide.md"), "unpublished")
	g.search(root, base, false, initial)
	primarySearch(t, r, "unpublished", 0)
	g.search(root, base, true, initial)
	turn := primarySearch(t, r, "red bench", 1)
	g.Repository(root, 2)
	g.Expect(root, 2, "commit\n", "cat-file", "-t", base)
	g.document(root, base, initial)
	result := turn.lookup.Read(t.Context(), memoryQuery("memory_read", `{"match":1}`))
	if result["text"] != "red bench" {
		t.Fatal(result)
	}
	s := &voiceService{memory: r, config: serviceConfig{mode: "general"}}
	s.shared.Open()
	op := &voiceOperation{sharedID: s.shared.ID(), origin: &voiceAttachment{attachment: &attachment{shared: true}}}
	transcript := func(text string) object {
		return object{"type": "transcript", "speaker": "rio", "text": text, "final": true}
	}
	s.recordExchange(transcript("other"), &memoryScope{registry: r}, 1)
	s.recordExchange(transcript("red summary"), turn.scope, 2)
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	history := s.workingHistory(op)
	if !strings.Contains(history.text, "red summary") || history.scope != turn.scope {
		t.Fatal(history)
	}
	memoryWrite(t, filepath.Join(root, "guide.md"), "green clock")
	g.search(root, base, true, initial)
	primarySearch(t, r, "red bench", 1)
	g.push(r, "push", dest, base, green, base)
	g.Expect(root, 2, "commit\n", "cat-file", "-t", green)
	g.Repository(root, 1)
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	if history.scope.reusable(r.Snapshot(t.Context(), "")) || !turn.scope.valid() || !turn.verifyReply(t.Context(), result) || result["text"] != "red bench" {
		t.Fatal("external edit changed the current turn or failed to retire history")
	}
	if h := s.workingHistory(op); strings.Contains(h.text, "red") || !strings.Contains(h.text, "other") {
		t.Fatal(h)
	}
	g.search(root, green, true, changed)
	primarySearch(t, r, "green clock", 1)
	// The working tree now belongs to an unrelated branch.
	memoryWrite(t, filepath.Join(root, "guide.md"), "unrelated branch")
	g.search(root, green, false, changed)
	primarySearch(t, r, "unrelated", 0)
	memoryWrite(t, filepath.Join(root, "guide.md"), "silver lamp")
	s.shared.restart()
	op.sharedID = s.shared.ID()
	if s.workingHistory(op).text != "" {
		t.Fatal("old conversation reused")
	}
	g.search(root, green, true, changed)
	primarySearch(t, r, "green clock", 1)
	g.push(r, "sync", dest, green, silver, green)
	g.search(root, silver, true, external)
	freshTurn := s.admitMemory(&inputLease{})
	answer := freshTurn.lookup.Read(t.Context(), memoryQuery("memory_search", `{"query":"silver lamp"}`))
	if !freshTurn.scope.valid() || !freshTurn.verifyReply(t.Context(), answer) || freshTurn.scope.references.Load() == nil {
		t.Fatal("fresh lookup")
	}
	s.recordExchange(transcript("silver lamp"), freshTurn.scope, 1)
	g.Expect(root, 1, "commit\n", "cat-file", "-t", silver)
	replacement := s.workingHistory(op)
	if !strings.Contains(replacement.text, "silver lamp") || !replacement.scope.valid() {
		t.Fatal("provider replacement")
	}
	if !(providerAction{dispatch: &providerDispatch{inherited: replacement.scope}}).memoryValid() {
		t.Fatal("current provider dispatch denied")
	}
	// A second registration points at its own checkout. Its origin is
	// the first checkout, whose origin is the independent remote above.
	fresh := start(silver, external.text)
	other := fresh.Sources[0]
	clone := other.Root
	g.search(clone, silver, true, external)
	delayed := primarySearch(t, fresh, "silver lamp", 1)
	for _, dir := range []string{root, clone} {
		if err := os.Remove(filepath.Join(dir, "guide.md")); err != nil {
			t.Fatal(err)
		}
	}
	g.push(r, "sync", dest, silver, deleted, silver)
	g.Expect(root, 1, "commit\n", "cat-file", "-t", deleted)
	if replacement.scope.reusable(r.Snapshot(t.Context(), "")) {
		t.Fatal("stale provider dispatch")
	}
	g.Repository(clone, 2)
	g.Expect(clone, 2, "commit\n", "cat-file", "-t", silver)
	g.document(clone, silver, external)
	if !delayed.scope.valid() || delayed.lookup.Read(t.Context(), memoryQuery("memory_read", `{"match":1}`))["text"] != "silver lamp" {
		t.Fatal("stale match")
	}
	g.search(clone, silver, true, external)
	primarySearch(t, fresh, "silver lamp", 1)
	g.Expect(clone, 1, "commit\n", "cat-file", "-t", silver)
	g.Tip(clone, "main", deleted, 1)
	g.Clean(clone, 1)
	g.Origin(clone, root, 1)
	done := g.transfers(other, listOrigin(root, deleted))
	requestSync(t, fresh, "sync", "up_to_date")
	done()
	g.search(clone, deleted, false)
	primarySearch(t, fresh, "silver lamp", 0)
}

const initialGuide = "# Station\n\n## Lobby\nred bench\n"

// Only the initial search uses fixed documents. Each active source gets
// its actual pin. Delivery and all subsequent reads use the live checkout.
func priorSearch(t *testing.T, r *memory.Registry, query, path string, want int, docs ...guideInput) *memoryTurn {
	t.Helper()
	prior := r.Lookup("")
	if prior == nil || len(prior.Sources()) != len(docs) {
		t.Fatal("expected one input per active source")
	}
	inputs := guideInputs{}
	for i, src := range prior.Sources() {
		doc := docs[i]
		doc.revision = prior.Pins()[src].Revision()
		inputs[src] = doc
	}
	prior.FixtureReader(inputs)
	raw, err := json.Marshal(object{"query": query})
	if err != nil {
		t.Fatal(err)
	}
	reply := prior.Read(t.Context(), memoryQuery("memory_search", string(raw)))
	prior.FixtureReader(nil)
	turn := &memoryTurn{ctx: t.Context(), scope: &memoryScope{registry: r}, lookup: prior}
	if !turn.scope.valid() || !turn.verifyReply(t.Context(), reply) || reply["partial"] == true || len(prior.Hits()) != want || !turn.scope.valid() {
		t.Fatal(reply)
	}
	for i, hit := range prior.Hits() {
		if hit.Origin() != prior.Sources()[i] || hit.Path != path || hit.Version != inputs[hit.Origin()].revision {
			t.Fatal(hit)
		}
	}
	return turn
}

func initialGuideScope(t *testing.T, r *memory.Registry) *memoryTurn {
	t.Helper()
	r.Limits.Millis = 60000
	return priorSearch(t, r, "bench", "guide.md", 1, guideInput{body: initialGuide})
}

// Supply the two on-disk pointers that checkoutIdentity actually reads.
// LinkedRepository separately verifies discovery by Git itself.
func linkedPointer(t *testing.T, root, common string) {
	t.Helper()
	admin := filepath.Join(common, "worktrees", "other")
	if err := os.MkdirAll(admin, 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(admin, "commondir"), "../..\n")
	memoryWrite(t, filepath.Join(root, ".git"), "gitdir: "+filepath.ToSlash(admin)+"\n")
	dir, store := memory.FixtureCheckout(root)
	want, err := os.Stat(common)
	if err != nil || dir == nil || store == nil || os.SameFile(dir, store) || !os.SameFile(store, want) {
		t.Fatal("invalid worktree pointers", err)
	}
}
