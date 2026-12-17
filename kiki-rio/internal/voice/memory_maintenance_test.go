package voice

import (
	"context"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"testing/synctest"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
	bolt "go.etcd.io/bbolt"
)

func maintenanceFixture(t *testing.T) (*voiceService, memoryReference, string) {
	t.Helper()
	r, _ := changeFixture(t)
	s := &voiceService{ctx: t.Context(), memory: r, events: make(chan any, 4)}
	s.config.textModel = fixtureProposal
	ref := primaryReference(r.snapshot(s.ctx, ""))
	if ref.source == nil {
		t.Fatal("no writable Primary")
	}
	t.Cleanup(func() { s.maintenance.stop(); s.workers.Wait() })
	return s, ref, ref.source.Root
}

// Exercise admission, model requests and completion with explicit documents.
// CoalesceAndSync covers checkout, receipt and sync.
func maintenanceDecisionFixture(t *testing.T) (*voiceService, memoryReference, *proposalCapture) {
	t.Helper()
	ref := maintenancePin(t)
	ref.revision = ""
	s := &voiceService{ctx: t.Context(), memory: ref.source.registry, events: make(chan any, 4)}
	s.config.textModel = fixtureProposal
	capture := &proposalCapture{}
	s.config.maintenanceRun = capture.run
	t.Cleanup(func() { s.maintenance.stop(); s.workers.Wait() })
	return s, ref, capture
}

// Read only after receipt of the worker's completion event.
type proposalCapture struct {
	docs   []retainedPassage
	writes []memoryPatch
}

func (c *proposalCapture) documents(int) ([]retainedPassage, string) { return c.docs, observationPath }
func (c *proposalCapture) run(b *maintenanceBatch) (string, string) {
	patches, status := b.decision(maintenanceLimit-b.admissionCost, c.documents)
	if status != "" {
		return status, ""
	}
	c.writes = append(c.writes, patches...)
	return changeCommitted, "published"
}
func (c *proposalCapture) observation(t *testing.T) string {
	t.Helper()
	if len(c.writes) != 1 || c.writes[0].path != observationPath || c.writes[0].mode != "100644" {
		t.Fatalf("unexpected proposal: %+v", c.writes)
	}
	return string(c.writes[0].data)
}

func maintenanceDone(t *testing.T, s *voiceService, want string) maintenanceResult {
	t.Helper()
	r := (<-s.events).(maintenanceResult)
	s.finishMaintenance(r)
	if r.status != want {
		t.Fatalf("maintenance %q want %q", r.status, want)
	}
	return r
}

func observationArgs(topic, quote, retention string) string {
	b, _ := json.Marshal(object{"topic": topic, "quote": quote, "retention": retention, "status": "new"})
	return string(b)
}

func TestMaintenanceSelection(t *testing.T) {
	for _, tc := range []struct {
		topic, text, retention string
		ok                     bool
	}{
		{"설명", "난 설명은 짧을수록 좋더라", "durable", true},
		{"Kiki", "Kiki에서는 설정을 서버에 두기로 했어", "durable", true},
		{"párrafos", "Me resulta más fácil leer párrafos cortos", "durable", true},
		{"maratón", "Terminé mi primera maratón", "durable", true},
		{"설명", "이번만 설명을 짧게 해 줘", "temporary", false},
		{"feedback", "Please send feedback", "feedback", false},
		{"city", "Do not save my city", "declined", false},
		{"location", "Current location is Seoul", "transient", false},
	} {
		o, ok := generalObservation(tc.text, observationArgs(tc.topic, tc.text, tc.retention))
		if ok != tc.ok || ok && o.Quote != tc.text {
			t.Fatal(tc)
		}
	}
	if _, ok := generalObservation("Hello", observationArgs("home", "My home is Bonn", "durable")); ok {
		t.Fatal("accepted invented detail")
	}
	ref := maintenancePin(t)
	s := &voiceService{ctx: t.Context(), memory: ref.source.registry}
	t.Cleanup(func() { s.maintenance.stop(); s.workers.Wait() })
	s.pilot = &pilotTurn{generalExchange: 1, published: true, text: "Report an error"}
	g := &generation{generalExchange: 1, maintenanceRef: ref, memory: &memoryTurn{calls: 1}}
	if s.observeGeneral(g, observationArgs("error", s.pilot.text, "durable")) != "skipped" || s.maintenance.running != nil {
		t.Fatal("feedback became a candidate")
	}
}

func TestMaintenanceCoalesceAndSync(t *testing.T) {
	g := newGitRequests(t)
	base, seoul, projects, rome := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40), strings.Repeat("d", 40)
	s, ref := g.maintenanceService(base)
	root := ref.source.Root
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	entered, release := make(chan struct{}), make(chan struct{})
	ref.source.primary.checkpoint = func(step string) {
		if step == "maintenance" {
			select {
			case <-entered:
				return
			default:
				close(entered)
			}
			select {
			case <-release:
			case <-t.Context().Done():
			}
		}
	}
	first := observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}
	home := gitDocument{observationPath, strings.Repeat("2", 40), "- My home is Seoul\n"}
	g.observationCommit(ref, first, home, seoul, guide)
	if !s.scheduleObservation(ref, first, nil) {
		t.Fatal("not admitted")
	}
	<-entered
	if s.scheduleObservation(ref, observation{Topic: "home", Quote: first.Quote, Status: "confirmed"}, nil) || s.scheduleObservation(ref, first, nil) || s.scheduleObservation(ref, observation{Topic: "Seoul", Quote: first.Quote, Status: "new"}, nil) {
		t.Fatal("duplicate")
	}
	var batch []observation
	all := gitDocument{observationPath, strings.Repeat("3", 40), home.text}
	for i := 0; i < maintenanceNotes+1; i++ {
		topic := fmt.Sprintf("project %d", i)
		note := observation{Topic: topic, Quote: "We completed " + topic, Status: "new"}
		if i < maintenanceNotes {
			batch = append(batch, note)
			all.text += "- " + note.Quote + "\n"
		}
		if s.scheduleObservation(ref, note, nil) != (i < maintenanceNotes) {
			t.Fatal(i)
		}
	}
	close(release)
	result := maintenanceDone(t, s, changeCommitted)
	if !ref.valid() || s.maintenance.running != nil || len(s.maintenance.pending.notes) != 8 {
		t.Fatal("lost snapshot or batch")
	}

	g.check()
	g.expect(root, 1, "commit\n", "cat-file", "-t", seoul)
	next := primaryReference(s.memory.snapshot(t.Context(), ""))
	if next.revision != result.commit {
		t.Fatal("unexpected sync")
	}
	g.batchCommit(next, batch, all, projects, home, guide)
	s.resumeMaintenance(next)
	maintenanceDone(t, s, changeCommitted)
	g.check()
	g.expect(root, 1, "commit\n", "cat-file", "-t", projects)
	next = primaryReference(s.memory.snapshot(t.Context(), ""))
	s.resumeMaintenance(next)
	if s.maintenance.running != nil {
		t.Fatal("self-trigger")
	}
	if next.revision != projects {
		t.Fatal("lost coalesced save")
	}
	g.tip(root, "main", projects, 2)
	g.recentDocuments(next, all, guide)
	if !s.scheduleObservation(next, observation{Topic: "home", Quote: "My home is Rome", Status: "new"}, nil) {
		t.Fatal("new evidence blocked")
	}
	maintenanceDone(t, s, changeClarify)
	if s.maintenance.conflict != next {
		t.Fatal("missing clarification")
	}
	g.check()
	s.config.textModel = matchFact()
	update := observation{Topic: "home", Quote: "My home is Rome", Status: "confirmed"}
	revised := gitDocument{observationPath, strings.Repeat("4", 40), strings.Replace(all.text, "Seoul", "Rome", 1)}
	g.observationCommit(next, update, revised, rome, all, guide)
	if !s.scheduleObservation(next, update, nil) {
		t.Fatal("update blocked")
	}
	maintenanceDone(t, s, changeCommitted)
	if len(s.maintenance.conflicts) != 0 || ref.source.baseline.Load().commit != rome {
		t.Fatal("update not published")
	}
}

func TestMaintenanceActivity(t *testing.T) {
	t.Parallel()
	s, ref, capture := maintenanceDecisionFixture(t)
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	a := &clientActivity{definition: &clientActivityDefinition{activityDefinition: activityDefinition{id: "practice"}}, ctx: ctx}
	s.observeOutcome(ref, a, "garden_check", "Inspect the garden")
	if s.maintenance.running != nil {
		t.Fatal("activity without retention")
	}
	s.memory.RetainActivityOutcomes = []string{"practice"}
	s.observeOutcome(ref, a, "garden_check", "Inspect the garden")
	if s.maintenance.running == nil {
		t.Fatal("allowed activity skipped")
	}
	maintenanceDone(t, s, changeCommitted)
	if !strings.Contains(capture.observation(t), "Completed a garden inspection during practice") {
		t.Fatal("missing experience")
	}
}

func (g *gitRequests) maintenanceService(base string) (*voiceService, memoryReference) {
	t := g.t
	t.Helper()
	s := &voiceService{ctx: t.Context(), memory: g.primary(base), events: make(chan any, 4)}
	s.config.textModel = fixtureProposal
	t.Cleanup(func() { s.maintenance.stop(); s.workers.Wait() })
	g.expect(s.memory.Sources[0].Root, 1, "commit\n", "cat-file", "-t", base)
	ref := primaryReference(s.memory.snapshot(s.ctx, ""))
	if ref.revision != base {
		t.Fatal("missing maintenance pin")
	}
	return s, ref
}

func TestMaintenanceLateWork(t *testing.T) {
	t.Parallel()
	for _, kind := range []string{"correct", "forget", "revoke", "end"} {
		t.Run(kind, func(t *testing.T) {
			g := newGitRequests(t)
			base, head := strings.Repeat("a", 40), strings.Repeat("a", 40)
			s, ref := g.maintenanceService(base)
			entered, release := make(chan struct{}), make(chan struct{})
			ref.source.primary.checkpoint = func(step string) {
				if step == "maintenance" {
					close(entered)
					select {
					case <-release:
					case <-t.Context().Done():
					}
				}
			}
			ctx, cancel := context.WithCancel(t.Context())
			defer cancel()
			if !s.scheduleObservation(ref, observation{Topic: "bench", Quote: "red bench", Status: "new"}, ctx) {
				t.Fatal("not admitted")
			}
			<-entered
			switch kind {
			case "end":
				cancel()
				// The activity forwards cancellation through context.AfterFunc.
				// Keep the worker at its checkpoint until the batch observes it.
				batch := s.maintenance.running.ctx
				<-batch.Done()
				if batch.Err() != context.Canceled {
					t.Errorf("activity did not cancel maintenance: %v", batch.Err())
				}
			case "revoke":
				s.memory.Retire()
			default:
				head = strings.Repeat("b", 40)
				g.changeGuide(s.memory, "priority", kind, base, head)
			}
			g.tip(ref.source.Root, "main", head, 1)
			close(release)
			maintenanceDone(t, s, changeHeld)
			if ref.source.baseline.Load().commit != head {
				t.Fatal("late publication")
			}
		})
	}
}

