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
	s.config.textModel = fixtureProposal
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
	first := observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}
	if !s.scheduleObservation(ref, first, nil) {
		t.Fatal("not admitted")
	}
	<-entered
	if s.scheduleObservation(ref, observation{Topic: "home", Quote: first.Quote, Status: "confirmed"}, nil) || s.scheduleObservation(ref, first, nil) || s.scheduleObservation(ref, observation{Topic: "Seoul", Quote: first.Quote, Status: "new"}, nil) {
		t.Fatal("duplicate")
	}
	for i := 0; i < maintenanceNotes+1; i++ {
		topic := fmt.Sprintf("project %d", i)
		if s.scheduleObservation(ref, observation{Topic: topic, Quote: "We completed " + topic, Status: "new"}, nil) != (i < maintenanceNotes) {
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
	if strings.Count(doc, "We completed") != 8 || strings.Count(doc, "My home") != 1 {
		t.Fatal(doc)
	}
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	next = primaryReference(s.memory.snapshot(t.Context(), "", false))
	s.resumeMaintenance(next)
	if s.maintenance.running != nil {
		t.Fatal("self-trigger")
	}
	if !s.scheduleObservation(next, observation{Topic: "home", Quote: "My home is Rome", Status: "new"}, nil) {
		t.Fatal("new evidence blocked")
	}
	maintenanceDone(t, s, changeClarify)
	if s.maintenance.conflict != next {
		t.Fatal("missing clarification")
	}
	s.config.textModel = matchFact()
	if !s.scheduleObservation(next, observation{Topic: "home", Quote: "My home is Rome", Status: "confirmed"}, nil) {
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
	s.observeOutcome(ref, a, "garden_check", "Inspect the garden")
	if s.maintenance.running != nil {
		t.Fatal("activity without retention")
	}
	s.memory.RetainActivityOutcomes = []string{"practice"}
	s.observeOutcome(ref, a, "garden_check", "Inspect the garden")
	if s.maintenance.running == nil {
		t.Fatal("allowed activity skipped")
	}
	maintenanceDone(t, s, changePublished)
	if !strings.Contains(memoryGit(t, remote, "show", "main:"+observationPath), "Completed a garden inspection during practice") {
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
			if !s.scheduleObservation(ref, observation{Topic: "bench", Quote: "red bench", Status: "new"}, ctx) {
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
	r, remote := changeFixture(t)
	t.Setenv("KIKI_RIO_MEMORY_SOURCES", r.config)
	steps, release := make(chan string, 2), make(chan struct{})
	private := newPrivateTaskEvents()
	f := newRealtimeTransportFixture(t, privateTaskFixtureListener, nil, func(cfg *serviceConfig) {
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
		pin := memoryGit(t, r.Sources[0].Root, "rev-parse", "HEAD")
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
	close(release)
	if status := <-steps; status != changePublished {
		t.Fatal(status)
	}
	if doc := memoryGit(t, remote, "show", "main:"+observationPath); doc != "- My home is Seoul" {
		t.Fatal(doc)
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
	r, _ := changeFixture(t)
	t.Setenv("KIKI_RIO_MEMORY_SOURCES", r.config)
	f := newRealtimeTransportFixture(t, settingsFixture, nil, func(c *serviceConfig) { c.textModel = fixtureProposal }, realtimeTestTransport{eventDriven: true})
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
	b := maintenanceBatch{ctx: ctx, ref: ref, model: s.config.textModel, notes: []observation{{Topic: "home", Quote: "My home is Seoul", Status: "new"}}}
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
	s.scheduleObservation(ref, observation{Topic: "garden", Quote: "garden completed", Status: "new"}, ctx)
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}, nil)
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
	b := maintenanceBatch{ctx: s.ctx, ref: next, notes: []observation{{Topic: "home", Quote: "My home is Seoul", Status: "new"}}, model: func(_ context.Context, r textRequest) (object, error) {
		return retentionAnswer(`{"questions":[{"item":1,"question":"Which city is home?"}]}`), nil
	}}
	if status, _ := b.run(); status != changeClarify || memoryGit(t, remote, "rev-parse", "main") != next.revision {
		t.Fatal(status)
	}
}

func TestMaintenanceDedupCapacity(t *testing.T) {
	s, ref, _ := maintenanceFixture(t)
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
	maintenanceDone(t, s, changePublished)
}

func TestMaintenanceStoredChoice(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}, nil)
	maintenanceDone(t, s, changePublished)
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
	s.scheduleObservation(next, observation{Topic: "home", Quote: "My home is Rome", Status: "new"}, nil)
	maintenanceDone(t, s, changeClarify)
	if !s.scheduleObservation(next, observation{Topic: "home", Quote: "My home is Seoul", Status: "confirmed"}, nil) {
		t.Fatal("blocked choice")
	}
	maintenanceDone(t, s, "unchanged")
	if s.maintenance.clarification() != "" || memoryGit(t, remote, "rev-parse", "main") != next.revision {
		t.Fatal("unresolved choice")
	}
}
func TestMaintenanceExternalSync(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}, nil)
	s.config.textModel = func(_ context.Context, r textRequest) (object, error) {
		if len(r.messages) != 1 || !strings.Contains(r.messages[0].Text, "Paris") || !strings.Contains(r.messages[0].Text, "park") {
			return nil, errTextInvalid
		}
		return fixtureProposal(context.Background(), r)
	}
	s.scheduleObservation(ref, observation{Topic: "garden", Quote: "I designed the garden", Status: "new"}, nil)
	result := (<-s.events).(maintenanceResult)
	if result.status != changePublished {
		t.Fatal(result.status)
	}
	root := ref.source.Root
	memoryGit(t, root, "pull", "--ff-only", "origin", "main")
	s.resumeMaintenance(primaryReference(s.memory.snapshot(s.ctx, "", false)))
	memoryWrite(t, filepath.Join(root, observationPath), "- My **home** is Paris\n")
	memoryGit(t, root, "commit", "-am", "User correction")
	memoryGit(t, root, "push", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
	s.resumeMaintenance(next)
	if !s.scheduleObservation(next, observation{Topic: "park", Quote: "I designed the park", Status: "new"}, nil) {
		t.Fatal("rejected current evidence")
	}
	s.finishMaintenance(result)
	if s.maintenance.running == nil {
		t.Fatal("lost current evidence")
	}
	maintenanceDone(t, s, changePublished)
	if doc := memoryGit(t, remote, "show", "main:"+observationPath); doc != "- My **home** is Paris\n- I designed the garden\n- I designed the park" {
		t.Fatal(doc)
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
	s, ref, remote := maintenanceFixture(t)
	for _, reason := range []string{"declined", "feedback", "transient", "private"} {
		s.pilot = &pilotTurn{generalExchange: 1, published: true, text: "I work on Apollo. Do not retain that."}
		if s.observeGeneral(&generation{generalExchange: 1, maintenanceRef: ref}, observationArgs("job", "I work on Apollo", reason)) != "skipped" || s.maintenance.running != nil || s.maintenance.pending != nil {
			t.Fatal(reason)
		}
	}
	if memoryGit(t, remote, "rev-parse", "main") != ref.revision {
		t.Fatal("retained refusal")
	}
}

func TestMaintenanceMixedSpeech(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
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
	maintenanceDone(t, s, changePublished)
	if got := memoryGit(t, remote, "show", "main:"+observationPath); got != "- The user hopes to fly on weekends." {
		t.Fatal(got)
	}
}

func TestMaintenanceEarlySync(t *testing.T) {
	s, ref, _ := maintenanceFixture(t)
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Rome", Status: "new"}, nil)
	s.scheduleObservation(ref, observation{Topic: "project", Quote: "Our project won", Status: "new"}, nil)
	result := (<-s.events).(maintenanceResult)
	if result.status != changePublished {
		t.Fatal(result.status)
	}
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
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
	maintenanceDone(t, s, changePublished)
}

func TestMaintenanceGeneralSurvivesActivity(t *testing.T) {
	s, ref, _ := maintenanceFixture(t)
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Rome", Status: "new"}, nil)
	s.scheduleObservation(ref, observation{Topic: "project", Quote: "Our project won", Status: "new"}, nil)
	s.activitySelectionChanged()
	if s.maintenance.pending == nil || s.maintenance.running.ctx.Err() != nil {
		t.Fatal("lost independent General evidence")
	}
}

func TestMaintenanceActivitySync(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	s.config.mode = "general"
	s.memory.RetainActivityOutcomes = []string{"practice"}
	a := &clientActivity{definition: &clientActivityDefinition{activityDefinition: activityDefinition{id: "practice"}}, ctx: t.Context()}
	s.observeOutcome(ref, a, "garden_check", "Inspect the garden")
	s.observeOutcome(ref, a, "flower_check")
	maintenanceDone(t, s, changePublished)
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	s.admitMemory(&inputLease{clientTurn: &clientActivityTurn{activity: a}, memoryPins: s.memory.snapshot(s.ctx, "practice", false)})
	if s.maintenance.running == nil {
		t.Fatal("missing activity resume")
	}
	maintenanceDone(t, s, changePublished)
	if memoryGit(t, remote, "show", "main:"+observationPath) != "- Completed a garden inspection during practice" {
		t.Fatal("replaced prior document")
	}
}

func TestMaintenanceConsolidateAndClarify(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}, nil)
	maintenanceDone(t, s, changePublished)
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
	memoryWrite(t, filepath.Join(ref.source.Root, observationPath), "- My home is Seoul\n- I live in Seoul\n- I read Dune\n")
	memoryGit(t, ref.source.Root, "commit", "-am", "Additional note")
	memoryGit(t, ref.source.Root, "push", "origin", "main")
	next = primaryReference(s.memory.snapshot(s.ctx, "", false))
	s.config.textModel = func(_ context.Context, r textRequest) (object, error) {
		if !strings.Contains(r.messages[0].Text, "I live in Seoul") {
			return nil, errTextInvalid
		}
		return retentionAnswer(`{"changes":[{"document":1,"markdown":"- Seoul is my home\n- I read Dune\n","evidence":[1]}]}`), nil
	}
	s.scheduleObservation(next, observation{Topic: "home", Quote: "Seoul is my home", Status: "confirmed"}, nil)
	maintenanceDone(t, s, changePublished)
	if doc := memoryGit(t, remote, "show", "main:"+observationPath); strings.Count(doc, "Seoul") != 1 || !strings.Contains(doc, "Seoul is my") || !strings.Contains(doc, "- I read Dune") {
		t.Fatal(doc)
	}
}

func TestMaintenanceOverlappingEdits(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	root := ref.source.Root
	doc := "- I work remotely\n- I work from home\n\nI enjoy books.\nUnrelated note.\n"
	memoryWrite(t, filepath.Join(root, "guide.md"), doc)
	memoryGit(t, root, "commit", "-am", "Related notes")
	memoryGit(t, root, "push", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
	b := maintenanceBatch{ctx: s.ctx, ref: next, notes: []observation{
		{Topic: "schedule", Quote: "I work remotely only on Fridays", Status: "revised"},
		{Topic: "office", Quote: "I work from home", Status: "confirmed"},
		{Topic: "hobby", Quote: "I enjoy novels", Status: "revised"},
	}, model: func(context.Context, textRequest) (object, error) {
		return retentionAnswer(`{"changes":[{"document":1,"markdown":"* I work remotely\n\nI enjoy novels.\nUnrelated note.\n","evidence":[2,3]}],"questions":[{"item":1,"question":"Is remote work limited to Fridays?"}]}`), nil
	}}
	if status, _ := b.run(); status != changePublished {
		t.Fatal(status)
	}
	if got := memoryGit(t, remote, "show", "main:guide.md"); got != "* I work remotely\n\nI enjoy novels.\nUnrelated note." {
		t.Fatal(got)
	}
}

func TestMaintenanceMixedConflict(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}, nil)
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Rome", Status: "new"}, nil)
	s.scheduleObservation(ref, observation{Topic: "project", Quote: "Our project won", Status: "new"}, nil)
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
	s.memory.retired.Store(true)
	if g.memoryContext.valid() || strings.Contains(fmt.Sprint(event.wire("conversation_history")), "Paris") {
		t.Fatal("unscoped clarification")
	}
}

