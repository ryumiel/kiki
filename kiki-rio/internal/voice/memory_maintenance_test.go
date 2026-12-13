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

	bolt "go.etcd.io/bbolt"
)

func maintenanceFixture(t *testing.T) (*voiceService, memoryReference, string) {
	t.Helper()
	r, remote := changeFixture(t)
	s := &voiceService{ctx: t.Context(), memory: r, events: make(chan any, 4)}
	s.config.textModel = func(context.Context, textRequest) (object, error) { return retentionAnswer("independent"), nil }
	ref := primaryReference(r.snapshot(s.ctx, "", false))
	if ref.source == nil {
		t.Fatal("no writable Primary")
	}
	t.Cleanup(func() { s.maintenance.stop(); s.workers.Wait() })
	return s, ref, remote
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
	s, ref, _ := maintenanceFixture(t)
	s.pilot = &pilotTurn{generalExchange: 1, published: true, text: "Report an error"}
	g := &generation{generalExchange: 1, maintenanceRef: ref, feedback: &feedbackAdmission{consumed: true}}
	if s.observeGeneral(g, observationArgs("error", s.pilot.text, "durable")) != "skipped" || s.maintenance.running != nil {
		t.Fatal("feedback became a candidate")
	}
}

func TestMaintenanceCoalesceAndSync(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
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
	first := observation{"home", "My home is Seoul", "new"}
	if !s.scheduleObservation(ref, first, nil) {
		t.Fatal("not admitted")
	}
	<-entered
	if s.scheduleObservation(ref, first, nil) || s.scheduleObservation(ref, observation{"Seoul", first.Quote, "new"}, nil) {
		t.Fatal("duplicate")
	}
	for i := 0; i < maintenanceNotes+1; i++ {
		topic := fmt.Sprintf("project %d", i)
		if s.scheduleObservation(ref, observation{topic, "We completed " + topic, "new"}, nil) != (i < maintenanceNotes) {
			t.Fatal(i)
		}
	}
	close(release)
	result := maintenanceDone(t, s, changePublished)
	if !ref.valid() || s.maintenance.running != nil || len(s.maintenance.pending.notes) != 8 {
		t.Fatal("lost snapshot or batch")
	}
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	next := primaryReference(s.memory.snapshot(t.Context(), "", false))
	if next.revision != result.commit {
		t.Fatal("unexpected sync")
	}
	s.resumeMaintenance(next)
	maintenanceDone(t, s, changePublished)
	doc := memoryGit(t, remote, "show", "main:"+observationPath)
	if strings.Count(doc, "We completed") != 8 || strings.Count(doc, "My **home**") != 1 {
		t.Fatal(doc)
	}
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	next = primaryReference(s.memory.snapshot(t.Context(), "", false))
	s.resumeMaintenance(next)
	if s.maintenance.running != nil {
		t.Fatal("self-trigger")
	}
	if !s.scheduleObservation(next, observation{"home", "My home is Rome", "new"}, nil) {
		t.Fatal("new evidence blocked")
	}
	maintenanceDone(t, s, changeClarify)
	if s.maintenance.conflict != next {
		t.Fatal("missing clarification")
	}
	s.config.textModel = matchFact("revised")
	if !s.scheduleObservation(next, observation{"home", "My home is Rome", "confirmed"}, nil) {
		t.Fatal("update blocked")
	}
	maintenanceDone(t, s, changePublished)
	doc = memoryGit(t, remote, "show", "main:"+observationPath)
	if len(s.maintenance.conflicts) != 0 || strings.Contains(doc, "Seoul") || !strings.Contains(doc, "is Rome") {
		t.Fatal(doc)
	}
}

func TestMaintenanceActivity(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	a := &clientActivity{definition: &clientActivityDefinition{activityDefinition: activityDefinition{id: "practice"}}, ctx: ctx}
	s.observeOutcome(ref, a, "garden_check")
	if s.maintenance.running != nil {
		t.Fatal("activity without retention")
	}
	s.memory.RetainActivityOutcomes = []string{"practice"}
	s.observeOutcome(ref, a, "garden_check")
	if s.maintenance.running == nil {
		t.Fatal("allowed activity skipped")
	}
	maintenanceDone(t, s, changePublished)
	if !strings.Contains(memoryGit(t, remote, "show", "main:"+observationPath), "**Activity practice / garden_check**: completed") {
		t.Fatal("missing experience")
	}
}