func TestMaintenanceOptOut(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	s, ref := g.maintenanceService(base)
	root := ref.source.Root
	raw, _ := json.Marshal(object{"sources": s.memory.Sources, "disable_maintenance": true})
	memoryWrite(t, s.memory.Path(), string(raw))
	r := g.openSources(s.memory.Path(), map[string]string{ref.source.ID: base})
	g.expect(root, 2, "commit\n", "cat-file", "-t", base)
	s.memory = r
	if primaryReference(r.snapshot(t.Context(), "")).source != nil || s.scheduleObservation(ref, observation{}, nil) {
		t.Fatal("opt-out ignored")
	}
	j := admittedJob(t, r, "explicit")
	note := gitDocument{"memories/" + j.id + ".md", strings.Repeat("2", 40), "Blue boat\n"}
	g.publication(j, memoryEdit{Action: "add", Text: "Blue boat"}, gitDocument{}, note, next, "")
	if got := j.apply(t.Context(), addNote); got != changeCommitted {
		t.Fatal(got)
	}
}

// Decision tests use a live registration with stable directory identities.
// An unborn Primary also supports snapshot admission without a Git object.
func maintenancePin(t *testing.T) memoryReference {
	t.Helper()
	r := decisionRegistry(t, &memorySource{SourceRef: &sources.SourceRef{ID: "personal", Root: t.TempDir(), Kind: "primary", Branch: "main", Permission: "read_write"}})
	p := r.Sources[0]
	ref := memoryReference{source: p, branch: p.Branch, repository: "local", revision: "before"}
	if !ref.valid() || !p.writeBound() {
		t.Fatal("missing live registration")
	}
	return ref
}

func TestMaintenanceWriteGrant(t *testing.T) {
	ref := maintenancePin(t)
	p := ref.source
	m := p.registry.lookupAt("", memorySnapshot{p: ref})
	if m.changeJob("op", "first") == nil {
		t.Fatal("missing initial grant")
	}
	p.Permission = "read_only"
	s := &voiceService{ctx: t.Context(), memory: p.registry}
	if !ref.valid() || m.changeJob("op", "second") != nil || s.scheduleObservation(ref, observation{Topic: "home", Quote: "Paris"}, nil) {
		t.Fatal("read-only pin retained write access")
	}
}

func TestMaintenanceSnapshotDecisions(t *testing.T) {
	for _, tc := range []struct {
		name, revision string
		replace        bool
		want           int
	}{
		{"confirmed", "expected", false, 2},
		{"external", "other", false, 1},
		{"replacement", "expected", true, 0},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ref := maintenancePin(t)
			s := &voiceService{ctx: t.Context(), memory: ref.source.registry}
			m := &s.maintenance
			t.Cleanup(m.stop)
			s.resumeMaintenance(ref)
			m.conflict, m.conflicts = ref, map[string]string{"home": "Paris or Rome?"}
			m.awaiting, m.recovery = "expected", "job"
			m.uncertainUntil = time.Now().Add(30 * time.Second)
			m.pending = s.newBatch(ref, s.ctx, m.uncertainUntil)
			m.pending.pins = []memoryReference{ref, ref}
			m.pending.notes = []observation{{Topic: "home", Status: "confirmed"}, {Topic: "park", Status: "new"}}
			m.pending.general = 2
			next := ref
			next.revision = tc.revision
			if tc.replace {
				next.repository = "replacement"
			}
			s.reconcileSnapshot(next, false)
			if m.awaiting != "" || m.seenAt != next {
				t.Fatal("snapshot not reconciled")
			}
			if tc.want == 2 {
				if m.conflict != next || m.conflicts["home"] == "" || m.recovery != "job" {
					t.Fatal("lost confirmed recovery")
				}
			} else if m.recovery != "" || len(m.conflicts) != 0 {
				t.Fatal("stale conflict or recovery")
			}
			if tc.want == 0 {
				if m.pending != nil {
					t.Fatal("pending evidence crossed registrations")
				}
			} else if m.pending == nil || m.pending.ref != next || len(m.pending.notes) != tc.want || m.pending.notes[tc.want-1].Topic != "park" {
				t.Fatal("incorrect evidence retained")
			}
		})
	}
}

func TestMaintenanceDeadline(t *testing.T) {
	ref := maintenancePin(t)
	synctest.Test(t, func(t *testing.T) {
		s := &voiceService{ctx: t.Context(), memory: ref.source.registry, events: make(chan any, 1)}
		s.maintenance.seenAt = ref
		s.maintenance.seen = map[string]bool{}
		s.maintenance.awaiting = "awaiting-sync"
		if !s.scheduleObservation(ref, observation{Topic: "city", Quote: "City", Status: "new"}, nil) {
			t.Fatal("not queued")
		}
		b := (<-s.events).(*maintenanceBatch)
		if b.ctx.Err() != context.DeadlineExceeded {
			t.Fatal("missing expiry")
		}
		if got, _ := b.run(); got != changeHeld {
			t.Fatal(got)
		}
	})
}

func TestMaintenanceConcurrentVoiceAndPrivateTask(t *testing.T) {
	for _, late := range []bool{false, true} {
		t.Run(fmt.Sprint("late=", late), func(t *testing.T) { maintenanceVoice(t, late, false) })
	}
}
func TestMaintenanceObservationThenLookup(t *testing.T) {
	maintenanceVoice(t, false, true)
}

func checkObservationTools(t *testing.T, tools []any, clock string) {
	t.Helper()
	want := map[string]bool{"memory_list": true, "memory_search": true, "memory_read": true}
	if clock != "" {
		want[clock] = true
	}
	for _, tool := range tools {
		name := tool.(object)["name"].(string)
		if !want[name] {
			t.Fatal("unexpected tool", name)
		}
		delete(want, name)
	}
	if len(want) != 0 {
		t.Fatal("missing tools", want)
	}
}