func TestMaintenanceInputBudget(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	b := maintenanceBatch{ctx: s.ctx, ref: ref, notes: []observation{{Topic: "large", Quote: strings.Repeat("x", maintenanceLimit), Status: "new"}}}
	if status, _ := b.run(); status != changeHeld || memoryGit(t, remote, "rev-parse", "main") != ref.revision {
		t.Fatal(status)
	}
}

func TestMaintenanceFactIdentity(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	s.scheduleObservation(ref, observation{Topic: "Apollo", Quote: "Apollo runs in London", Status: "new"}, nil)
	maintenanceDone(t, s, changePublished)
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
	s.config.textModel = func(_ context.Context, r textRequest) (object, error) {
		if strings.Contains(r.messages[0].Text, "London") {
			return retentionAnswer(`{"questions":[{"item":1,"question":"Does June refer to the London launch?"}]}`), nil
		}
		return retentionAnswer("retain"), nil
	}
	s.scheduleObservation(next, observation{Topic: "Apollo", Quote: "Apollo launches in June", Status: "revised"}, nil)
	maintenanceDone(t, s, changeClarify)
	if memoryGit(t, remote, "rev-parse", "main") != next.revision || !strings.Contains(s.maintenance.clarification(), "London") || !strings.Contains(s.maintenance.clarification(), "June") {
		t.Fatal("unbound clarification", s.maintenance.clarification())
	}
}