func TestMaintenanceLateWork(t *testing.T) {
	for _, kind := range []string{"correct", "forget", "revoke", "end"} {
		t.Run(kind, func(t *testing.T) {
			s, ref, remote := maintenanceFixture(t)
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
			if !s.scheduleObservation(ref, observation{"bench", "red bench", "new"}, ctx) {
				t.Fatal("not admitted")
			}
			<-entered
			switch kind {
			case "end":
				cancel()
			case "revoke":
				s.memory.retired.Store(true)
			default:
				args := correctNote
				if kind == "forget" {
					args = forgetNote
				}
				if got := admittedJob(t, s.memory, "priority").apply(t.Context(), args); got != "published_pending_local_sync" {
					t.Fatal(got)
				}
			}
			head := memoryGit(t, remote, "rev-parse", "main")
			close(release)
			maintenanceDone(t, s, changeHeld)
			if memoryGit(t, remote, "rev-parse", "main") != head {
				t.Fatal("late publication")
			}
		})
	}
}

func TestMaintenanceOptOut(t *testing.T) {
	s, ref, _ := maintenanceFixture(t)
	raw, _ := json.Marshal(object{"sources": s.memory.Sources, "disable_maintenance": true})
	memoryWrite(t, s.memory.config, string(raw))
	r, err := loadMemory(t.Context(), s.memory.config)
	if err != nil {
		t.Fatal(err)
	}
	s.memory = r
	if primaryReference(r.snapshot(t.Context(), "", false)).source != nil || s.scheduleObservation(ref, observation{}, nil) {
		t.Fatal("opt-out ignored")
	}
	if got := admittedJob(t, r, "explicit").apply(t.Context(), addNote); got != changePublished {
		t.Fatal(got)
	}
}