func maintenanceVoice(t *testing.T, late, lookup bool) {
	// Hold the worker before it can issue any publication request.
	// The independent conversation must finish on the admitted pin.
	var r *memoryRegistry
	var capture *proposalCapture
	var g *gitRequests
	var ref memoryReference
	base, next := strings.Repeat("a", 40), strings.Repeat("c", 40)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	if lookup {
		g = newGitRequests(t)
		r = g.primary(base)
		root := r.Sources[0].Root
		g.expect(root, 3, "commit\n", "cat-file", "-t", base)
		ref = primaryReference(r.snapshot(t.Context(), ""))
		g.enumerate(root, base, true, guide)
		g.read(root, base, guide)
	} else {
		r = maintenancePin(t).source.registry
		capture = &proposalCapture{docs: []retainedPassage{{Path: "guide.md", Markdown: initialGuide, mode: "100644"}}}
	}
	steps, release := make(chan string, 2), make(chan struct{})
	private := newPrivateTaskEvents()
	f := newRealtimeTransportFixture(t, privateTaskFixtureListener, nil, func(cfg *serviceConfig) {
		cfg.fixtureMemory = r
		if capture != nil {
			cfg.maintenanceRun = capture.run
		}
		private.install(cfg)
		cfg.textModel = func(_ context.Context, r textRequest) (object, error) {
			if len(r.messages) == 1 && strings.Contains(r.messages[0].Text, "red bench") && len(r.tools) == 1 {
				return fixtureProposal(context.Background(), r)
			}
			if len(r.messages) != 1 || r.messages[0].Text != "My home is Seoul" || len(r.tools) > 0 {
				return nil, errTextInvalid
			}
			return retentionAnswer("retain"), nil
		}
		cfg.privateTaskModel = func(context.Context, string, string) (string, error) { return "private garden", nil }
		cfg.maintenanceCheckpoint = func(step string) {
			steps <- step
			if step == "running" {
				select {
				case <-release:
				case <-t.Context().Done():
				}
			}
		}
	}, realtimeTestTransport{eventDriven: true})
	p, snap := capabilityPeer(t, f.ln)
	expectSharedFrame(p, "conversation_ready", snap, "0")
	p.read("capability_availability")
	if !late {
		if reply := publishClock(p, 11, true); reply["result"] != "ok" {
			t.Fatal(reply)
		}
		p.read("capability_availability")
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
	p.reply(5)
	response := f.wsCommand("response.create")["response"].(object)
	offered := false
	for _, tool := range response["tools"].([]any) {
		if tool.(object)["name"] == "memory_observe" {
			offered = true
		}
	}
	if !offered {
		t.Fatal("no observation tool")
	}
	const quote = "My home is Seoul"
	final := func() {
		speech := quote + " What time is it?"
		if lookup {
			speech = quote + ". What color was the bench?"
		}
		f.provider(pilotFinal("pilot-1", speech))
		if event := readBaseFixture(p, "conversation_event")["event"].(object); event["text"] != speech {
			t.Fatal(event)
		}
	}
	if !late {
		final()
	}
	f.provider(object{"type": "response.created", "response": object{"id": "observation", "metadata": response["metadata"]}})
	f.provider(object{"type": "response.done", "response": object{"id": "observation", "status": "completed", "output": []object{{"id": "item", "type": "function_call", "status": "completed", "call_id": "call", "name": "memory_observe", "arguments": observationArgs("home", quote, "durable")}}}})
	item := f.wsCommand("conversation.item.create")["item"].(object)
	if late {
		next := f.wsCommand("response.create")["response"].(object)
		f.provider(object{"type": "response.created", "response": object{"id": "reply", "metadata": next["metadata"]}})
		f.provider(object{"type": "response.done", "response": object{"id": "reply", "status": "completed", "output": []object{}}})
		p.status(op, false, false)
		final()
	} else if !strings.Contains(item["output"].(string), "queued") {
		t.Fatal(item)
	}
	if <-steps != "running" {
		t.Fatal("worker did not start")
	}
	// Both the conversational reply and a separate session-private exchange
	// must finish their dispatch while the publication worker is suspended.
	if lookup {
		pin := base
		for i, name := range []string{"memory_search", "memory_read"} {
			next := f.wsCommand("response.create")["response"].(object)
			tools, _ := next["tools"].([]any)
			args := `{"match":1}`
			if i == 0 {
				checkObservationTools(t, withoutRealTimerTools(tools), deviceClockCapability)
				args = `{"query":"bench"}`
			} else {
				checkObservationTools(t, tools, "")
			}
			f.provider(object{"type": "response.created", "response": object{"id": name, "metadata": next["metadata"]}})
			f.provider(object{"type": "response.done", "response": object{"id": name, "status": "completed", "output": []object{{"id": name + "-item", "type": "function_call", "status": "completed", "call_id": name + "-call", "name": name, "arguments": args}}}})
			output := f.wsCommand("conversation.item.create")["item"].(object)["output"].(string)
			if !strings.Contains(output, pin) || i == 1 && !strings.Contains(output, "red bench") {
				t.Fatal(output)
			}
		}
		maintenanceAnswer(t, f, p, pcm, "The bench was red.")
		p.status(op, false, false)
	} else if !late {
		next := f.wsCommand("response.create")["response"].(object)
		tools, _ := next["tools"].([]any)
		tools = withoutRealTimerTools(tools)
		checkObservationTools(t, tools, deviceClockCapability)
		f.provider(object{"type": "response.created", "response": object{"id": "clock", "metadata": next["metadata"]}})
		f.provider(clockTerminal("clock"))
		invoke := p.read("capability_invoke")
		if invoke["capability_id"] != deviceClockCapability {
			t.Fatal(invoke)
		}
		p.send(object{"type": capabilityResult, "conversation_id": invoke["conversation_id"], "call_id": invoke["call_id"], "provider_id": invoke["provider_id"], "publication_id": invoke["publication_id"], "result": "executed", "output": object{"local_time": "2026-01-01T14:00:00Z"}})
		expectSharedEvent(p, "conversation_event", snap, "3", "outcome")
		if reply := f.wsCommand("conversation.item.create")["item"].(object); !strings.Contains(fmt.Sprint(reply["output"]), "14:00:00") {
			t.Fatal(reply)
		}
		maintenanceAnswer(t, f, p, pcm, "It is 2 pm.")
		p.status(op, false, false)
	}
	other := attachPrivateTaskFixture(t, f.ln, true)
	other.expect("submit", 1, privateTaskPayload("secret", 5000), "pending")
	if n := <-private.released; n.status != "completed" {
		t.Fatal(n)
	}
	if reply := other.expect("status", 1, nil, "completed"); reply["text"] != "private garden" {
		t.Fatal(reply)
	}
	select {
	case step := <-steps:
		t.Fatalf("worker advanced before release: %s", step)
	default:
	}
	if lookup {
		g.check()
		note := observation{Topic: "home", Quote: quote, Status: "new"}
		g.observationCommit(ref, note, gitDocument{observationPath, strings.Repeat("2", 40), "- My home is Seoul\n"}, next, guide)
	}
	close(release)
	if status := <-steps; status != changeCommitted {
		t.Fatal(status)
	}
	if capture != nil {
		if doc := capture.observation(t); doc != "- My home is Seoul\n" {
			t.Fatal(doc)
		}
		return
	}
	g.check()
	if got := r.Sources[0].baseline.Load().commit; got != next {
		t.Fatal("observation not adopted", got)
	}
}

func maintenanceAnswer(t *testing.T, f *realtimeFixture, p peer, pcm []byte, answer string) {
	t.Helper()
	next := f.wsCommand("response.create")["response"].(object)
	f.provider(object{"type": "response.created", "response": object{"id": "answer", "metadata": next["metadata"]}})
	f.provider(responsePCM("answer", pcm))
	audio := readBaseFixture(p, "output_audio")
	final := responseTerminal("answer")
	final["response"].(object)["output"].([]object)[0]["content"].([]object)[0]["transcript"] = answer
	f.provider(responsePartDone("answer"))
	f.provider(final)
	if done := readBaseFixture(p, "output_done"); done["output_id"] != audio["output_id"] {
		t.Fatal(done)
	}
	if event := readBaseFixture(p, "conversation_event")["event"].(object); event["text"] != answer {
		t.Fatal(event)
	}
	p.send(object{"type": "playback", "operation_id": audio["operation_id"], "output_id": audio["output_id"], "played_samples": len(pcm) / 2, "state": "complete"})
}

func TestMaintenanceRegisteredClock(t *testing.T) {
	r := maintenancePin(t).source.registry
	f := newRealtimeTransportFixture(t, settingsFixture, nil, func(c *serviceConfig) { c.fixtureMemory = r; c.textModel = fixtureProposal }, realtimeTestTransport{eventDriven: true})
	p, conversation := basePeer(t, f.ln, baseGeneralFeature, generalFeature, capabilityFeature)
	p.send(object{"type": capabilityPublish, "context": object{}, "request_id": 20, "capabilities": []object{{"id": deviceClockCapability, "readOnly": true, "tool": deviceClockTool}}})
	if published := readBaseFixture(p, "capability_publish_reply"); published["result"] != "ok" {
		t.Fatal(published)
	}
	def := baseDefinitionFixture("", "", object{"name": "workshop_clock", "description": "Read the device clock", "primitive": "device_clock"})
	baseRequest(p, conversation, 2, "register", "ok", object{"definition": def})
	p.send(object{"type": "media_ready", "request_id": 3, "ready": true})
	readBaseFixture(p, "reply")
	p.send(object{"type": "start", "request_id": 4})
	op := readBaseFixture(p, "reply")["operation_id"]
	f.watch(f.peers)
	pcm := testPCM(4, 1)
	p.send(object{"type": "utterance_start", "request_id": 5, "operation_id": op, "utterance_id": 1, "interruption": object{"kind": "none"}})
	readBaseFixture(p, "base_definition_admission")
	readBaseFixture(p, "reply")
	sendInputFrame(p, op, 1, 0, pcm)
	endInput(p, op, 6, 1, 4)
	f.wsCommand("input_audio_buffer.append")
	f.wsCommand("session.update")
	f.wsCommand("input_audio_buffer.commit")
	f.provider(f.committed("base-pilot"))
	first := f.wsCommand("response.create")["response"].(object)
	f.provider(object{"type": "response.created", "response": object{"id": "observe", "metadata": first["metadata"]}})
	f.provider(pilotFinal("base-pilot", "I love tea. What time is it?"))
	call := func(id, name, args string) {
		f.provider(object{"type": "response.done", "response": object{"id": id, "status": "completed", "output": []object{{"id": id + "-item", "type": "function_call", "status": "completed", "call_id": id + "-call", "name": name, "arguments": args}}}})
	}
	call("observe", "memory_observe", observationArgs("tea", "I love tea", "temporary"))
	f.wsCommand("conversation.item.create")
	next := f.wsCommand("response.create")["response"].(object)
	checkObservationTools(t, next["tools"].([]any), "workshop_clock")
	f.provider(object{"type": "response.created", "response": object{"id": "clock", "metadata": next["metadata"]}})
	call("clock", "workshop_clock", "{}")
	invoke := readBaseFixture(p, "capability_invoke")
	p.send(object{"type": capabilityResult, "conversation_id": conversation, "call_id": invoke["call_id"], "provider_id": invoke["provider_id"], "publication_id": invoke["publication_id"], "result": "executed", "output": object{"local_time": "2026-01-01T14:00:00Z"}})
	if reply := f.wsCommand("conversation.item.create")["item"].(object); !strings.Contains(fmt.Sprint(reply["output"]), "14:00:00") {
		t.Fatal(reply)
	}
	maintenanceAnswer(t, f, p, pcm, "It is 2 pm.")
}

func TestMaintenanceRecovery(t *testing.T) {
	t.Parallel()
	for _, checkpoint := range []string{"journaled", "dispatch"} {
		t.Run(checkpoint, func(t *testing.T) {
			parallelGitTest(t)
			testMaintenanceRecovery(t, checkpoint)
		})
	}
}
func testMaintenanceRecovery(t *testing.T, checkpoint string) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("c", 40)
	s, ref := g.maintenanceService(base)
	root := ref.source.Root
	reached := false
	ctx, cancel := context.WithCancel(s.ctx)
	defer cancel()
	ref.source.primary.checkpoint = func(step string) {
		if step == checkpoint {
			reached = true
			g.check()
			cancel()
			// run rechecks the tip after evaluate. CommandContext rejects
			// this start before a process exists on the canceled context.
			g.expect(root, 1, "", "for-each-ref", "--count=1", "--sort=refname", "--format=%(refname) %(objectname)", "refs/heads/main").startErr = ctx.Err()
		}
	}
	b := maintenanceBatch{ctx: ctx, ref: ref, model: s.config.textModel, notes: []observation{{Topic: "home", Quote: "My home is Seoul", Status: "new"}}}
	after := gitDocument{observationPath, strings.Repeat("2", 40), "- My home is Seoul\n"}
	c := g.batchCandidate(ref, b.notes, after, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
	// No automatic pin, merge or transfer may occur after cancellation.
	g.tip(root, "main", base, 3)
	g.clean(root, 1)
	g.stagedIndex(root, c, after, next)
	if checkpoint == "dispatch" {
		g.tip(root, "main", base, 2)
		g.clean(root, 1)
	}
	if status, _ := b.run(); status != changeHeld {
		t.Fatal(status)
	}
	if !reached {
		t.Fatal("missed cancellation checkpoint")
	}
	g.check()
	db, err := ref.source.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	var pending int
	err = db.View(func(tx *bolt.Tx) error {
		if b := tx.Bucket([]byte("pending-publications")); b != nil {
			pending = b.Stats().KeyN
		}
		return nil
	})
	db.Close()
	if err != nil || pending != 0 {
		t.Fatal("unsent proposal remains indexed", pending, err)
	}
	if err := ref.source.advanceRecoveryGeneration(newConversationID()); err != nil {
		t.Fatal(err)
	}
	restarted := g.openSources(s.memory.Path(), map[string]string{ref.source.ID: base})
	if restarted.Sources[0].baseline.Load().commit != ref.revision {
		t.Fatal("recovered expired work")
	}
	b.ctx = s.ctx
	if status, _ := b.run(); status != changeHeld {
		t.Fatal("regenerated stale job", status)
	}
}

func TestMaintenanceUnconfirmedActivity(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	s, ref := g.maintenanceService(base)
	root := ref.source.Root
	ctx, cancel := context.WithCancel(s.ctx)
	defer cancel()
	ref.source.primary.checkpoint = func(step string) {
		if step == "committed" {
			cancel()
		}
	}
	first := observation{Topic: "garden", Quote: "garden completed", Status: "new"}
	second := observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	garden := gitDocument{observationPath, strings.Repeat("2", 40), "- Completed a garden inspection during practice\n"}
	g.observationCommit(ref, first, garden, next, guide)
	s.scheduleObservation(ref, first, ctx)
	s.scheduleObservation(ref, second, nil)
	r := maintenanceDone(t, s, changeCommitted)
	if r.commit == "" || s.maintenance.pending == nil || s.maintenance.running != nil {
		t.Fatal("lost independent evidence before sync")
	}

	g.expect(root, 1, "commit\n", "cat-file", "-t", next)
	current := primaryReference(s.memory.snapshot(s.ctx, ""))
	saved := strings.Repeat("c", 40)
	g.observationCommit(current, second, gitDocument{observationPath, strings.Repeat("3", 40), garden.text + "- My home is Seoul\n"}, saved, garden, guide)
	s.resumeMaintenance(current)
	if s.maintenance.running == nil {
		t.Fatal("no receipt reconciliation")
	}
	maintenanceDone(t, s, changeCommitted)
	if ref.source.baseline.Load().commit != saved {
		t.Fatal("missing independent observation")
	}
}

func TestMaintenanceShortAnswer(t *testing.T) {
	t.Parallel()
	s, ref, _ := maintenanceDecisionFixture(t)
	s.resumeMaintenance(ref)
	s.maintenance.conflict = ref
	s.maintenance.conflicts = map[string]string{"home": "Rome or Paris?"}
	s.config.textModel = func(_ context.Context, r textRequest) (object, error) {
		if !strings.Contains(r.messages[0].Text, "Rome") {
			return nil, errTextInvalid
		}
		return retentionAnswer(`{"changes":[{"document":-1,"markdown":"- My home is Rome\n","evidence":[1]}]}`), nil
	}
	s.pilot = &pilotTurn{published: true, text: "Rome", generalExchange: 1}
	raw := `{"topic":"home","quote":"Rome","summary":"My home is Rome","status":"confirmed","retention":"durable"}`
	if s.observeGeneral(&generation{generalExchange: 1, maintenanceRef: ref}, raw) != "queued" {
		t.Fatal("missed short answer")
	}
	if s.maintenance.running == nil {
		t.Fatal("dropped answer")
	}
	maintenanceDone(t, s, changeCommitted)
}

func TestMaintenanceExternalEdit(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	s, ref := g.maintenanceService(base)
	root := ref.source.Root
	if err := os.Mkdir(filepath.Join(root, "memories"), 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(root, observationPath), "- I moved to Paris.\n")
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	g.tip(root, "main", next, 1)
	if got := primaryReference(s.memory.snapshot(s.ctx, "")); got.revision != ref.revision {
		t.Fatal("external advance adopted")
	}
	if status, _ := (&maintenanceBatch{ctx: s.ctx, ref: ref}).run(); status != changeHeld {
		t.Fatal("stale work", status)
	}
	g.acceptExternal(s.memory, base, next)
	g.expect(root, 1, "commit\n", "cat-file", "-t", next)
	current := primaryReference(s.memory.snapshot(s.ctx, ""))
	b := maintenanceBatch{ctx: s.ctx, ref: current, notes: []observation{{Topic: "home", Quote: "My home is Seoul", Status: "new"}}, model: func(_ context.Context, r textRequest) (object, error) {
		return retentionAnswer(`{"questions":[{"item":1,"question":"Which city is home?"}]}`), nil
	}}
	g.tip(root, "main", next, 2)
	g.recentDocuments(current, gitDocument{observationPath, strings.Repeat("1", 40), "- I moved to Paris.\n"}, gitDocument{"guide.md", strings.Repeat("2", 40), initialGuide})
	if status, _ := b.run(); status != changeClarify || ref.source.baseline.Load().commit != next {
		t.Fatal(status)
	}
}

func TestMaintenanceDedupCapacity(t *testing.T) {
	t.Parallel()
	s, ref, _ := maintenanceDecisionFixture(t)
	s.resumeMaintenance(ref)
	prior := observation{Topic: "work", Quote: "We designed a garden", Status: "new"}
	s.maintenance.seen[evidenceKey(ref, prior, nil)] = true
	for i := range 64 {
		s.maintenance.seen[fmt.Sprint(i)] = true
	}
	fresh := observation{Topic: "park", Quote: "I designed the park", Status: "new"}
	if !s.scheduleObservation(ref, fresh, nil) || s.scheduleObservation(ref, fresh, nil) || s.scheduleObservation(ref, prior, nil) {
		t.Fatal("lost admission or duplicate")
	}
	maintenanceDone(t, s, changeCommitted)
}

func TestMaintenanceStoredChoice(t *testing.T) {
	t.Parallel()
	s, ref, capture := maintenanceDecisionFixture(t)
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}, nil)
	maintenanceDone(t, s, changeCommitted)

	doc := capture.observation(t)
	if doc != "- My home is Seoul\n" {
		t.Fatal(doc)
	}
	capture.docs = []retainedPassage{{Path: observationPath, Markdown: doc, mode: "100644"}}
	next := ref
	next.revision = "published"
	s.scheduleObservation(next, observation{Topic: "home", Quote: "My home is Rome", Status: "new"}, nil)
	maintenanceDone(t, s, changeClarify)
	if !s.scheduleObservation(next, observation{Topic: "home", Quote: "My home is Seoul", Status: "confirmed"}, nil) {
		t.Fatal("blocked choice")
	}
	maintenanceDone(t, s, "unchanged")
	if s.maintenance.clarification() != "" || len(capture.writes) != 1 {
		t.Fatal("unresolved choice")
	}
}
func TestMaintenanceExternalSync(t *testing.T) {
	g := newGitRequests(t)
	base, stored, external, final := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40), strings.Repeat("d", 40)
	s, ref := g.maintenanceService(base)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	first := observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}
	g.observationCommit(ref, first, gitDocument{observationPath, strings.Repeat("2", 40), "- My home is Seoul\n"}, stored, guide)
	if !s.scheduleObservation(ref, first, nil) {
		t.Fatal("home not admitted")
	}
	s.config.textModel = func(_ context.Context, r textRequest) (object, error) {
		if len(r.messages) != 1 || !strings.Contains(r.messages[0].Text, "Paris") || !strings.Contains(r.messages[0].Text, "park") {
			return nil, errTextInvalid
		}
		return fixtureProposal(context.Background(), r)
	}
	garden := observation{Topic: "garden", Quote: "I designed the garden", Status: "new"}
	if !s.scheduleObservation(ref, garden, nil) {
		t.Fatal("garden not admitted")
	}
	result := (<-s.events).(maintenanceResult)
	if result.status != changeCommitted {
		t.Fatal(result.status)
	}
	root := ref.source.Root

	g.check()
	g.expect(root, 1, "commit\n", "cat-file", "-t", stored)
	s.resumeMaintenance(primaryReference(s.memory.snapshot(s.ctx, "")))
	g.acceptExternal(s.memory, stored, external)
	g.expect(root, 1, "commit\n", "cat-file", "-t", external)
	next := primaryReference(s.memory.snapshot(s.ctx, ""))
	s.resumeMaintenance(next)
	park := observation{Topic: "park", Quote: "I designed the park", Status: "new"}
	paris := gitDocument{observationPath, strings.Repeat("3", 40), "- My **home** is Paris\n"}
	updated := gitDocument{observationPath, strings.Repeat("4", 40), paris.text + "- I designed the garden\n- I designed the park\n"}
	g.batchCommit(next, []observation{garden, park}, updated, final, paris, guide)
	if !s.scheduleObservation(next, park, nil) {
		t.Fatal("rejected current evidence")
	}
	s.finishMaintenance(result)
	if s.maintenance.running == nil {
		t.Fatal("lost current evidence")
	}
	maintenanceDone(t, s, changeCommitted)
	if ref.source.baseline.Load().commit != final {
		t.Fatal("lost current evidence")
	}
}