func TestMaintenanceCompetingNewFacts(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	b := maintenanceBatch{ctx: s.ctx, ref: ref, model: s.config.textModel, notes: []observation{{Topic: "home", Quote: "home A", Status: "new"}, {Topic: "home", Quote: "home B", Status: "new"}, {Topic: "work", Quote: "work C", Status: "new"}, {Topic: "work", Quote: "work D", Status: "new"}, {Topic: "game", Quote: "game E", Status: "new"}}}
	if status, _ := b.run(); status != changePublished {
		t.Fatal(status)
	}
	if doc := memoryGit(t, remote, "show", "main:"+observationPath); doc != "- game E" || b.conflicts["home"] == "" || b.conflicts["work"] == "" {
		t.Fatal(doc, b.conflicts)
	}
}

func TestMaintenancePendingChoices(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	s.maintenance.seenAt = ref
	s.maintenance.seen = make(map[string]bool)
	s.maintenance.conflict = ref
	s.maintenance.conflicts = map[string]string{"home": "home A or home B?"}
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "home C", Status: "new"}, nil)
	maintenanceDone(t, s, changeClarify)
	if memoryGit(t, remote, "rev-parse", "main") != ref.revision {
		t.Fatal("unverified selection")
	}
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "home B", Status: "confirmed"}, nil)
	maintenanceDone(t, s, changePublished)
	if doc := memoryGit(t, remote, "show", "main:"+observationPath); doc != "- home B" || s.maintenance.clarification() != "" {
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

func TestMaintenanceDocumentTargets(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	for _, reply := range []string{
		"Here is the plan.",
		`{"changes":[{"document":-1,"evidence":[1],"markdown":"a"}],"unchanged":[1]}`,
		`{"changes":[{"document":1,"evidence":[1],"markdown":"a"},{"document":1,"evidence":[1],"markdown":"b"}]}`,
		`{"changes":[{"document":99,"evidence":[1],"markdown":"a"}]}`,
		`{"changes":[{"document":1,"evidence":[2],"markdown":"a"}]}`,
		`{"changes":[{"document":1,"evidence":[1],"markdown":""}]}`,
	} {
		b := maintenanceBatch{ctx: s.ctx, ref: ref, notes: []observation{{Topic: "garden", Quote: "I designed the garden", Status: "new"}}, model: func(context.Context, textRequest) (object, error) { return retentionAnswer(reply), nil }}
		if status, _ := b.run(); status != changeHeld || memoryGit(t, remote, "rev-parse", "main") != ref.revision {
			t.Fatal(reply, status)
		}
	}
}
func TestMaintenanceSemanticOverlap(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}, nil)
	maintenanceDone(t, s, changePublished)
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
	s.config.textModel = func(context.Context, textRequest) (object, error) {
		return retentionAnswer(`{"questions":[{"item":1,"question":"Which city is home?"}]}`), nil
	}
	s.scheduleObservation(next, observation{Topic: "residence", Quote: "My residence is Paris", Status: "new"}, nil)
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
				if s.maintenance.clarification() != "" || memoryGit(t, remote, "rev-parse", "main") != next.revision {
					t.Fatal("unresolved keep")
				}
			}
		})
	}
}
func TestMaintenanceOutboxContext(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	root := ref.source.Root
	host := filepath.Join(root, "reports", strings.Repeat("a", 64))
	if err := os.MkdirAll(host, 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(host, "outbox.db"), "")
	path := filepath.ToSlash(filepath.Join("reports", filepath.Base(host), "private-report.md"))
	memoryWrite(t, filepath.Join(root, path), "Restricted content")
	memoryGit(t, root, "add", path)
	memoryGit(t, root, "commit", "-m", "Tracked report")
	memoryGit(t, root, "push", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
	b := maintenanceBatch{ctx: s.ctx, ref: next, targets: []memoryHit{{source: next.source, Version: next.revision, Generation: next.source.generation, Target: "citation", Path: path}}, notes: []observation{{Topic: "garden", Quote: "I designed the garden", Status: "new"}}, model: func(ctx context.Context, r textRequest) (object, error) {
		input := r.messages[0].Text
		if strings.Contains(input, "private-report") || strings.Contains(input, "Restricted content") {
			t.Fatal("disclosed outbox")
		}
		return fixtureProposal(ctx, r)
	}}
	if status, _ := b.run(); status != changePublished || memoryGit(t, remote, "show", "main:"+path) != "Restricted content" {
		t.Fatal(status)
	}
}

func TestMaintenanceExplicitConflict(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
	if status := admittedJob(t, s.memory, "explicit").apply(t.Context(), strings.Replace(addNote, "Blue boat", "My home is Seoul", 1)); status != changePublished {
		t.Fatal(status)
	}
	memoryGit(t, ref.source.Root, "pull", "--ff-only", "origin", "main")
	root := ref.source.Root
	memoryWrite(t, filepath.Join(root, "large.md"), strings.Repeat("x", maintenanceLimit+1))
	memoryWrite(t, filepath.Join(root, "bad.md"), "\xff")
	memoryGit(t, root, "add", "large.md", "bad.md")
	memoryGit(t, root, "commit", "-m", "Unrelated notes")
	memoryGit(t, root, "push", "origin", "main")
	next := primaryReference(s.memory.snapshot(s.ctx, "", false))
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
	if status, _ := b.run(); status != changePublished || calls != 1 || len(b.conflicts) != 1 {
		t.Fatal(status, calls, b.conflicts)
	}
	if doc := memoryGit(t, remote, "show", "main:"+observationPath); doc != "- I designed the garden" {
		t.Fatal(doc)
	}
}

func TestMaintenanceDifferentTopics(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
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
	status, commit := b.run()
	s.finishMaintenance(maintenanceResult{b, status, commit})
	if status != changeClarify || len(s.maintenance.conflicts) != 1 || s.maintenance.conflicts["home"] == "" {
		t.Fatal("split choices", s.maintenance.conflicts)
	}
	s.scheduleObservation(ref, observation{Topic: "home", Quote: "My residence is Paris", Status: "confirmed"}, nil)
	maintenanceDone(t, s, changePublished)
	if doc := memoryGit(t, remote, "show", "main:"+observationPath); doc != "- My residence is Paris" {
		t.Fatal(doc)
	}
}
func TestMaintenanceExternalBaseline(t *testing.T) {
	for _, advance := range []bool{false, true} {
		t.Run(fmt.Sprint("advance=", advance), func(t *testing.T) {
			s, ref, remote := maintenanceFixture(t)
			root := ref.source.Root
			s.scheduleObservation(ref, observation{Topic: "home", Quote: "My home is Seoul", Status: "new"}, nil)
			maintenanceDone(t, s, changePublished)
			memoryGit(t, root, "pull", "--ff-only", "origin", "main")
			next := primaryReference(s.memory.snapshot(s.ctx, "", false))
			edit := func() {
				memoryGit(t, root, "mv", observationPath, "profile.md")
				memoryWrite(t, filepath.Join(root, "profile.md"), "# Personal\n\n* My home is Seoul. My favorite book is Dune.\n\nUnrelated paragraph.\n")
				memoryGit(t, root, "commit", "-am", "Formatting and punctuation")
				memoryGit(t, root, "push", "origin", "main")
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
				next = primaryReference(s.memory.snapshot(s.ctx, "", false))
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
			if !s.scheduleObservation(next, observation{Topic: "home", Quote: "My home is Rome", Status: "revised"}, nil) {
				t.Fatal("not admitted")
			}
			if advance {
				<-entered
				edit()
				close(release)
			}
			maintenanceDone(t, s, changePublished)
			if doc := memoryGit(t, remote, "show", "main:profile.md"); doc != "# Personal\n\n* My home is Rome. My favorite book is Dune.\n\nUnrelated paragraph." {
				t.Fatal(doc)
			}
			if parent := memoryGit(t, remote, "show", "main^:profile.md"); !strings.Contains(parent, "Seoul.") {
				t.Fatal("stale publication", parent)
			}
		})
	}
}
func TestMaintenancePartialWithdrawal(t *testing.T) {
	r, remote := changeFixture(t)
	root := r.Sources[0].Root
	memoryWrite(t, filepath.Join(root, "guide.md"), "My home is Seoul. My favorite book is Dune.\n")
	memoryGit(t, root, "commit", "-am", "Separate facts")
	memoryGit(t, root, "push", "origin", "main")
	raw := `{"action":"correct","original":"My home is Seoul","text":"My home is Paris"}`
	if got := admittedJob(t, r, "partial").apply(t.Context(), raw); got != "published_pending_local_sync" {
		t.Fatal(got)
	}
	restarted, err := loadMemory(t.Context(), r.config)
	if err != nil {
		t.Fatal(err)
	}
	primarySearch(t, restarted, "Seoul", 0)
	primarySearch(t, restarted, "Paris", 0)
	primarySearch(t, restarted, "Dune", 0)
	memoryGit(t, root, "pull", "--ff-only", "origin", "main")
	primarySearch(t, restarted, "Dune", 1)
	if !strings.Contains(memoryGit(t, remote, "show", "main:guide.md"), "Paris. My favorite book is Dune.") {
		t.Fatal("changed adjacent fact")
	}
}

func TestMaintenanceScopedWithdrawal(t *testing.T) {
	r, remote := changeFixture(t)
	p := r.Sources[0]
	root := p.Root
	memoryWrite(t, filepath.Join(root, "park.md"), "Green park\n")
	memoryGit(t, root, "add", "park.md")
	memoryGit(t, root, "commit", "-m", "Independent memory")
	memoryGit(t, root, "push", "origin", "main")
	secondary := &memorySource{ID: "reference", Kind: "git", Root: root, Permission: "read_write"}
	r = memoryFixture(t, p, secondary)
	r.Limits.Millis = 60000
	prior := primarySearch(t, r, "bench", 2)
	delayed := primaryReference(r.snapshot(t.Context(), "", false))
	if got := admittedJob(t, r, "withdraw").apply(t.Context(), forgetNote); got != "published_pending_local_sync" {
		t.Fatal(got)
	}
	if delayed.valid() || prior.scope.valid() {
		t.Fatal("old context reused")
	}
	restarted, err := loadMemory(t.Context(), r.config)
	if err != nil {
		t.Fatal(err)
	}
	restarted.Limits.Millis = 60000
	if restarted.lookup("") == nil {
		t.Fatal("entire registration held")
	}
	primarySearch(t, restarted, "bench", 0)
	primarySearch(t, restarted, "Green park", 2)
	if got := admittedJob(t, restarted, "add").apply(t.Context(), addNote); got != changePublished {
		t.Fatal("independent addition", got)
	}
	s := &voiceService{ctx: t.Context(), memory: restarted, events: make(chan any, 4)}
	s.config.textModel = fixtureProposal
	fresh := primaryReference(restarted.snapshot(t.Context(), "", false))
	if !s.scheduleObservation(fresh, observation{Topic: "garden", Quote: "I designed the garden", Status: "new"}, nil) {
		t.Fatal("independent observation")
	}
	maintenanceDone(t, s, changePublished)
	if doc := memoryGit(t, remote, "show", "main:guide.md"); strings.Contains(doc, "bench") {
		t.Fatal("resurrected forgotten content")
	}
	memoryGit(t, root, "pull", "--ff-only", "origin", "main")
	s.memory, err = loadMemory(t.Context(), r.config)
	if err != nil || !s.memory.Sources[0].unblocked() {
		t.Fatal("reconciliation", err)
	}
	s.memory.Limits.Millis = 60000
	current := primaryReference(s.memory.snapshot(t.Context(), "", false))
	if !s.scheduleObservation(current, observation{Topic: "bench", Quote: "I designed the red bench", Status: "new"}, nil) {
		t.Fatal("blacklisted fresh evidence")
	}
	maintenanceDone(t, s, changePublished)
	if !strings.Contains(memoryGit(t, remote, "show", "main:"+observationPath), "red bench") {
		t.Fatal("missing fresh evidence")
	}
}
func TestMaintenancePendingQuestions(t *testing.T) {
	s, ref, _ := maintenanceFixture(t)
	s.resumeMaintenance(ref)
	s.maintenance.conflict = ref
	s.maintenance.conflicts = map[string]string{}
	for i := range maintenanceNotes {
		s.maintenance.conflicts[fmt.Sprint(i)] = "A or B?"
	}
	if !s.scheduleObservation(ref, observation{Topic: "garden", Quote: "I designed a garden", Status: "new"}, nil) {
		t.Fatal("unrelated evidence blocked")
	}
	maintenanceDone(t, s, changePublished)
}

func TestMaintenanceNestedWithdrawal(t *testing.T) {
	r, _ := changeFixture(t)
	p := r.Sources[0]
	nested := filepath.Join(p.Root, "notes")
	if err := os.Mkdir(nested, 0700); err != nil {
		t.Fatal(err)
	}
	file := filepath.Join(nested, "profile.md")
	memoryWrite(t, file, "Old profile\n")
	memoryGit(t, p.Root, "add", "notes/profile.md")
	memoryGit(t, p.Root, "commit", "-m", "Profile")
	r = memoryFixture(t, p, &memorySource{ID: "notes", Kind: "directory", Root: nested, Permission: "read_write"})
	prior := primarySearch(t, r, "Old profile", 2)
	if _, err := r.Sources[0].withdraw(t.Context(), memoryGit(t, p.Root, "rev-parse", "HEAD"), "notes/profile.md", ""); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, file, "Old profile\nFormatting edit\n")
	if prior.scope.valid() {
		t.Fatal("old Rio result survived withdrawal")
	}
	fresh := primarySearch(t, r, "Formatting edit", 1)
	if fresh.lookup.hits[0].source != r.Sources[1] {
		t.Fatal("lost independent registration")
	}
}

func TestMaintenanceOfflineOrder(t *testing.T) {
	r, remote := changeFixture(t)
	offline := remote + "-offline"
	if err := os.Rename(remote, offline); err != nil {
		t.Fatal(err)
	}
	if got := admittedJob(t, r, "offline").apply(t.Context(), forgetNote); got != changePending {
		t.Fatal(got)
	}
	if err := os.Rename(offline, remote); err != nil {
		t.Fatal(err)
	}
	if got := admittedJob(t, r, "add").apply(t.Context(), addNote); got != changePublished {
		t.Fatal(got)
	}
	if strings.Contains(memoryGit(t, remote, "show", "main:guide.md"), "bench") {
		t.Fatal("withdrawal stranded")
	}
}
func TestMaintenanceOfflineDivergence(t *testing.T) {
	r, remote := changeFixture(t)
	other := t.TempDir()
	memoryGit(t, other, "clone", remote, ".")
	offline := remote + "-offline"
	if err := os.Rename(remote, offline); err != nil {
		t.Fatal(err)
	}
	if got := admittedJob(t, r, "offline").apply(t.Context(), forgetNote); got != changePending {
		t.Fatal(got)
	}
	if err := os.Rename(offline, remote); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(other, "park.md"), "User garden")
	memoryGit(t, other, "add", "park.md")
	memoryGit(t, other, "commit", "-m", "User edit")
	memoryGit(t, other, "push", "origin", "main")
	head := memoryGit(t, remote, "rev-parse", "main")
	if got := admittedJob(t, r, "add").apply(t.Context(), addNote); got != changeHeld || memoryGit(t, remote, "rev-parse", "main") != head {
		t.Fatal(got)
	}
	primarySearch(t, r, "bench", 0)
	memoryGit(t, r.Sources[0].Root, "pull", "--ff-only", "origin", "main")
	primarySearch(t, r, "User garden", 1)
	primarySearch(t, r, "bench", 0)
}
func TestMaintenanceIndependentFilename(t *testing.T) {
	r, _ := changeFixture(t)
	p := r.Sources[0]
	nested := filepath.Join(p.Root, "notes")
	if err := os.Mkdir(nested, 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(nested, "guide.md"), "Independent note\n")
	r = memoryFixture(t, p, &memorySource{ID: "notes", Kind: "directory", Root: nested, Permission: "read_write"}, &memorySource{ID: "same", Kind: "directory", Root: p.Root, Permission: "read_write"})
	_, targetVersion, err := r.Sources[2].document(t.Context(), "guide.md", "", 1024)
	if err != nil {
		t.Fatal(err)
	}
	secondary := r.Sources[1]
	_, version, err := secondary.document(t.Context(), "guide.md", "", 1024)
	if err != nil {
		t.Fatal(err)
	}
	if got := admittedJob(t, r, "correction").apply(t.Context(), correctNote); got != "published_pending_local_sync" {
		t.Fatal(got)
	}
	if _, _, err := secondary.document(t.Context(), "guide.md", "", 1024); err != nil {
		t.Error("independent read", err)
	}
	sourceCommand(t, r.config, true, "Updated note\n", "edit", "notes", r.Revision, "guide.md", version)
	for _, op := range []string{"edit", "delete"} {
		sourceCommand(t, r.config, false, "Overwrite", op, "same", r.Revision, "guide.md", targetVersion)
	}
	primarySearch(t, r, "Updated note", 2)
}

func TestMaintenanceMixedAnswerAdvance(t *testing.T) {
	s, ref, remote := maintenanceFixture(t)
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
	root := ref.source.Root
	memoryWrite(t, filepath.Join(root, "guide.md"), "User edit")
	memoryGit(t, root, "commit", "-am", "User edit")
	memoryGit(t, root, "push", "origin", "main")
	close(release)
	maintenanceDone(t, s, changePublished)
	if got := memoryGit(t, remote, "show", "main:"+observationPath); got != "- I designed the garden" {
		t.Fatal(got)
	}
}