func TestMaintenanceDeadline(t *testing.T) {
	_, ref, _ := maintenanceFixture(t)
	synctest.Test(t, func(t *testing.T) {
		s := &voiceService{ctx: t.Context(), memory: ref.source.registry, events: make(chan any, 1)}
		s.maintenance.seenAt = ref
		s.maintenance.seen = map[string]bool{}
		s.maintenance.awaiting = "awaiting-sync"
		if !s.scheduleObservation(ref, observation{"city", "City", "new"}, nil) {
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
		t.Run(fmt.Sprint("late=", late), func(t *testing.T) { maintenanceVoice(t, late) })
	}
}
func maintenanceVoice(t *testing.T, late bool) {
	r, remote := changeFixture(t)
	t.Setenv("KIKI_RIO_MEMORY_SOURCES", r.config)
	steps, release := make(chan string, 2), make(chan struct{})
	private := newPrivateTaskEvents()
	f := newRealtimeTransportFixture(t, privateTaskFixtureListener, nil, func(cfg *serviceConfig) {
		private.install(cfg)
		cfg.textModel = func(_ context.Context, r textRequest) (object, error) {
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
	p, snap := joinShared(t, f.ln, object{"type": "hello", "request_id": 1, "version": 3})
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
		f.provider(pilotFinal("pilot-1", quote))
		if event := readBaseFixture(p, "conversation_event")["event"].(object); event["text"] != quote {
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
	} else if !strings.Contains(item["output"].(string), "checking") {
		t.Fatal(item)
	}
	if <-steps != "running" {
		t.Fatal("worker did not start")
	}
	// Both the conversational reply and a separate session-private exchange
	// must finish their dispatch while the publication worker is suspended.
	if !late {
		next := f.wsCommand("response.create")["response"].(object)
		if tools, _ := next["tools"].([]any); len(tools) != 0 {
			t.Fatal("reopened tools")
		}
	}
	other := attachPrivateTaskFixture(t, f.ln, true)
	other.expect("submit", 1, privateTaskPayload("secret", 5000), "pending")
	if n := <-private.released; n.status != "completed" {
		t.Fatal(n)
	}
	if reply := other.expect("status", 1, nil, "completed"); reply["text"] != "private garden" {
		t.Fatal(reply)
	}
	close(release)
	if status := <-steps; status != changePublished {
		t.Fatal(status)
	}
	if doc := memoryGit(t, remote, "show", "main:"+observationPath); doc != "- My **home** is Seoul" {
		t.Fatal(doc)
	}
}

func TestMaintenanceRecovery(t *testing.T) {
	for _, checkpoint := range []string{"journaled", "dispatch"} {
		t.Run(checkpoint, func(t *testing.T) { testMaintenanceRecovery(t, checkpoint) })
	}
}
func testMaintenanceRecovery(t *testing.T, checkpoint string) {
	s, ref, remote := maintenanceFixture(t)
	ctx, cancel := context.WithCancel(s.ctx)
	defer cancel()
	ref.source.primary.checkpoint = func(step string) {
		if step == checkpoint {
			cancel()
		}
	}
	b := maintenanceBatch{ctx: ctx, ref: ref, notes: []observation{{"home", "My home is Seoul", "new"}}}
	if status, _ := b.run(); status != changeHeld {
		t.Fatal(status)
	}
	if memoryGit(t, ref.source.Root, "for-each-ref", "refs/rio/pending/") != "" {
		t.Fatal("unsent automatic pin")
	}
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
	if err := ref.source.advanceRecoveryGeneration(); err != nil {
		t.Fatal(err)
	}
	if _, err := loadMemory(s.ctx, s.memory.config); err != nil {
		t.Fatal(err)
	}
	if memoryGit(t, remote, "rev-parse", "main") != ref.revision || memoryGit(t, ref.source.Root, "for-each-ref", "refs/rio/pending/") != "" {
		t.Fatal("recovered expired work")
	}
	b.ctx = s.ctx
	if status, _ := b.run(); status != changeHeld {
		t.Fatal("regenerated stale job", status)
	}
}

func TestMaintenanceUnconfirmedActivity(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	ctx, cancel := context.WithCancel(s.ctx)
	defer cancel()
	ref.source.primary.checkpoint = func(step string) {
		if step == "pushed" {
			cancel()
		}
	}
	s.scheduleObservation(ref, observation{"garden", "garden completed", "new"}, ctx)
	s.scheduleObservation(ref, observation{"home", "My home is Seoul", "new"}, nil)
	r := maintenanceDone(t, s, changeHeld)
	if r.commit == "" || s.maintenance.pending == nil || s.maintenance.running != nil {
		t.Fatal("lost independent evidence before sync")
	}
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
	s.resumeMaintenance(next)
	if s.maintenance.running == nil {
		t.Fatal("no receipt reconciliation")
	}
	maintenanceDone(t, s, changePublished)
	if doc := memoryGit(t, remote, "show", "main:"+observationPath); !strings.Contains(doc, "Seoul") {
		t.Fatal(doc)
	}
}

func TestMaintenanceShortAnswer(t *testing.T) {
	s, ref, _ := maintenanceFixture(t)
	s.resumeMaintenance(ref)
	s.maintenance.conflict = ref
	s.maintenance.conflicts = map[string]memoryConflict{"home": {Alternatives: []string{"My home is Rome", "My home is Paris"}}}
	s.config.textModel = func(_ context.Context, r textRequest) (object, error) {
		if !strings.Contains(r.messages[0].Text, "My home is Rome") {
			return nil, errTextInvalid
		}
		return retentionAnswer("1"), nil
	}
	s.pilot = &pilotTurn{published: true, text: "Rome", generalExchange: 1}
	raw := strings.Replace(observationArgs("home", "Rome", "durable"), "new", "confirmed", 1)
	if s.observeGeneral(&generation{generalExchange: 1, maintenanceRef: ref}, raw) != "checking" {
		t.Fatal("missed short answer")
	}
	s.finishRetention((<-s.events).(*retentionCheck))
	if s.maintenance.running == nil {
		t.Fatal("dropped answer")
	}
	maintenanceDone(t, s, changePublished)
}

func TestMaintenanceExternalEdit(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	root := ref.source.Root
	if err := os.Mkdir(filepath.Join(root, "memories"), 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(root, observationPath), "- I moved to Paris.\n")
	memoryGit(t, root, "add", observationPath)
	memoryGit(t, root, "commit", "-m", "User edit")
	memoryGit(t, root, "push", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
	b := maintenanceBatch{ctx: s.ctx, ref: next, notes: []observation{{"home", "My home is Seoul", "new"}}, model: func(_ context.Context, r textRequest) (object, error) { return retentionAnswer("conflict"), nil }}
	if status, _ := b.run(); status != changeClarify || memoryGit(t, remote, "rev-parse", "main") != next.revision {
		t.Fatal(status)
	}
}

func TestMaintenanceDedupCapacity(t *testing.T) {
	s, ref, _ := maintenanceFixture(t)
	s.resumeMaintenance(ref)
	for i := range 64 {
		s.maintenance.seen[fmt.Sprint(i)] = true
	}
	fresh := observation{"park", "I designed the park", "new"}
	if !s.scheduleObservation(ref, fresh, nil) || s.scheduleObservation(ref, fresh, nil) {
		t.Fatal("lost admission or duplicate")
	}
	maintenanceDone(t, s, changePublished)
}

func TestMaintenanceStoredChoice(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	s.scheduleObservation(ref, observation{"home", "My home is Seoul", "new"}, nil)
	maintenanceDone(t, s, changePublished)
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
	s.scheduleObservation(next, observation{"home", "My home is Rome", "new"}, nil)
	maintenanceDone(t, s, changeClarify)
	if !s.scheduleObservation(next, observation{"home", "My home is Seoul", "confirmed"}, nil) {
		t.Fatal("blocked choice")
	}
	maintenanceDone(t, s, "unchanged")
	if s.maintenance.clarification() != "" || memoryGit(t, remote, "rev-parse", "main") != next.revision {
		t.Fatal("unresolved choice")
	}
}
func TestMaintenanceExternalSync(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	s.scheduleObservation(ref, observation{"home", "My home is Seoul", "new"}, nil)
	s.config.textModel = func(_ context.Context, r textRequest) (object, error) {
		if len(r.messages) != 1 || !strings.Contains(r.messages[0].Text, "Paris") || !strings.Contains(r.messages[0].Text, "park") {
			return nil, errTextInvalid
		}
		return retentionAnswer("independent"), nil
	}
	s.scheduleObservation(ref, observation{"stale", "stale", "new"}, nil)
	result := (<-s.events).(maintenanceResult)
	if result.status != changePublished {
		t.Fatal(result.status)
	}
	root := ref.source.Root
	memoryGit(t, root, "pull", "--ff-only", "origin", "main")
	memoryWrite(t, filepath.Join(root, observationPath), "- My **home** is Paris\n")
	memoryGit(t, root, "commit", "-am", "User correction")
	memoryGit(t, root, "push", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
	s.resumeMaintenance(next)
	if !s.scheduleObservation(next, observation{"park", "I designed the park", "new"}, nil) {
		t.Fatal("rejected current evidence")
	}
	s.finishMaintenance(result)
	if s.maintenance.running == nil {
		t.Fatal("lost current evidence")
	}
	maintenanceDone(t, s, changePublished)
	if doc := memoryGit(t, remote, "show", "main:"+observationPath); doc != "- My **home** is Paris\n- I designed the **park**" {
		t.Fatal(doc)
	}
}

func TestMaintenanceRevisionIntegrity(t *testing.T) {
	doc := "- Our team won\n"
	got, status := organizeObservations(doc, []observation{{"tea", "I prefer tea", "revised"}})
	if status == "" && !strings.Contains(got, "team") {
		t.Fatal("unrelated team deleted", got)
	}
}

func matchFact(status string) textModel {
	return func(_ context.Context, r textRequest) (object, error) {
		if len(r.messages) != 1 || !strings.Contains(r.messages[0].Text, "My **home** is Seoul") || len(r.tools) != 0 {
			return nil, errTextInvalid
		}
		return retentionAnswer(status), nil
	}
}
func retentionAnswer(answer string) object {
	return textTerminal(object{"type": "message", "id": "check", "role": "assistant", "content": []any{object{"type": "output_text", "text": answer}}})
}

func TestMaintenanceRefusedTurn(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	for _, speech := range []string{"Do not keep my home city", "Report a problem on the home screen"} {
		s.config.textModel = func(_ context.Context, r textRequest) (object, error) {
			if len(r.messages) != 1 || r.messages[0].Text != speech || len(r.tools) > 0 {
				return nil, errTextInvalid
			}
			return retentionAnswer("skip"), nil
		}
		s.pilot = &pilotTurn{generalExchange: 1, published: true, text: speech}
		g := &generation{generalExchange: 1, maintenanceRef: ref, feedback: &feedbackAdmission{}}
		if s.observeGeneral(g, observationArgs("home", speech, "durable")) != "checking" || s.maintenance.running != nil || s.maintenance.pending != nil {
			t.Fatal("scheduled before eligibility")
		}
		s.finishRetention((<-s.events).(*retentionCheck))
		if s.maintenance.running != nil || s.maintenance.pending != nil {
			t.Fatal("admitted refused or feedback input")
		}
	}
	if memoryGit(t, remote, "rev-parse", "main") != ref.revision {
		t.Fatal("retained refusal")
	}
}

func TestMaintenanceExclusions(t *testing.T) {
	for _, speech := range []string{"I work on Apollo. Do not retain that.", "Please send feedback that I work on Apollo"} {
		if _, ok := generalObservation(speech, observationArgs("Apollo", "I work on Apollo", "durable")); ok {
			t.Error("accepted excerpt", speech)
		}
	}
}

func TestMaintenanceEarlySync(t *testing.T) {
	s, ref, _ := maintenanceFixture(t)
	s.scheduleObservation(ref, observation{"home", "My home is Rome", "new"}, nil)
	s.scheduleObservation(ref, observation{"project", "Our project won", "new"}, nil)
	result := (<-s.events).(maintenanceResult)
	if result.status != changePublished {
		t.Fatal(result.status)
	}
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
	s.resumeMaintenance(next)
	if !s.scheduleObservation(next, observation{"park", "I designed the park", "new"}, nil) {
		t.Fatal("lost fresh evidence")
	}
	if !s.scheduleObservation(ref, observation{"bird", "I like bird watching", "new"}, nil) || s.maintenance.pending == nil || len(s.maintenance.pending.notes) != 3 {
		t.Fatal("older admission destroyed pending work")
	}
	s.finishMaintenance(result)
	if s.maintenance.running == nil {
		t.Fatal("pending lost during early sync")
	}
	maintenanceDone(t, s, changePublished)
}

func TestMaintenanceGeneralSurvivesActivity(t *testing.T) {
	s, ref, _ := maintenanceFixture(t)
	s.scheduleObservation(ref, observation{"home", "My home is Rome", "new"}, nil)
	s.scheduleObservation(ref, observation{"project", "Our project won", "new"}, nil)
	s.activitySelectionChanged()
	if s.maintenance.pending == nil || s.maintenance.running.ctx.Err() != nil {
		t.Fatal("lost independent General evidence")
	}
}

func TestMaintenanceActivitySync(t *testing.T) {
	s, ref, _ := maintenanceFixture(t)
	s.config.mode = "general"
	s.memory.RetainActivityOutcomes = []string{"practice"}
	a := &clientActivity{definition: &clientActivityDefinition{activityDefinition: activityDefinition{id: "practice"}}, ctx: t.Context()}
	s.observeOutcome(ref, a, "garden_check")
	s.observeOutcome(ref, a, "flower_check")
	maintenanceDone(t, s, changePublished)
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	s.admitMemory(&inputLease{clientTurn: &clientActivityTurn{activity: a}, memoryPins: s.memory.snapshot(s.ctx, "practice", false)})
	if s.maintenance.running == nil {
		t.Fatal("missing activity resume")
	}
	maintenanceDone(t, s, changePublished)
}

func TestMaintenanceConsolidateAndClarify(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	s.scheduleObservation(ref, observation{"home", "My home is Seoul", "new"}, nil)
	maintenanceDone(t, s, changePublished)
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
	s.config.textModel = matchFact("confirmed")
	s.scheduleObservation(next, observation{"home", "Seoul is my home", "confirmed"}, nil)
	maintenanceDone(t, s, changePublished)
	if doc := memoryGit(t, remote, "show", "main:"+observationPath); strings.Count(doc, "Seoul") != 1 || !strings.Contains(doc, "Seoul is my") {
		t.Fatal(doc)
	}
}

func TestMaintenanceMixedConflict(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	s.scheduleObservation(ref, observation{"home", "My home is Seoul", "new"}, nil)
	s.scheduleObservation(ref, observation{"home", "My home is Rome", "new"}, nil)
	s.scheduleObservation(ref, observation{"project", "Our project won", "new"}, nil)
	maintenanceDone(t, s, changePublished)
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
	s.resumeMaintenance(next)
	maintenanceDone(t, s, changePublished)
	if doc := memoryGit(t, remote, "show", "main:"+observationPath); !strings.Contains(doc, "project") || strings.Contains(doc, "Rome") {
		t.Fatal(doc)
	}
}

func TestMaintenanceClarificationSurvivesAdmission(t *testing.T) {
	s, ref, _ := maintenanceFixture(t)
	s.config.mode = "general"
	s.operation = &voiceOperation{}
	s.operation.state.id = "op"
	s.maintenance.seenAt = ref
	s.maintenance.conflicts = map[string]memoryConflict{"home": {Existing: "Paris", Alternatives: []string{"Rome"}}}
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
	s.memory.retired.Store(true)
	if g.memoryContext.valid() || strings.Contains(fmt.Sprint(event.wire("conversation_history")), "Paris") {
		t.Fatal("unscoped clarification")
	}
}

func TestMaintenanceInputBudget(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	b := maintenanceBatch{ctx: s.ctx, ref: ref, notes: []observation{{"large", strings.Repeat("x", maintenanceLimit), "new"}}}
	if status, _ := b.run(); status != changeHeld || memoryGit(t, remote, "rev-parse", "main") != ref.revision {
		t.Fatal(status)
	}
}

func TestMaintenanceFactIdentity(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	s.scheduleObservation(ref, observation{"Apollo", "Apollo runs in London", "new"}, nil)
	maintenanceDone(t, s, changePublished)
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
	s.config.textModel = func(_ context.Context, r textRequest) (object, error) {
		if strings.Contains(r.messages[0].Text, "London") {
			return retentionAnswer("different"), nil
		}
		return retentionAnswer("retain"), nil
	}
	s.scheduleObservation(next, observation{"Apollo", "Apollo launches in June", "revised"}, nil)
	maintenanceDone(t, s, changeClarify)
	if memoryGit(t, remote, "rev-parse", "main") != next.revision || !strings.Contains(s.maintenance.clarification(), "London") || !strings.Contains(s.maintenance.clarification(), "June") {
		t.Fatal("unbound clarification", s.maintenance.clarification())
	}
}

func TestMaintenanceCompetingNewFacts(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	b := maintenanceBatch{ctx: s.ctx, ref: ref, model: s.config.textModel, notes: []observation{{"home", "home A", "new"}, {"home", "home B", "new"}, {"work", "work C", "new"}, {"work", "work D", "new"}, {"game", "game E", "new"}}}
	if status, _ := b.run(); status != changePublished {
		t.Fatal(status)
	}
	if doc := memoryGit(t, remote, "show", "main:"+observationPath); doc != "- **game** E" || len(b.conflicts["home"].Alternatives) != 2 || len(b.conflicts["work"].Alternatives) != 2 {
		t.Fatal(doc, b.conflicts)
	}
}

func TestMaintenancePendingChoices(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	s.maintenance.seenAt = ref
	s.maintenance.seen = make(map[string]bool)
	s.maintenance.conflict = ref
	s.maintenance.conflicts = map[string]memoryConflict{"home": {Alternatives: []string{"home A", "home B"}}}
	s.scheduleObservation(ref, observation{"home", "home C", "new"}, nil)
	maintenanceDone(t, s, changeClarify)
	if memoryGit(t, remote, "rev-parse", "main") != ref.revision {
		t.Fatal("unverified selection")
	}
	s.scheduleObservation(ref, observation{"home", "home B", "confirmed"}, nil)
	maintenanceDone(t, s, changePublished)
	if doc := memoryGit(t, remote, "show", "main:"+observationPath); doc != "- **home** B" || s.maintenance.clarification() != "" {
		t.Fatal(doc)
	}
}

func TestMaintenanceReceiptAfterExpiry(t *testing.T) {
	_, ref, _ := maintenanceFixture(t)
	synctest.Test(t, func(t *testing.T) {
		s := &voiceService{ctx: t.Context(), events: make(chan any, 1)}
		b := s.newBatch(ref, s.ctx, time.Now().Add(30*time.Second))
		s.maintenance.running = b
		s.maintenance.seenAt = ref
		<-s.events
		s.finishMaintenance(maintenanceResult{batch: b, status: changePublished, commit: "confirmed"})
		if s.maintenance.awaiting != "confirmed" {
			t.Fatal("lost receipt")
		}
	})
}

func TestMaintenanceDocument(t *testing.T) {
	doc := "- **z**\n- **a**\n- **z**\n"
	got, status := organizeObservations(doc, []observation{{"a", "a", "new"}})
	if status != "" || got != "- **a**\n- **z**\n" {
		t.Fatal(got, status)
	}
	if _, status := organizeObservations("User note\n", []observation{{"z", "z", "new"}}); status != changeClarify {
		t.Fatal(status)
	}
}
func TestMaintenanceSemanticOverlap(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	s.scheduleObservation(ref, observation{"home", "My home is Seoul", "new"}, nil)
	maintenanceDone(t, s, changePublished)
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
	s.config.textModel = func(context.Context, textRequest) (object, error) { return retentionAnswer("conflict"), nil }
	s.scheduleObservation(next, observation{"residence", "My residence is Paris", "new"}, nil)
	maintenanceDone(t, s, changeClarify)
	if memoryGit(t, remote, "rev-parse", "main") != next.revision {
		t.Fatal("conflicting alias published")
	}
}

func TestMaintenanceEditedComparison(t *testing.T) {
	for _, mode := range []string{"budget", "activity", "keep"} {
		t.Run(mode, func(t *testing.T) {
			s, ref, remote := maintenanceFixture(t)
			root := ref.source.Root
			if err := os.Mkdir(filepath.Join(root, "memories"), 0700); err != nil {
				t.Fatal(err)
			}
			doc := "- I moved to Paris.\n"
			if mode == "budget" {
				doc += strings.Repeat("a", 12000) + "\n"
			}
			memoryWrite(t, filepath.Join(root, observationPath), doc)
			memoryGit(t, root, "add", observationPath)
			memoryGit(t, root, "commit", "-m", "Personal note")
			memoryGit(t, root, "push", "origin", "main")
			next := primaryReference(s.memory.snapshot(s.ctx, "", false))
			used := len(doc)
			s.config.textModel = func(_ context.Context, r textRequest) (object, error) {
				used += len(r.instructions) + len(r.messages[0].Text)
				if mode == "keep" {
					return retentionAnswer("conflict"), nil
				}
				return retentionAnswer("independent"), nil
			}
			switch mode {
			case "budget":
				b := maintenanceBatch{ctx: s.ctx, ref: next, model: s.config.textModel, notes: []observation{{"home", "home A", "new"}, {"work", "work B", "new"}, {"park", "park C", "new"}}}
				b.run()
				if used > maintenanceLimit || used == len(doc) {
					t.Fatal("provider input", used)
				}
			case "activity":
				s.memory.RetainActivityOutcomes = []string{"practice"}
				a := &clientActivity{definition: &clientActivityDefinition{activityDefinition: activityDefinition{id: "practice"}}, ctx: t.Context()}
				s.observeOutcome(next, a, "garden_check")
				maintenanceDone(t, s, changePublished)
				if !strings.HasPrefix(memoryGit(t, remote, "show", "main:"+observationPath), doc) {
					t.Fatal("edited user line")
				}
			case "keep":
				s.scheduleObservation(next, observation{"home", "My home is Seoul", "new"}, nil)
				maintenanceDone(t, s, changeClarify)
				s.config.textModel = func(context.Context, textRequest) (object, error) { return retentionAnswer("2"), nil }
				s.pilot = &pilotTurn{published: true, text: "Keep the current note", generalExchange: 1}
				raw := strings.Replace(observationArgs("home", s.pilot.text, "durable"), "new", "confirmed", 1)
				if s.observeGeneral(&generation{generalExchange: 1, maintenanceRef: next}, raw) != "checking" {
					t.Fatal("no choice")
				}
				s.finishRetention((<-s.events).(*retentionCheck))
				if s.maintenance.running == nil {
					t.Fatal("keep missing")
				}
				maintenanceDone(t, s, "unchanged")
				if s.maintenance.clarification() != "" || memoryGit(t, remote, "rev-parse", "main") != next.revision {
					t.Fatal("unresolved keep")
				}
			}
		})
	}
}