// Controlled model output for the scheduler and publication tests.
func fixtureProposal(_ context.Context, r textRequest) (object, error) {
	if len(r.tools) != 1 || r.tools[0]["name"] != "propose_changes" {
		return nil, errTextInvalid
	}
	var in struct {
		Documents []retainedPassage
		Evidence  []struct {
			Index int
			observation
		}
		Questions map[string]string
		Activity  bool
	}
	if json.Unmarshal([]byte(r.messages[0].Text), &in) != nil || len(in.Evidence) == 0 {
		return nil, errTextInvalid
	}
	target, body := -1, ""
	for i, d := range in.Documents {
		if d.Path == observationPath {
			target, body = i+1, d.Markdown
		}
	}
	if in.Activity {
		if strings.Contains(in.Evidence[0].Quote, "flower_check") {
			return retentionAnswer(`{"changes":[{"document":-1,"markdown":"Completed the flower check during practice.\n","evidence":[1]}]}`), nil
		}
		return retentionAnswer(`{"changes":[{"document":-1,"markdown":"- Completed a garden inspection during practice\n","evidence":[1]}]}`), nil
	}
	if len(in.Evidence) == 5 {
		return retentionAnswer(`{"questions":[{"item":1,"question":"home A or B?"},{"item":3,"question":"work C or D?"}],"changes":[{"document":-1,"markdown":"- game E\n","evidence":[5]}]}`), nil
	}
	if in.Questions["home"] != "" && in.Evidence[0].Status == "new" {
		return retentionAnswer(`{"questions":[{"item":1,"question":"Which home?"}]}`), nil
	}
	if strings.Contains(body, "My home is Seoul") {
		switch in.Evidence[0].Quote {
		case "My home is Rome":
			if len(in.Evidence) == 2 {
				return retentionAnswer(`{"questions":[{"item":1,"question":"Seoul or Rome?"}],"changes":[{"document":1,"markdown":"- My home is Seoul\n- Our project won\n","evidence":[2]}]}`), nil
			}
			return retentionAnswer(`{"questions":[{"item":1,"question":"Seoul or Rome?"}]}`), nil
		case "My home is Seoul":
			return retentionAnswer(`{"unchanged":[1]}`), nil
		}
	}
	var ids []int
	for i, o := range in.Evidence {
		if o.Index != i+1 {
			return nil, errTextInvalid
		}
		ids = append(ids, o.Index)
		value := o.Quote
		if o.Summary != "" {
			value = o.Summary
		}
		body += "- " + value + "\n"
	}
	raw, _ := json.Marshal(object{"changes": []object{{"document": target, "evidence": ids, "markdown": body}}})
	return retentionAnswer(string(raw)), nil
}

func matchFact() textModel {
	return func(_ context.Context, r textRequest) (object, error) {
		if len(r.messages) != 1 || !strings.Contains(r.messages[0].Text, "My home is Seoul") || len(r.tools) != 1 {
			return nil, errTextInvalid
		}
		return retentionAnswer(`{"changes":[{"document":1,"markdown":"- My home is Rome\n- We completed project 0\n- We completed project 1\n- We completed project 2\n- We completed project 3\n- We completed project 4\n- We completed project 5\n- We completed project 6\n- We completed project 7\n","evidence":[1]}]}`), nil
	}
}
func retentionAnswer(answer string) object {
	if strings.HasPrefix(answer, "{") {
		payload := object{"changes": []any{}, "questions": []any{}, "unchanged": []any{}}
		if json.Unmarshal([]byte(answer), &payload) == nil {
			data, _ := json.Marshal(payload)
			answer = string(data)
		}
		return textTerminal(object{"type": "function_call", "name": "propose_changes", "call_id": "plan", "arguments": answer})
	}
	return textTerminal(object{"type": "message", "id": "check", "role": "assistant", "content": []any{object{"type": "output_text", "text": answer}}})
}

func TestMaintenanceRefusedTurn(t *testing.T) {
	ref := maintenancePin(t)
	s := &voiceService{ctx: t.Context(), memory: ref.source.registry, events: make(chan any, 4)}
	t.Cleanup(func() { s.maintenance.stop(); s.workers.Wait() })
	for _, reason := range []string{"declined", "feedback", "transient", "private"} {
		s.pilot = &pilotTurn{generalExchange: 1, published: true, text: "I work on Apollo. Do not retain that."}
		if s.observeGeneral(&generation{generalExchange: 1, maintenanceRef: ref}, observationArgs("job", "I work on Apollo", reason)) != "skipped" || s.maintenance.running != nil || s.maintenance.pending != nil {
			t.Fatal(reason)
		}
	}
	if len(s.events) != 0 {
		t.Fatal("retained refusal")
	}
}

func TestMaintenanceMixedSpeech(t *testing.T) {
	t.Parallel()
	s, ref, capture := maintenanceDecisionFixture(t)
	entered, release := make(chan struct{}), make(chan struct{})
	s.config.textModel = func(ctx context.Context, r textRequest) (object, error) {
		if !strings.Contains(r.messages[0].Text, "Espero") || strings.Contains(r.messages[0].Text, "ticket") {
			return nil, errTextInvalid
		}
		close(entered)
		select {
		case <-release:
		case <-ctx.Done():
			return nil, ctx.Err()
		}
		return fixtureProposal(context.Background(), r)
	}
	s.pilot = &pilotTurn{generalExchange: 1, published: true, text: "¿Y el ticket? Espero poder volar los fines de semana."}
	g := &generation{generalExchange: 1, maintenanceRef: ref}
	raw := `{"topic":"schedule","quote":"Espero poder volar los fines de semana.","summary":"The user hopes to fly on weekends.","retention":"durable","status":"new"}`
	if s.observeGeneral(g, raw) != "queued" {
		t.Fatal("mixed turn rejected")
	}
	<-entered
	if s.observeGeneral(g, strings.Replace(raw, "hopes", "plans", 1)) != "skipped" {
		t.Fatal("rephrased replay")
	}
	s.pilot.text = "Terminé mi primera maratón"
	if s.observeGeneral(g, observationArgs("experience", s.pilot.text, "durable")) != "queued" || len(s.maintenance.pending.notes) != 1 {
		t.Fatal("lost overlapping evidence")
	}
	close(release)
	maintenanceDone(t, s, changeCommitted)
	if got := capture.observation(t); got != "- The user hopes to fly on weekends.\n" {
		t.Fatal(got)
	}
}

func TestMaintenanceEarlySync(t *testing.T) {
	t.Parallel()
	s, ref, capture := maintenanceDecisionFixture(t)
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Rome", Status: "new"}, nil)
	s.scheduleObservation(ref, observation{Topic: "project", Quote: "Our project won", Status: "new"}, nil)
	result := (<-s.events).(maintenanceResult)
	if result.status != changeCommitted {
		t.Fatal(result.status)
	}

	doc := capture.observation(t)
	capture.docs = []retainedPassage{{Path: observationPath, Markdown: doc, mode: "100644"}}
	capture.writes = nil
	next := ref
	next.revision = "published"
	s.resumeMaintenance(next)
	if !s.scheduleObservation(next, observation{Topic: "park", Quote: "I designed the park", Status: "new"}, nil) {
		t.Fatal("lost fresh evidence")
	}
	if !s.scheduleObservation(ref, observation{Topic: "bird", Quote: "I like bird watching", Status: "new"}, nil) || s.maintenance.pending == nil || len(s.maintenance.pending.notes) != 3 {
		t.Fatal("older admission destroyed pending work")
	}
	s.finishMaintenance(result)
	if s.maintenance.running == nil {
		t.Fatal("pending lost during early sync")
	}
	maintenanceDone(t, s, changeCommitted)
	if got := capture.observation(t); got != "- My home is Rome\n- Our project won\n- I designed the park\n- I like bird watching\n" {
		t.Fatal(got)
	}
}

func TestMaintenanceGeneralSurvivesActivity(t *testing.T) {
	ref := maintenancePin(t)
	s := &voiceService{ctx: t.Context(), memory: ref.source.registry, events: make(chan any, 1)}
	// Hold the worker before publication so both admissions remain observable.
	release := make(chan struct{})
	s.config.maintenanceCheckpoint = func(step string) {
		if step == "running" {
			<-release
		}
	}
	t.Cleanup(func() { s.maintenance.stop(); close(release); s.workers.Wait() })
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Rome", Status: "new"}, nil)
	s.scheduleObservation(ref, observation{Topic: "project", Quote: "Our project won", Status: "new"}, nil)
	s.activitySelectionChanged()
	if s.maintenance.pending == nil || s.maintenance.running == nil || s.maintenance.running.ctx.Err() != nil {
		t.Fatal("lost independent General evidence")
	}
}

func TestMaintenanceActivitySync(t *testing.T) {
	g := newGitRequests(t)
	base, first, next := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	s, ref := g.maintenanceService(base)
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	garden := gitDocument{observationPath, strings.Repeat("2", 40), "- Completed a garden inspection during practice\n"}
	g.observationCommit(ref, observation{Quote: "Activity practice / garden_check: completed — Inspect the garden", Status: "new"}, garden, first, guide)
	s.config.mode = "general"
	s.memory.RetainActivityOutcomes = []string{"practice"}
	a := &clientActivity{definition: &clientActivityDefinition{activityDefinition: activityDefinition{id: "practice"}}, ctx: t.Context()}
	s.observeOutcome(ref, a, "garden_check", "Inspect the garden")
	s.observeOutcome(ref, a, "flower_check")
	maintenanceDone(t, s, changeCommitted)

	g.check()
	g.expect(ref.source.Root, 1, "commit\n", "cat-file", "-t", first)
	current := ref
	current.revision = first
	g.observationCommit(current, observation{Quote: "Activity practice / flower_check: completed", Status: "new"}, gitDocument{"", strings.Repeat("3", 40), "Completed the flower check during practice.\n"}, next, garden, guide)
	s.admitMemory(&inputLease{clientTurn: &clientActivityTurn{activity: a}, memoryPins: s.memory.snapshot(s.ctx, "practice")})
	if s.maintenance.running == nil {
		t.Fatal("missing activity resume")
	}
	maintenanceDone(t, s, changeCommitted)
	if ref.source.baseline.Load().commit != next {
		t.Fatal("lost activity outcome")
	}
}

func TestMaintenanceConsolidateAndClarify(t *testing.T) {
	t.Parallel()
	s, ref, capture := maintenanceDecisionFixture(t)
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}, nil)
	maintenanceDone(t, s, changeCommitted)

	if capture.observation(t) != "- My home is Seoul\n" {
		t.Fatal(capture.writes)
	}
	capture.writes = nil
	capture.docs = []retainedPassage{{Path: observationPath, Markdown: "- My home is Seoul\n- I live in Seoul\n- I read Dune\n", mode: "100644"}}
	next := ref
	next.revision = "external"
	s.config.textModel = func(_ context.Context, r textRequest) (object, error) {
		if !strings.Contains(r.messages[0].Text, "I live in Seoul") {
			return nil, errTextInvalid
		}
		return retentionAnswer(`{"changes":[{"document":1,"markdown":"- Seoul is my home\n- I read Dune\n","evidence":[1]}]}`), nil
	}
	s.scheduleObservation(next, observation{Topic: "home", Quote: "Seoul is my home", Status: "confirmed"}, nil)
	maintenanceDone(t, s, changeCommitted)
	if doc := capture.observation(t); strings.Count(doc, "Seoul") != 1 || !strings.Contains(doc, "Seoul is my") || !strings.Contains(doc, "- I read Dune") {
		t.Fatal(doc)
	}
}

func TestMaintenanceOverlappingEdits(t *testing.T) {
	t.Parallel()
	s, ref, capture := maintenanceDecisionFixture(t)

	doc := "- I work remotely\n- I work from home\n\nI enjoy books.\nUnrelated note.\n"
	capture.docs = []retainedPassage{{Path: "guide.md", Markdown: doc, mode: "100644"}}
	b := maintenanceBatch{ctx: s.ctx, ref: ref, notes: []observation{
		{Topic: "schedule", Quote: "I work remotely only on Fridays", Status: "revised"},
		{Topic: "office", Quote: "I work from home", Status: "confirmed"},
		{Topic: "hobby", Quote: "I enjoy novels", Status: "revised"},
	}, model: func(context.Context, textRequest) (object, error) {
		return retentionAnswer(`{"changes":[{"document":1,"markdown":"* I work remotely\n\nI enjoy novels.\nUnrelated note.\n","evidence":[2,3]}],"questions":[{"item":1,"question":"Is remote work limited to Fridays?"}]}`), nil
	}}
	if status, _ := capture.run(&b); status != changeCommitted {
		t.Fatal(status)
	}
	if len(capture.writes) != 1 || capture.writes[0].path != "guide.md" || capture.writes[0].mode != "100644" || b.conflicts["schedule"] == "" {
		t.Fatal(capture.writes, b.conflicts)
	}
	if got := string(capture.writes[0].data); got != "* I work remotely\n\nI enjoy novels.\nUnrelated note.\n" {
		t.Fatal(got)
	}
}

func TestMaintenanceMixedConflict(t *testing.T) {
	t.Parallel()
	s, ref, capture := maintenanceDecisionFixture(t)
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}, nil)
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Rome", Status: "new"}, nil)
	s.scheduleObservation(ref, observation{Topic: "project", Quote: "Our project won", Status: "new"}, nil)
	maintenanceDone(t, s, changeCommitted)

	doc := capture.observation(t)
	capture.docs = []retainedPassage{{Path: observationPath, Markdown: doc, mode: "100644"}}
	capture.writes = nil
	next := ref
	next.revision = "published"
	s.resumeMaintenance(next)
	maintenanceDone(t, s, changeCommitted)
	if doc := capture.observation(t); !strings.Contains(doc, "project") || strings.Contains(doc, "Rome") {
		t.Fatal(doc)
	}
}

func TestMaintenanceClarificationSurvivesAdmission(t *testing.T) {
	ref := maintenancePin(t)
	s := &voiceService{ctx: t.Context(), memory: ref.source.registry}
	s.config.mode = "general"
	s.operation = &voiceOperation{}
	s.operation.state.id = "op"
	s.maintenance.seenAt = ref
	s.maintenance.conflicts = map[string]string{"home": "Paris or Rome?"}
	s.maintenance.conflict = ref
	in := &inputLease{utterance: 1, memoryPins: memorySnapshot{ref.source: ref}}
	turn := s.admitMemory(in)
	if turn == nil || !strings.Contains(turn.clarify, "Paris") || !strings.Contains(turn.clarify, "Rome") || s.maintenance.conflict != ref {
		t.Fatal("lost clarification before delivery")
	}
	s.config.deadline = func() (<-chan time.Time, func()) { return nil, func() {} }
	g := s.reserveGeneration(1, &voiceAttachment{attachment: &attachment{}})
	defer g.stop()
	event := sharedEvent{memory: g.memoryContext, payload: object{"type": "transcript", "speaker": "rio", "text": "Paris or Rome?"}}
	if !g.memoryContext.valid() {
		t.Fatal("scope missing before withdrawal")
	}
	s.memory.Retire()
	if g.memoryContext.valid() || strings.Contains(fmt.Sprint(event.wire("conversation_history")), "Paris") {
		t.Fatal("unscoped clarification")
	}
}

func TestMaintenanceInputBudget(t *testing.T) {
	ref := maintenancePin(t)
	b := maintenanceBatch{ctx: t.Context(), ref: ref, remaining: maintenanceLimit, notes: []observation{{Topic: "large", Quote: strings.Repeat("x", maintenanceLimit), Status: "new"}}}
	if status, commit := b.evaluate(); status != changeHeld || b.job != "" || commit != "" {
		t.Fatal(status, b.job, commit)
	}
}

func TestMaintenanceFactIdentity(t *testing.T) {
	t.Parallel()
	s, ref, capture := maintenanceDecisionFixture(t)
	s.scheduleObservation(ref, observation{Topic: "Apollo", Quote: "Apollo runs in London", Status: "new"}, nil)
	maintenanceDone(t, s, changeCommitted)

	doc := capture.observation(t)
	if doc != "- Apollo runs in London\n" {
		t.Fatal(doc)
	}
	capture.docs = []retainedPassage{{Path: observationPath, Markdown: doc, mode: "100644"}}
	next := ref
	next.revision = "published"
	s.config.textModel = func(_ context.Context, r textRequest) (object, error) {
		if strings.Contains(r.messages[0].Text, "London") {
			return retentionAnswer(`{"questions":[{"item":1,"question":"Does June refer to the London launch?"}]}`), nil
		}
		return retentionAnswer("retain"), nil
	}
	s.scheduleObservation(next, observation{Topic: "Apollo", Quote: "Apollo launches in June", Status: "revised"}, nil)
	maintenanceDone(t, s, changeClarify)
	if len(capture.writes) != 1 || !strings.Contains(s.maintenance.clarification(), "London") || !strings.Contains(s.maintenance.clarification(), "June") {
		t.Fatal("unbound clarification", s.maintenance.clarification())
	}
}

func TestMaintenanceCompetingNewFacts(t *testing.T) {
	t.Parallel()
	s, ref, capture := maintenanceDecisionFixture(t)
	b := maintenanceBatch{ctx: s.ctx, ref: ref, model: s.config.textModel, notes: []observation{{Topic: "home", Quote: "home A", Status: "new"}, {Topic: "home", Quote: "home B", Status: "new"}, {Topic: "work", Quote: "work C", Status: "new"}, {Topic: "work", Quote: "work D", Status: "new"}, {Topic: "game", Quote: "game E", Status: "new"}}}
	if status, _ := capture.run(&b); status != changeCommitted {
		t.Fatal(status)
	}
	if doc := capture.observation(t); doc != "- game E\n" || b.conflicts["home"] == "" || b.conflicts["work"] == "" {
		t.Fatal(doc, b.conflicts)
	}
}

func TestMaintenancePendingChoices(t *testing.T) {
	t.Parallel()
	s, ref, capture := maintenanceDecisionFixture(t)
	s.maintenance.seenAt = ref
	s.maintenance.seen = make(map[string]bool)
	s.maintenance.conflict = ref
	s.maintenance.conflicts = map[string]string{"home": "home A or home B?"}
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "home C", Status: "new"}, nil)
	maintenanceDone(t, s, changeClarify)
	if len(capture.writes) != 0 {
		t.Fatal("unverified selection")
	}
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "home B", Status: "confirmed"}, nil)
	maintenanceDone(t, s, changeCommitted)
	if doc := capture.observation(t); doc != "- home B\n" || s.maintenance.clarification() != "" {
		t.Fatal(doc)
	}
}

func TestMaintenanceReceiptAfterExpiry(t *testing.T) {
	ref := maintenancePin(t)
	synctest.Test(t, func(t *testing.T) {
		s := &voiceService{ctx: t.Context(), events: make(chan any, 1)}
		b := s.newBatch(ref, s.ctx, time.Now().Add(30*time.Second))
		s.maintenance.running = b
		s.maintenance.seenAt = ref
		<-s.events
		s.finishMaintenance(maintenanceResult{batch: b, status: changeCommitted, commit: "confirmed"})
		if s.maintenance.awaiting != "confirmed" {
			t.Fatal("lost receipt")
		}
	})
}

func TestMaintenanceDocumentTargets(t *testing.T) {
	t.Parallel()
	s, ref, capture := maintenanceDecisionFixture(t)
	capture.docs = []retainedPassage{{Path: "guide.md", Markdown: "# Station\nred bench\n", mode: "100644"}}
	for _, reply := range []string{
		"Here is the plan.",
		`{"changes":[{"document":-1,"evidence":[1],"markdown":"a"}],"unchanged":[1]}`,
		`{"changes":[{"document":1,"evidence":[1],"markdown":"a"},{"document":1,"evidence":[1],"markdown":"b"}]}`,
		`{"changes":[{"document":99,"evidence":[1],"markdown":"a"}]}`,
		`{"changes":[{"document":1,"evidence":[2],"markdown":"a"}]}`,
		`{"changes":[{"document":1,"evidence":[1],"markdown":""}]}`,
	} {
		b := maintenanceBatch{ctx: s.ctx, ref: ref, notes: []observation{{Topic: "garden", Quote: "I designed the garden", Status: "new"}}, model: func(context.Context, textRequest) (object, error) { return retentionAnswer(reply), nil }}
		if status, _ := capture.run(&b); status != changeHeld || len(capture.writes) != 0 {
			t.Fatal(reply, status)
		}
	}
}
func TestMaintenanceSemanticOverlap(t *testing.T) {
	t.Parallel()
	s, ref, capture := maintenanceDecisionFixture(t)
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}, nil)
	maintenanceDone(t, s, changeCommitted)

	doc := capture.observation(t)
	if doc != "- My home is Seoul\n" {
		t.Fatal(doc)
	}
	capture.docs = []retainedPassage{{Path: observationPath, Markdown: doc, mode: "100644"}}
	next := ref
	next.revision = "published"
	s.config.textModel = func(context.Context, textRequest) (object, error) {
		return retentionAnswer(`{"questions":[{"item":1,"question":"Which city is home?"}]}`), nil
	}
	s.scheduleObservation(next, observation{Topic: "residence", Quote: "My residence is Paris", Status: "new"}, nil)
	maintenanceDone(t, s, changeClarify)
	if len(capture.writes) != 1 {
		t.Fatal("conflicting alias published")
	}
}

func TestMaintenanceEditedComparison(t *testing.T) {
	t.Parallel()
	for _, mode := range []string{"budget", "activity", "keep"} {
		t.Run(mode, func(t *testing.T) {
			doc := "- I moved to Paris.\n"
			var s *voiceService
			var next memoryReference
			var capture *proposalCapture
			var g *gitRequests
			if mode == "budget" {
				// Preserve the actual document loader and its scan charges.
				g = newGitRequests(t)
				doc += strings.Repeat("a", 12000) + "\n"
				s, next = g.maintenanceService(strings.Repeat("a", 40))
			} else {
				t.Parallel()
				s, next, capture = maintenanceDecisionFixture(t)
				capture.docs = []retainedPassage{{Path: observationPath, Markdown: doc, mode: "100644"}}
			}
			used := len(doc)
			s.config.textModel = func(_ context.Context, r textRequest) (object, error) {
				used += len(r.instructions) + len(r.messages[0].Text)
				if mode == "activity" {
					return retentionAnswer(`{"changes":[{"document":1,"markdown":"- I moved to Paris.\n- Garden inspection completed\n","evidence":[1]}]}`), nil
				}
				if mode == "keep" {
					return retentionAnswer(`{"questions":[{"item":1,"question":"Which city is home?"}]}`), nil
				}
				return fixtureProposal(context.Background(), r)
			}
			switch mode {
			case "budget":
				b := maintenanceBatch{ctx: s.ctx, ref: next, model: s.config.textModel, notes: []observation{{Topic: "home", Quote: "home A", Status: "new"}, {Topic: "work", Quote: "work B", Status: "new"}, {Topic: "park", Quote: "park C", Status: "new"}}}
				g.batchCommit(next, b.notes, gitDocument{observationPath, strings.Repeat("3", 40), doc + "- home A\n- work B\n- park C\n"}, strings.Repeat("b", 40), gitDocument{observationPath, strings.Repeat("1", 40), doc}, gitDocument{"guide.md", strings.Repeat("2", 40), initialGuide})
				b.run()
				if used > maintenanceLimit || used == len(doc) {
					t.Fatal("provider input", used)
				}
			case "activity":
				s.memory.RetainActivityOutcomes = []string{"practice"}
				a := &clientActivity{definition: &clientActivityDefinition{activityDefinition: activityDefinition{id: "practice"}}, ctx: t.Context()}
				s.observeOutcome(next, a, "garden_check")
				maintenanceDone(t, s, changeCommitted)
				if !strings.HasPrefix(capture.observation(t), doc) {
					t.Fatal("edited user line")
				}
			case "keep":
				s.scheduleObservation(next, observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}, nil)
				maintenanceDone(t, s, changeClarify)
				s.config.textModel = func(context.Context, textRequest) (object, error) { return retentionAnswer(`{"unchanged":[1]}`), nil }
				s.pilot = &pilotTurn{published: true, text: "Keep the current note", generalExchange: 1}
				raw := strings.Replace(observationArgs("home", s.pilot.text, "durable"), "new", "keep", 1)
				if s.observeGeneral(&generation{generalExchange: 1, maintenanceRef: next}, raw) != "queued" {
					t.Fatal("no choice")
				}
				if s.maintenance.running == nil {
					t.Fatal("keep missing")
				}
				maintenanceDone(t, s, "unchanged")
				if s.maintenance.clarification() != "" || len(capture.writes) != 0 {
					t.Fatal("unresolved keep")
				}
			}
		})
	}
}
func TestMaintenanceOutboxContext(t *testing.T) {
	g := newGitRequests(t)
	base, stored := strings.Repeat("a", 40), strings.Repeat("b", 40)
	_, next := g.maintenanceService(base)
	root := next.source.Root
	host := filepath.Join(root, "reports", strings.Repeat("a", 64))
	if err := os.MkdirAll(host, 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(host, "outbox.db"), "")
	path := filepath.ToSlash(filepath.Join("reports", filepath.Base(host), "private-report.md"))
	memoryWrite(t, filepath.Join(root, path), "Restricted content")
	b := maintenanceBatch{ctx: t.Context(), ref: next, targets: []memoryHit{{source: next.source, Version: next.revision, Generation: next.source.generation, Target: "citation", Path: path}}, notes: []observation{{Topic: "garden", Quote: "I designed the garden", Status: "new"}}, model: func(ctx context.Context, r textRequest) (object, error) {
		input := r.messages[0].Text
		if strings.Contains(input, "private-report") || strings.Contains(input, "Restricted content") {
			t.Fatal("disclosed outbox")
		}
		return fixtureProposal(ctx, r)
	}}
	g.batchCommit(next, b.notes, gitDocument{observationPath, strings.Repeat("3", 40), "- I designed the garden\n"}, stored, gitDocument{path: path}, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
	if status, _ := b.run(); status != changeCommitted {
		t.Fatal(status)
	}
	if body, err := os.ReadFile(filepath.Join(root, path)); err != nil || string(body) != "Restricted content" {
		t.Fatal("outbox modified", err)
	}
}

func TestMaintenanceExplicitConflict(t *testing.T) {
	g := newGitRequests(t)
	base, stored := strings.Repeat("a", 40), strings.Repeat("b", 40)
	s, next := g.maintenanceService(base)
	calls := 0
	s.config.textModel = func(_ context.Context, r textRequest) (object, error) {
		calls++
		if strings.Contains(r.messages[0].Text, "My home is Seoul") && strings.Contains(r.messages[0].Text, "garden") {
			return retentionAnswer(`{"questions":[{"item":1,"question":"Seoul or Paris?"}],"changes":[{"document":-1,"markdown":"- I designed the garden\n","evidence":[2]}]}`), nil
		}
		if strings.Contains(r.messages[0].Text, "My home is Seoul") {
			return retentionAnswer(`{"questions":[{"item":1,"question":"Which city is home?"}]}`), nil
		}
		return fixtureProposal(context.Background(), r)
	}
	b := maintenanceBatch{ctx: s.ctx, ref: next, model: s.config.textModel, notes: []observation{{Topic: "residence", Quote: "My residence is Paris", Status: "new"}, {Topic: "garden", Quote: "I designed the garden", Status: "new"}}}
	g.batchCommit(next, b.notes, gitDocument{observationPath, strings.Repeat("5", 40), "- I designed the garden\n"}, stored,
		gitDocument{"bad.md", strings.Repeat("1", 40), "\xff"},
		gitDocument{"large.md", strings.Repeat("2", 40), strings.Repeat("x", maintenanceLimit+1)},
		gitDocument{"memories/ordinary.md", strings.Repeat("3", 40), "My home is Seoul\n"},
		gitDocument{"guide.md", strings.Repeat("4", 40), initialGuide})
	if status, _ := b.run(); status != changeCommitted || calls != 1 || len(b.conflicts) != 1 {
		t.Fatal(status, calls, b.conflicts)
	}
	if next.source.baseline.Load().commit != stored {
		t.Fatal("missing independent garden save")
	}
}

func TestMaintenanceDifferentTopics(t *testing.T) {
	t.Parallel()
	s, ref, capture := maintenanceDecisionFixture(t)
	s.config.textModel = func(_ context.Context, r textRequest) (object, error) {
		text := r.messages[0].Text
		if strings.Contains(text, "Seoul") && strings.Contains(text, "Paris") && strings.Contains(text, `"Questions":null`) {
			return retentionAnswer(`{"questions":[{"item":1,"question":"Seoul or Paris?"}]}`), nil
		}
		return fixtureProposal(context.Background(), r)
	}
	b := s.newBatch(ref, s.ctx, time.Now().Add(30*time.Second))
	b.notes = []observation{{Topic: "home", Quote: "My home is Seoul", Status: "new"}, {Topic: "residence", Quote: "My residence is Paris", Status: "new"}}
	b.general = 2
	b.model = s.config.textModel
	s.maintenance.running = b
	s.maintenance.seenAt = ref
	s.maintenance.seen = make(map[string]bool)
	status, commit := capture.run(b)
	s.finishMaintenance(maintenanceResult{b, status, commit})
	if status != changeClarify || len(s.maintenance.conflicts) != 1 || s.maintenance.conflicts["home"] == "" {
		t.Fatal("split choices", s.maintenance.conflicts)
	}
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My residence is Paris", Status: "confirmed"}, nil)
	maintenanceDone(t, s, changeCommitted)
	if doc := capture.observation(t); doc != "- My residence is Paris\n" {
		t.Fatal(doc)
	}
}
func (g *gitRequests) acceptExternal(r *memoryRegistry, previous, external string) {
	g.t.Helper()
	root := r.Sources[0].Root
	const dest = "https://example.invalid/profile"
	g.expect(root, 1, "commit\n", "cat-file", "-t", previous)
	g.tip(root, "main", external, 3)
	g.clean(root, 2)
	g.origin(root, dest, 3)
	done := g.transfers(r.Sources[0], listOrigin(dest, external))
	requestSync(g.t, r, "sync", "up_to_date")
	done()
	if r.Sources[0].baseline.Load().commit != external {
		g.t.Fatal("external edit not adopted")
	}
}

func TestMaintenanceExternalBaseline(t *testing.T) {
	t.Parallel()
	for _, advance := range []bool{false, true} {
		t.Run(fmt.Sprint("advance=", advance), func(t *testing.T) {
			g := newGitRequests(t)
			base, seoul, external, rome := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40), strings.Repeat("d", 40)
			s, ref := g.maintenanceService(base)
			root := ref.source.Root
			guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
			first := observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}
			g.observationCommit(ref, first, gitDocument{observationPath, strings.Repeat("2", 40), "- My home is Seoul\n"}, seoul, guide)
			if !s.scheduleObservation(ref, first, nil) {
				t.Fatal("not admitted")
			}
			maintenanceDone(t, s, changeCommitted)
			g.check()

			g.expect(root, 1, "commit\n", "cat-file", "-t", seoul)
			next := primaryReference(s.memory.snapshot(s.ctx, ""))
			if next.revision != seoul {
				t.Fatal("stale pin")
			}
			second := observation{Topic: "home", Quote: "My home is Rome", Status: "revised"}
			edit := func() {
				g.acceptExternal(s.memory, seoul, external)
				profile := gitDocument{"profile.md", strings.Repeat("3", 40), "# Personal\n\n* My home is Seoul. My favorite book is Dune.\n\nUnrelated paragraph.\n"}
				updated := gitDocument{profile.path, strings.Repeat("4", 40), strings.Replace(profile.text, "Seoul.", "Rome.", 1)}
				current := next
				current.revision = external
				g.observationCommit(current, second, updated, rome, profile, guide)
			}
			entered, release := make(chan struct{}), make(chan struct{})
			if advance {
				ref.source.primary.checkpoint = func(step string) {
					if step == "maintenance" {
						select {
						case <-entered:
							return
						default:
							close(entered)
						}
						select {
						case <-release:
						case <-t.Context().Done():
						}
					}
				}
			} else {
				edit()
				g.expect(root, 1, "commit\n", "cat-file", "-t", external)
				next = primaryReference(s.memory.snapshot(s.ctx, ""))
				if next.revision != external {
					t.Fatal("stale pin")
				}
			}
			s.config.textModel = func(_ context.Context, r textRequest) (object, error) {
				if len(r.tools) == 1 && r.tools[0]["name"] == "propose_changes" {
					if !strings.Contains(r.messages[0].Text, "Seoul.") {
						return retentionAnswer(`{"questions":[{"item":1,"question":"Which city is home?"}]}`), nil
					}
					return retentionAnswer(`{"changes":[{"document":1,"markdown":"# Personal\n\n* My home is Rome. My favorite book is Dune.\n\nUnrelated paragraph.\n","evidence":[1]}]}`), nil
				}
				return fixtureProposal(context.Background(), r)
			}
			if !s.scheduleObservation(next, second, nil) {
				t.Fatal("not admitted")
			}
			if advance {
				<-entered
				edit()
				close(release)
			}
			maintenanceDone(t, s, changeCommitted)
			if ref.source.baseline.Load().commit != rome {
				t.Fatal("stale publication")
			}
		})
	}
}
func TestMaintenancePartialWithdrawal(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	original := gitDocument{"guide.md", strings.Repeat("1", 40), "My home is Seoul. My favorite book is Dune.\n"}
	updated := gitDocument{"guide.md", strings.Repeat("2", 40), "My home is Paris. My favorite book is Dune.\n"}
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	raw := `{"action":"correct","original":"My home is Seoul","text":"My home is Paris"}`
	job := admittedJob(t, r, "partial")
	g.enumerate(root, base, true, original)
	g.publication(job, memoryEdit{Action: "correct", Original: "My home is Seoul", Text: "My home is Paris"}, original, updated, next, updated.entry())
	if got := job.apply(t.Context(), raw); got != changeCommitted {
		t.Fatal(got)
	}
	restarted := g.openSources(r.Path(), map[string]string{job.source.ID: next})
	g.search(root, next, false, updated)
	primarySearch(t, restarted, "Seoul", 0)
	for _, query := range []string{"Paris", "Dune"} {
		g.search(root, next, true, updated)
		primarySearch(t, restarted, query, 1)
	}
}

// A maintenance decision reads the pinned documents and the Git log. The
// expected bytes come from the scenario, independently of the model reply.
func (g *gitRequests) observationCommit(ref memoryReference, o observation, after gitDocument, next string, docs ...gitDocument) {
	g.batchCommit(ref, []observation{o}, after, next, docs...)
}

func (g *gitRequests) recentDocuments(ref memoryReference, docs ...gitDocument) bool {
	root, base := ref.source.Root, ref.revision
	var log string
	found := false
	for _, doc := range docs {
		log += doc.path + "\x00"
		if doc.blob == "" {
			continue
		} // Excluded paths must not be opened.
		found = found || doc.path == observationPath
		meta := fmt.Sprintf("100644 blob %s %d\t%s\x00", doc.blob, len(doc.text), doc.path)
		g.expect(root, 1, meta, "ls-tree", "-l", "-z", base, "--", doc.path)
		if len(doc.text) <= maintenanceLimit {
			g.document(root, base, doc)
		}
	}
	if !found {
		g.expect(root, 1, "", "ls-tree", "-l", "-z", base, "--", observationPath)
	}
	g.expect(root, 1, log, "log", "-8", "--no-renames", "--format=", "--name-only", "-z", base)
	return found
}

func (g *gitRequests) batchCommit(ref memoryReference, notes []observation, after gitDocument, next string, docs ...gitDocument) {
	root, base := ref.source.Root, ref.revision
	c := g.batchCandidate(ref, notes, after, docs...)
	after.path = c.Path
	g.tip(root, "main", base, 8)
	g.clean(root, 3)
	g.indexCommit(root, c, after, next)
	g.tip(root, "main", next, 1)
}

func (g *gitRequests) batchCandidate(ref memoryReference, notes []observation, after gitDocument, docs ...gitDocument) memoryCandidate {
	root, base := ref.source.Root, ref.revision
	found := g.recentDocuments(ref, docs...)
	var values []string
	for _, note := range notes {
		values = append(values, note.Quote, note.Status)
	}
	evidence := memoryDigest(values...)
	id := memoryDigest("maintenance", ref.repository, "main", base, ref.generation, evidence)
	if after.path == "" {
		after.path = "memories/" + id + ".md"
		g.expect(root, 1, "", "ls-tree", "-z", base, "--", after.path)
	} else if after.path == observationPath && !found {
		g.expect(root, 1, "", "ls-tree", "-z", base, "--", observationPath)
	}
	return memoryCandidate{Job: id, Grant: ref.source.writeGrant(), Evidence: evidence, Repository: ref.repository, Branch: "main", Base: base, Generation: ref.generation, Path: after.path, Blob: after.blob, Maintenance: true}
}

func TestMaintenanceScopedWithdrawal(t *testing.T) {
	g := newGitRequests(t)
	p := stationFiles(t, "personal", "red bench")
	p.Kind, p.Permission = "primary", "read_write"
	gitDirectory(t, p)
	root := p.Root
	base, clean, added := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	garden, fresh := strings.Repeat("d", 40), strings.Repeat("e", 40)
	guide, edited := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}, editedGuide()
	park := gitDocument{"park.md", strings.Repeat("3", 40), "Green park\n"}
	secondary := &memorySource{SourceRef: &sources.SourceRef{ID: "reference", Kind: "git", Branch: "main", Root: root, Permission: "read_write"}}
	path := memoryConfig(t, p, secondary)
	load := func(oid string) *memoryRegistry {
		t.Helper()
		g.bind(root, "main")
		g.bind(root, "main")
		g.tip(root, "main", oid, 2)
		r, err := loadMemory(g.context(), path)
		if err != nil || len(r.Sources) != 2 || !r.Sources[0].unblocked() {
			t.Fatal("reconciliation", err)
		}
		r.Limits.Millis = 60000
		g.check()
		return r
	}
	pins := func(oid string) { g.expect(root, 2, "commit\n", "cat-file", "-t", oid) }
	search := func(r *memoryRegistry, oid, query string, want int, d gitDocument) *memoryTurn {
		t.Helper()
		g.search(root, oid, want > 0, d, park)
		g.search(root, oid, want > 0, d, park)
		turn := primarySearch(t, r, query, want)
		if want == 2 && (turn.lookup.hits[0].source == turn.lookup.hits[1].source || turn.lookup.hits[0].Version != oid || turn.lookup.hits[1].Version != oid) {
			t.Fatal("wrong source or pin")
		}
		return turn
	}
	r := load(base)
	prior := search(r, base, "bench", 2, guide)
	pins(base)
	delayed := primaryReference(r.snapshot(t.Context(), ""))
	pins(base)
	job := priorGuideJob(t, r, "withdraw", prior, guideInput{body: initialGuide, extra: map[string]string{park.path: park.text}})
	g.publication(job, memoryEdit{Action: "forget", Original: "red bench"}, guide, edited, clean, edited.entry()+park.entry())
	if got := job.apply(t.Context(), forgetNote); got != changeCommitted {
		t.Fatal(got)
	}
	if delayed.valid() || prior.scope.valid() {
		t.Fatal("old context reused")
	}
	g.check()
	restarted := load(clean)
	pins(clean)
	if restarted.lookup("") == nil {
		t.Fatal("entire registration held")
	}
	search(restarted, clean, "bench", 0, edited)
	search(restarted, clean, "Green park", 2, edited)
	pins(clean)
	j := admittedJob(t, restarted, "add")
	boat := gitDocument{"memories/" + j.id + ".md", strings.Repeat("4", 40), "Blue boat\n"}
	g.publication(j, memoryEdit{Action: "add", Text: "Blue boat"}, gitDocument{}, boat, added, "")
	if got := j.apply(t.Context(), addNote); got != changeCommitted {
		t.Fatal("independent addition", got)
	}
	g.check()
	s := &voiceService{ctx: t.Context(), memory: restarted, events: make(chan any, 4)}
	s.config.textModel = fixtureProposal
	t.Cleanup(func() { s.maintenance.stop(); s.workers.Wait() })
	record := func(oid, secondaryPin, next string, o observation, after gitDocument, docs ...gitDocument) {
		t.Helper()
		// A local save advances only Primary. The other registration
		// retains the checkout pin observed at its last load.
		g.expect(root, 1, "commit\n", "cat-file", "-t", oid)
		g.expect(root, 1, "commit\n", "cat-file", "-t", secondaryPin)
		snapshot := s.memory.snapshot(t.Context(), "")
		ref := primaryReference(snapshot)
		if ref.revision != oid || snapshot[s.memory.Sources[1]].revision != secondaryPin {
			t.Fatal("stale observation")
		}
		g.observationCommit(ref, o, after, next, docs...)
		if !s.scheduleObservation(ref, o, nil) {
			t.Fatal("blacklisted fresh evidence")
		}
		maintenanceDone(t, s, changeCommitted)
		if ref.source.baseline.Load().commit != next {
			t.Fatal("observation not adopted")
		}
		g.check()
	}
	first := gitDocument{observationPath, strings.Repeat("5", 40), "- I designed the garden\n"}
	record(added, clean, garden, observation{Topic: "garden", Quote: "I designed the garden", Status: "new"}, first, boat, edited, park)
	s.memory = load(garden)
	second := gitDocument{observationPath, strings.Repeat("6", 40), first.text + "- I designed the red bench\n"}
	record(garden, garden, fresh, observation{Topic: "bench", Quote: "I designed the red bench", Status: "new"}, second, first, boat, edited, park)
}

func TestMaintenancePendingQuestions(t *testing.T) {
	t.Parallel()
	s, ref, _ := maintenanceDecisionFixture(t)
	s.resumeMaintenance(ref)
	s.maintenance.conflict = ref
	s.maintenance.conflicts = map[string]string{}
	for i := range maintenanceNotes {
		s.maintenance.conflicts[fmt.Sprint(i)] = "A or B?"
	}
	if !s.scheduleObservation(ref, observation{Topic: "garden", Quote: "I designed a garden", Status: "new"}, nil) {
		t.Fatal("unrelated evidence blocked")
	}
	maintenanceDone(t, s, changeCommitted)
}

func TestMaintenanceNestedWithdrawal(t *testing.T) {
	g := newGitRequests(t)
	p := stationFiles(t, "personal", "red bench")
	p.Kind, p.Permission = "primary", "read_write"
	gitDirectory(t, p)
	base := strings.Repeat("a", 40)
	nested := filepath.Join(p.Root, "notes")
	if err := os.Mkdir(nested, 0700); err != nil {
		t.Fatal(err)
	}
	file := filepath.Join(nested, "profile.md")
	memoryWrite(t, file, "Old profile\n")
	other := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: p.Root, Permission: "read_write"}}
	r := g.openSources(memoryConfig(t, p, other), map[string]string{p.ID: base, other.ID: base})
	guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
	profile := gitDocument{"notes/profile.md", strings.Repeat("2", 40), "Old profile\n"}
	g.expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	g.repository(p.Root, 2)
	g.expect(p.Root, 2, "commit\n", "cat-file", "-t", base)
	docs := guideInput{body: initialGuide, extra: map[string]string{"notes/profile.md": "Old profile\n"}}
	r.Limits.Millis = 60000
	prior := priorSearch(t, r, "Old profile", "notes/profile.md", 2, docs, docs)
	g.withdrawalInput(p.Root, base, profile)
	if _, err := r.Sources[0].withdraw(t.Context(), base, "notes/profile.md", ""); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, file, "Old profile\nFormatting edit\n")
	if prior.scope.valid() {
		t.Fatal("old Rio result survived withdrawal")
	}
	for _, query := range []string{"Formatting edit", "Old profile"} {
		for range r.Sources {
			g.search(p.Root, base, false, guide, profile)
			for _, d := range []gitDocument{guide, profile} {
				g.expect(p.Root, 1, d.blob+"\n", "hash-object", "--stdin").input = d.text
			}
		}
		primarySearch(t, r, query, 0)
	}
}

func TestMaintenanceOfflineOrder(t *testing.T) {
	g := newGitRequests(t)
	base, clean, saved := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	s, ref := g.maintenanceService(base)
	root := ref.source.Root
	g.changeGuide(s.memory, "offline", "forget", base, clean)
	g.expect(root, 1, "commit\n", "cat-file", "-t", clean)
	fresh := primaryReference(s.memory.snapshot(t.Context(), ""))
	if fresh.revision != clean || ref.valid() {
		t.Fatal("stale observation context")
	}
	o := observation{Topic: "garden", Quote: "I designed the garden", Status: "new"}
	note := gitDocument{observationPath, strings.Repeat("3", 40), "- I designed the garden\n"}
	g.observationCommit(fresh, o, note, saved, editedGuide())
	if !s.scheduleObservation(fresh, o, nil) {
		t.Fatal("not queued")
	}
	maintenanceDone(t, s, changeCommitted)
	g.search(root, saved, true, editedGuide(), note)
	primarySearch(t, s.memory, "garden", 1)
	g.search(root, saved, false, editedGuide(), note)
	primarySearch(t, s.memory, "bench", 0)
}

func TestMaintenanceIndependentFilename(t *testing.T) {
	g := newGitRequests(t)
	p := stationFiles(t, "personal", "red bench")
	p.Kind, p.Permission = "primary", "read_write"
	gitDirectory(t, p)
	base, corrected, pin := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	nested := filepath.Join(p.Root, "notes")
	if err := os.Mkdir(nested, 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(nested, "guide.md"), "Independent note\n")
	notes := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "main", Root: nested, Permission: "read_write"}}
	gitDirectory(t, notes)
	same := &memorySource{SourceRef: &sources.SourceRef{ID: "same", Kind: "git", Branch: "main", Root: p.Root, Permission: "read_write"}}
	r := g.openSources(memoryConfig(t, p, notes, same), map[string]string{p.ID: base, notes.ID: pin, same.ID: base})
	_, targetVersion, err := r.Sources[2].workingDocument(t.Context(), "guide.md", 1024)
	if err != nil {
		t.Fatal(err)
	}
	secondary := r.Sources[1]
	_, version, err := secondary.workingDocument(t.Context(), "guide.md", 1024)
	if err != nil {
		t.Fatal(err)
	}
	g.expect(nested, 1, "commit\n", "cat-file", "-t", pin)
	g.expect(p.Root, 1, "commit\n", "cat-file", "-t", base)
	g.changeGuide(r, "correction", "correct", base, corrected)
	blue := gitDocument{"guide.md", strings.Repeat("2", 40), "# Station\n\n## Lobby\nblue bench\n"}
	memoryWrite(t, filepath.Join(p.Root, "guide.md"), blue.text)
	if _, _, err := secondary.workingDocument(t.Context(), "guide.md", 1024); err != nil {
		t.Error("independent read", err)
	}
	g.editChecks(nested, pin, 4)
	sourceCommandContext(t, g.context(), r.Path(), true, "Updated note\n", "edit", "notes", r.Revision, "guide.md", version)
	for _, op := range []string{"edit", "delete"} {
		g.editChecks(p.Root, corrected, 1)
		sourceCommandContext(t, g.context(), r.Path(), false, "Overwrite", op, "same", r.Revision, "guide.md", targetVersion)
	}
	// Both texts contain "note". A working-tree result would either
	// add a hit or fail the exact committed-text check.
	g.check()
	if data, err := os.ReadFile(filepath.Join(nested, "guide.md")); err != nil || string(data) != "Updated note\n" {
		t.Fatal("independent edit failed", err)
	}
	note := gitDocument{"guide.md", strings.Repeat("3", 40), "Independent note\n"}
	// Reconciliation advances both registrations on the same branch.
	for _, src := range []*memorySource{r.Sources[0], r.Sources[2]} {
		if src.baseline.Load().commit != corrected {
			t.Fatal("wrong reconciled pin", src.ID)
		}
		g.search(p.Root, corrected, false, blue)
	}
	g.search(nested, pin, true, note)
	g.read(nested, pin, note)
	m := primarySearch(t, r, "note", 1).lookup
	read := m.call(t.Context(), "memory_read", `{"match":1}`)
	if m.hits[0].source != secondary || m.hits[0].Path != "guide.md" || !m.verifyReply(t.Context(), read) || read["text"] != "Independent note" || read["citation"] == nil {
		t.Fatal(read)
	}
}

func TestMaintenanceMixedAnswerAdvance(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	s, ref := g.maintenanceService(base)
	root := ref.source.Root
	s.resumeMaintenance(ref)
	m := &s.maintenance
	m.conflict = ref
	m.conflicts = map[string]string{"home": "Rome or Paris?"}
	m.awaiting = "sync"
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "Rome", Status: "confirmed"}, nil)
	s.scheduleObservation(ref, observation{Topic: "garden", Quote: "I designed the garden", Status: "new"}, nil)
	m.awaiting = ""
	entered, release := make(chan struct{}), make(chan struct{})
	ref.source.primary.checkpoint = func(step string) {
		if step == "maintenance" {
			close(entered)
			select {
			case <-release:
			case <-s.ctx.Done():
			}
		}
	}
	s.startMaintenance()
	<-entered
	memoryWrite(t, filepath.Join(root, "guide.md"), "User edit")
	g.acceptExternal(s.memory, base, next)
	advanced := ref
	advanced.revision = next
	saved := strings.Repeat("c", 40)
	g.observationCommit(advanced, observation{Topic: "garden", Quote: "I designed the garden", Status: "new"}, gitDocument{observationPath, strings.Repeat("2", 40), "- I designed the garden\n"}, saved, gitDocument{"guide.md", strings.Repeat("1", 40), "User edit"})
	close(release)
	maintenanceDone(t, s, changeCommitted)
	if ref.source.baseline.Load().commit != saved {
		t.Fatal("unrelated evidence lost")
	}
}
