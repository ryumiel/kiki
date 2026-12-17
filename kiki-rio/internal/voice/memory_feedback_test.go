package voice

import (
	"bufio"
	"context"
	"encoding/json"
	"net"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

const recordFeedback = `{"action":"add","original":"","text":"단위가 빠졌어","category":"feedback","sync_after_save":true}`

func TestMemorySaveOptions(t *testing.T) {
	for _, args := range []string{
		`{"action":"add","text":"x","category":"instruction"}`,
		`{"action":"add","text":"x","category":null}`,
		`{"action":"add","text":"x","sync_after_save":null}`,
		`{"action":"add","text":"x","sync_after_save":"true"}`,
		`{"action":"add","text":"x","sync_after_save":true,"sync_after_save":false}`,
		`{"action":"correct","original":"x","text":"y","sync_after_save":true}`,
		`{"action":"forget","original":"x","category":"feedback"}`,
		`{"action":"add","text":"x","sync_after_save":true,"branch":"other"}`,
	} {
		if _, ok := parseMemoryEdit(args); ok {
			t.Fatal(args)
		}
	}
}

func TestRecordAndSyncPrimary(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	ctx := t.Context()
	first := admittedJob(t, r, "first")
	if got := first.executeChange(ctx, recordFeedback); got["status"] != changeCommitted || got["sync_status"] != "pushed" {
		t.Fatal(got)
	}
	if got := first.executeChange(ctx, recordFeedback); got["sync_status"] != "skipped" {
		t.Fatal(got)
	}
	developer := t.TempDir()
	memoryGit(t, developer, "clone", remote, ".")
	check := func(j *memoryJob, want string) {
		t.Helper()
		b, err := os.ReadFile(filepath.Join(developer, "memories", j.id+".md"))
		if err != nil || strings.ReplaceAll(string(b), "\r\n", "\n") != want {
			t.Fatal(string(b), err)
		}
	}
	check(first, feedbackHeader+"단위가 빠졌어\n")
	second := admittedJob(t, r, "second")
	if got := second.executeChange(ctx, `{"action":"add","original":"","text":"문서에 ‘동기화해 줘’","sync_after_save":false}`); got["status"] != changeCommitted || got["sync_status"] != nil {
		t.Fatal(got)
	}
	if got := second.executeChange(ctx, recordFeedback); got["status"] != changeHeld || got["sync_status"] != "skipped" {
		t.Fatal(got)
	}
	if memoryGit(t, remote, "rev-list", "--count", "main") != "2" {
		t.Fatal("implicit sync or duplicate")
	}
	requestSync(t, r, "sync", "pushed")
	memoryGit(t, developer, "pull", "--ff-only")
	check(second, "문서에 ‘동기화해 줘’\n")
	check(first, feedbackHeader+"단위가 빠졌어\n")
}

func TestRecordAndSyncRevoked(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	j := admittedJob(t, r, "revoked")
	j.source.primary.checkpoint = func(step string) {
		if step == "committed" {
			r.Retire()
		}
	}
	got := j.executeChange(t.Context(), recordFeedback)
	if got["status"] != changeCommitted || got["sync_status"] != changeHeld || memoryGit(t, remote, "rev-parse", "main") != j.base {
		t.Fatal(got)
	}
	for _, activity := range []string{"", "dcs"} {
		var receipt object
		p := &voiceAttachment{attachment: &attachment{session: &conversation{id: "test"}, send: func(m object) error { receipt = m; return nil }}}
		turn := &memoryTurn{scope: &memoryScope{registry: r, activity: activity}, pending: &calls.Call{Name: "memory_change"}}
		g := &generation{memory: turn, origin: p, epoch: &deliveryEpoch{}, stop: func() {}}
		op := &voiceOperation{cancel: func() {}, writes: make(chan providerAction, 1)}
		s := &voiceService{current: p, generation: g, operation: op}
		s.finishMemory(memoryCompletion{turn, g, turn.pending, got})
		if receipt["text"] != "Memory change: committed_local, sync: held" || len(op.writes) != 0 || s.operation != nil {
			t.Fatal(activity, receipt)
		}
	}
}

func TestRecordAndSyncPartial(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	root := r.Sources[0].Root
	memoryGit(t, root, "remote", "remove", "origin")
	j := admittedJob(t, r, "partial")
	if got := j.executeChange(t.Context(), recordFeedback); got["status"] != changeCommitted || got["sync_status"] != "origin_unavailable" {
		t.Fatal(got)
	}
	memoryGit(t, root, "remote", "add", "origin", remote)
	requestSync(t, r, "sync", "pushed")
	if memoryGit(t, remote, "rev-list", "--count", "main") != "2" {
		t.Fatal("unexpected retry")
	}
	stale := admittedJob(t, r, "stale")
	memoryGit(t, root, "commit", "--allow-empty", "-m", "external")
	if got := stale.executeChange(t.Context(), recordFeedback); got["status"] != changeHeld || got["sync_status"] != "skipped" {
		t.Fatal(got)
	}
	if got := stale.syncDirection(t.Context(), "sync", stale.base); got != changeHeld {
		t.Fatal(got)
	}
	if memoryGit(t, remote, "rev-list", "--count", "main") != "2" {
		t.Fatal("sent unrelated commit")
	}
}

func memoryClockBinding() object {
	return object{"core_instance_id": "local-runtime", "mission_id": "local-mission", "generation": 1, "player_revision": 1}
}

func TestMemoryUnavailableInstructions(t *testing.T) {
	other := stationFiles(t, "private", "restricted")
	other.Activity = "training"
	registered := decisionRegistry(t, other)
	if registered.lookup("training") == nil {
		t.Fatal("missing activity grant")
	}
	for _, registry := range []*memoryRegistry{nil, registered} {
		for _, activity := range []string{"", "dcs"} {
			s := voiceService{memory: registry, config: serviceConfig{mode: "general"}}
			s.activities.selection.ID = activity
			turn := s.admitMemory(&inputLease{utterance: 1})
			if turn != nil {
				t.Fatal("unexpected lookup")
			}
			c := realtimeCreate{}
			if activity != "" {
				c.route = &dcsTurn{relayTools: []object{}, catalog: &publicationTurn{}}
				c.dcsFirst = true
			}
			action := s.providerInteraction(&voiceOperation{}, providerAction{providerActionID: providerActionID{kind: providerCreate}, memory: turn, route: c.route})
			d := c.definition(action)
			if !strings.Contains(d.Instructions, "No writable Primary") {
				t.Errorf("missing failure notice for %q", activity)
			}
		}
	}
}

func joinMemoryActivity(t *testing.T, ln net.Listener) (peer, object) {
	t.Helper()
	conn, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	if err := conn.SetDeadline(time.Now().Add(30 * time.Second)); err != nil {
		t.Fatal(err)
	}
	p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	p.send(object{"type": "hello", "request_id": 1, "version": 3, "optional_features": []string{activityFeature, coreRelayFeature, capabilityFeature, voiceHandoffFeature}})
	p.read("hello_reply")
	p.read("status")
	initial := p.read("conversation_snapshot")
	p.read("conversation_ready")
	p.read("capability_availability")
	p.read(voiceStateType)
	p.read("activity_state")
	clock := object{"id": "fixture-clock", "readOnly": true, "purpose": "mission_time", "tool": dcsTool("read_simulator_clock", "Read the current simulator clock.", object{})}
	p.send(object{"type": coreRelayPublish, "context": object{}, "request_id": 10, "core_instance_id": "local-runtime", "capabilities": []object{clock}, "mission_state": object{"status": "current", "binding": memoryClockBinding()}, "observation_validity": object{"test": "v1"}})
	if result := p.read("core_relay_publish_reply"); result["result"] != "ok" {
		t.Fatal(result)
	}
	p.read("activity_state")
	p.send(object{"type": activityRequest, "request_id": 11, "conversation_id": initial["conversation_id"], "activity": "dcs", "op": "start", "activity_revision": "0"})
	p.read("activity_state")
	if result := p.read("activity_reply"); result["result"] != "ok" {
		t.Fatal(result)
	}
	return p, initial
}

func TestRegisteredGeneralSaveClock(t *testing.T) {
	for _, mode := range []string{"saved", "held", "Grok", "blocked-edit", "Grok-blocked-edit"} {
		t.Run(mode, func(t *testing.T) {
			grok, held := strings.HasPrefix(mode, "Grok"), mode == "held"
			blockedEdit := strings.HasSuffix(mode, "blocked-edit")
			var r *memoryRegistry
			var remote string
			var configure func(*serviceConfig)
			var requests atomic.Int32
			if blockedEdit {
				primary, origin := changeRepositories(t)
				remote = origin
				r = memoryBindings(commandRegistration(t, memoryConfig(t, primary)))
				// Fill the supported lookup budget before the verified edit. The change
				// result uses sequence 255, so the separate answer must reach 256.
				limits := r.Limits
				limits.Calls, limits.Output, limits.Millis = 254, maxLine/2, 30000
				raw, err := json.Marshal(object{"sources": r.Sources, "limits": limits})
				if err != nil {
					t.Fatal(err)
				}
				memoryWrite(t, r.Path(), string(raw))
				t.Setenv("KIKI_RIO_MEMORY_SOURCES", r.Path())
			} else {
				r = maintenancePin(t).source.registry
				configure = func(c *serviceConfig) {
					c.fixtureMemory = r
					status := changeCommitted
					if held {
						status = changeHeld
					}
					expectMemoryRequest(t, c, r, &requests, "memory_change", recordFeedback, status)
				}
			}
			var f *realtimeFixture
			if grok {
				f = newGrokFixtureWithListener(t, configure, nil, settingsFixture, nil)
			} else {
				f = newRealtimeTransportFixture(t, settingsFixture, nil, configure, realtimeTestTransport{eventDriven: true})
			}
			p, conversation := basePeer(t, f.ln, baseGeneralFeature, generalFeature, capabilityFeature)
			p.c.SetDeadline(time.Now().Add(15 * time.Second))
			p.send(object{"type": capabilityPublish, "context": object{}, "request_id": 20, "capabilities": []object{{"id": deviceClockCapability, "readOnly": true, "tool": deviceClockTool}}})
			if reply := readBaseFixture(p, "capability_publish_reply"); reply["result"] != "ok" {
				t.Fatal(reply)
			}
			const alias = "workshop_clock"
			def := baseDefinitionFixture("", "", object{"name": alias, "description": "Read local time", "primitive": "device_clock"}, object{"name": "set_break_timer", "description": "Start a timer", "primitive": "elapsed_timer_start"})
			baseRequest(p, conversation, 2, "register", "ok", object{"definition": def})
			p.send(object{"type": "media_ready", "request_id": 3, "ready": true})
			readBaseFixture(p, "reply")
			p.send(object{"type": "start", "request_id": 4})
			op := readBaseFixture(p, "reply")["operation_id"]
			f.watch(f.peers)
			p.send(object{"type": "utterance_start", "request_id": 5, "operation_id": op, "utterance_id": 1, "interruption": object{"kind": "none"}})
			readBaseFixture(p, "base_definition_admission")
			readBaseFixture(p, "reply")
			sendInputFrame(p, op, 1, 0, testPCM(4, 1))
			endInput(p, op, 6, 1, 4)
			f.wsCommand("input_audio_buffer.append")
			first := f.wsCommand("session.update")["session"].(object)
			f.wsCommand("input_audio_buffer.commit")
			if grok {
				f.provider(object{"type": "input_audio_buffer.committed", "item_id": "pilot"})
			} else {
				f.provider(f.committed("pilot"))
				first = f.wsCommand("response.create")["response"].(object)
			}
			start := func(id string, offer object) {
				f.provider(object{"type": "response.created", "response": object{"id": "first-" + id, "metadata": offer["metadata"]}})
			}
			request := "What time is it in the real world? Record that units were missing and sync it."
			if blockedEdit {
				start("search", first)
				request = "What time is it in the real world? Correct red bench to blue bench."
			} else {
				start("save", first)
			}
			f.provider(pilotFinal("pilot", request))
			want := changeCommitted
			var syncStatus any = "pushed"
			if held {
				want, syncStatus = changeHeld, "skipped"
			}
			propose := func(id, name, args string) {
				t.Helper()
				terminal := dcsToolTerminal(id, name, args)
				if grok {
					terminal["response_id"] = "first-" + id
					f.provider(object{"type": "response.function_call_arguments.done", "response_id": "first-" + id, "name": name, "call_id": "call-" + id, "arguments": args})
				}
				f.provider(terminal)
			}
			continuation := func() (object, object) {
				t.Helper()
				var offer object
				if grok {
					offer = f.wsCommand("session.update")["session"].(object)
				}
				item := f.wsCommand("conversation.item.create")["item"].(object)
				next, _ := f.wsCommand("response.create")["response"].(object)
				if grok {
					return item, offer
				}
				return item, next
			}
			args := recordFeedback

			if blockedEdit {
				propose("search", "memory_search", `{"query":"bench","intent":"correct"}`)
				_, offer := continuation()
				for i := 0; i < 251; i++ {
					id := "list-" + strconv.Itoa(i)
					start(id, offer)
					propose(id, "memory_list", "{}")
					_, offer = continuation()
				}
				start("read", offer)
				propose("read", "memory_read", `{"match":1}`)
				citation, offer := continuation()
				var read struct {
					Citation memoryHit
					Text     string
				}
				if json.Unmarshal([]byte(citation["output"].(string)), &read) != nil || read.Citation.Target == "" || read.Text != "red bench" {
					t.Fatal(citation)
				}
				raw, _ := json.Marshal(memoryEdit{Action: "correct", Target: read.Citation.Target, Original: read.Text, Text: "blue bench"})
				args = string(raw)
				memoryWrite(t, filepath.Join(r.Sources[0].Root, "guide.md"), "operator edit")
				want, syncStatus = "checkout_blocked", nil
				start("save", offer)
			}
			propose("save", "memory_change", args)
			item, next := continuation()
			var out object
			if json.Unmarshal([]byte(item["output"].(string)), &out) != nil || out["status"] != want || out["sync_status"] != syncStatus {
				t.Fatal(item)
			}
			tools, _ := next["tools"].([]any)
			if len(tools) != 1 || tools[0].(object)["name"] != alias || !grok && next["tool_choice"] != "auto" {
				t.Fatal("expected registered clock only", tools)
			}
			f.provider(object{"type": "response.created", "response": object{"id": "first-clock", "metadata": next["metadata"]}})
			propose("clock", alias, "{}")
			call := readBaseFixture(p, "capability_invoke")
			if call["capability_id"] != deviceClockCapability || call["read_only"] != true {
				t.Fatal(call)
			}
			p.send(object{"type": capabilityResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"], "call_id": call["call_id"], "conversation_id": conversation, "result": "executed", "output": object{"local_time": "2026-12-12T01:01:01Z"}})
			reply, last := continuation()
			if !strings.Contains(reply["output"].(string), "01:01:01") {
				t.Fatal(reply)
			}
			if tools, _ := last["tools"].([]any); len(tools) != 0 {
				t.Fatal(tools)
			}
			f.provider(object{"type": "response.created", "response": object{"id": "answer", "metadata": last["metadata"]}})
			f.provider(object{"type": "response.done", "response": object{"id": "answer", "status": "completed", "output": []object{}}})
			for readBaseFixture(p, "status")["reason"] != "response_completed" {
			}
			if !blockedEdit {
				if requests.Load() != 1 {
					t.Fatal("expected one save and sync request")
				}
				return
			}
			if memoryGit(t, remote, "rev-list", "--count", "main") != "1" || memoryGit(t, r.Sources[0].Root, "rev-list", "--count", "main") != "1" {
				t.Fatal("duplicate save or transfer")
			}
		})
	}
}

func TestSharedMemoryRequests(t *testing.T) {
	t.Run("General feedback", func(t *testing.T) { runChangeRealtime(t, recordFeedback, changeCommitted, false) })
	// Finish the short-deadline General exchange before the independent DCS
	// connections compete for Git slots. Each case owns its service and origin.
	for _, tc := range []struct{ name, args, want string }{
		{"DCS feedback", recordFeedback, changeCommitted},
		{"DCS memory", addNote, changeCommitted},
		{"DCS forget", "forget", changeCommitted},
		{"DCS edit", "correct", changeCommitted},
		{"DCS sync", `{"action":"push"}`, "pushed"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			parallelGitTest(t)
			runChangeRealtime(t, tc.args, tc.want, true)
		})
	}
}

func TestSharedPrimaryScopes(t *testing.T) {
	parallelGitTest(t)
	primary, _ := changeRepositories(t)
	secondary := memoryStation(t, "private", "restricted symptom")
	secondary.Activity = "training"
	r := memoryFixture(t, primary, secondary)
	r.Limits.Millis = 60000
	s := &voiceService{memory: r, operation: &voiceOperation{state: conversation{id: "conversation"}}, peers: map[*voiceAttachment]struct{}{}}
	s.config.mode = "general"
	s.shared.Open()
	ctx := t.Context()
	turn := func(activity string, n int) *memoryTurn {
		t.Helper()
		if s.activities.selection.ID != activity {
			s.expireMemoryActivity()
		}
		s.activities.selection.ID = activity
		m := s.admitMemory(&inputLease{utterance: n})
		if m == nil || m.change == nil || !m.bindSources() {
			t.Fatal(activity, n)
		}
		return m
	}
	search := func(m *memoryTurn, word string, want int) {
		t.Helper()
		out := m.lookup.call(ctx, "memory_search", `{"query":"`+word+`"}`)
		if !m.lookup.verifyReply(ctx, out) || out["partial"] == true || len(m.lookup.hits) != want {
			t.Fatal(word, out)
		}
		if want > 0 {
			read := m.lookup.call(ctx, "memory_read", `{"match":1}`)
			if !m.lookup.verifyReply(ctx, read) || read["citation"] == nil || !strings.Contains(read["text"].(string), word) {
				t.Fatal(read)
			}
		}
	}
	write := func(m *memoryTurn, args string) {
		t.Helper()
		if result := m.change.executeChange(ctx, args); result["status"] != changeCommitted {
			t.Fatal(result)
		}
	}
	write(turn("", 1), `{"action":"add","original":"","text":"호칭은 민수"}`)
	write(turn("", 2), `{"action":"add","original":"","text":"단위가 빠졌어","category":"feedback"}`)
	listener := func() *voiceAttachment {
		p := &voiceAttachment{attachment: &attachment{shared: true, hello: true}, out: make(chan deliveryItem, 2)}
		s.peers[p] = struct{}{}
		return p
	}
	original := listener()
	dcs := turn("dcs", 3)
	search(dcs, "민수", 1)
	late := listener()
	s.publishMemoryRecord(object{"type": "transcript", "text": "민수"}, dcs.scope)
	if (<-original.out).message["event"].(object)["text"] != "민수" || (<-late.out).message["event"].(object)["text"] == "민수" {
		t.Fatal("late listener received prior citation")
	}
	search(turn("dcs", 4), "단위", 1)
	// Only Training may see the private guide. Supply the same private
	// text to both turns so an activity filter regression is observable.
	private := func(activity string, n, want int) {
		t.Helper()
		m := turn(activity, n)
		if got := m.lookup.sources; len(got) != 1+want || got[0] != r.Sources[0] || want == 1 && got[1] != r.Sources[1] {
			t.Fatal("unexpected Activity sources", got)
		}
		inputs := guideInputs{}
		for _, src := range r.Sources {
			body := "red bench"
			if src.ID == "private" {
				body = "restricted symptom"
			}
			inputs[src] = guideInput{revision: m.lookup.refs[src].revision, body: body}
		}
		m.lookup.reader = inputs
		search(m, "restricted", want)
	}
	private("dcs", 5, 0)
	write(turn("dcs", 6), `{"action":"correct","original":"민수","text":"민재"}`)
	if dcs.scope.valid() {
		t.Fatal("old citation survived correction")
	}
	search(turn("", 7), "민재", 1)
	training := turn("training", 8)
	search(training, "단위", 1)
	private("training", 9, 1)
	write(turn("training", 10), `{"action":"add","original":"","text":"수업 메모"}`)
	search(turn("dcs", 11), "수업 메모", 1)
	write(turn("", 12), `{"action":"forget","original":"호칭은 민재","text":""}`)
	write(turn("dcs", 13), `{"action":"forget","original":"단위가 빠졌어","text":""}`)
	for i, a := range []string{"", "training", "dcs"} {
		search(turn(a, 14+i), "민재", 0)
		search(turn(a, 17+i), "단위", 0)
	}
	independent := memoryFixture(t, primaryFixture(t))
	if other := independent.lookup("dcs"); other.changeJob("other", "1") != nil || len(other.sources) != 1 {
		t.Fatal("read-only grant")
	}
	primarySearch(t, independent, "수업 메모", 0)
}

func TestMixedMemoryFailure(t *testing.T) {
	t.Run("General", func(t *testing.T) { runChangeRealtime(t, recordFeedback, changeHeld, false) })
	t.Run("DCS", func(t *testing.T) { runChangeRealtime(t, recordFeedback, changeHeld, true) })
}

func TestFeedbackMaintenance(t *testing.T) {
	parallelGitTest(t)
	r, _ := changeFixture(t)
	ctx := t.Context()
	const original = "Dec 1 blank after login, cause unknown. User edit: intermittent."
	const merged = feedbackHeader + original + "\nDec 3 blank after reconnect, cause unknown.\n"
	j := admittedJob(t, r, "feedback")
	raw, _ := json.Marshal(memoryEdit{Action: "add", Category: "feedback", Text: original})
	if j.apply(ctx, string(raw)) != changeCommitted {
		t.Fatal("seed")
	}
	commitOrdinaryNote(t, j.source.Root, "Blue boat")
	r = sourceSnapshot(t, r.Path())
	path := "memories/" + j.id + ".md"
	batch := maintenanceBatch{ctx: ctx, ref: primaryReference(r.snapshot(ctx, "")), notes: []observation{{Topic: "display", Quote: "Dec 3 blank after reconnect, cause unknown.", Status: "new"}}}
	batch.model = func(_ context.Context, req textRequest) (object, error) {
		var input struct{ Documents []retainedPassage }
		if err := json.Unmarshal([]byte(req.messages[0].Text), &input); err != nil {
			t.Fatal(err)
		}
		var index int
		ordinary := false
		for i, doc := range input.Documents {
			if doc.Path == path && strings.Contains(doc.Markdown, original) {
				index = i + 1
			}
			if strings.Contains(doc.Markdown, "Blue boat") {
				ordinary = true
			}
		}
		if index == 0 || !ordinary {
			t.Fatal(input)
		}
		proposal, _ := json.Marshal(object{"changes": []object{{"document": index, "markdown": merged, "evidence": []int{1}}}})
		return retentionAnswer(string(proposal)), nil
	}
	r.DisableMaintenance = true
	if status, _ := batch.run(); status != changeHeld {
		t.Fatal(status)
	}
	r.DisableMaintenance = false
	if status, _ := batch.run(); status != changeCommitted {
		t.Fatal(status)
	}
	if memoryGit(t, j.source.Root, "show", "main:"+path) != strings.TrimSpace(merged) || memoryGit(t, j.source.Root, "show", "main^:"+path) != feedbackHeader+original {
		t.Fatal("lost observation or history")
	}
}

// A scripted conversational model separates the answer from the request.
// This exercises common admission without replacing the driven lesson owner.
func TestTrainingMemoryText(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	s := voiceService{memory: r, operation: &voiceOperation{state: conversation{id: "course"}}}
	s.config.mode = "general"
	s.activities.selection.ID = "training"
	for i, tc := range []struct{ input, args string }{
		{"정답은 4입니다.", ""},
		{"정답을 기록하라는 뜻일까요?", ""},
		{"정답은 4입니다. 창이 비었어.", ""},
		{"정답은 4입니다. 단위가 빠졌어. 기록하되 동기화하지 마.", strings.Replace(recordFeedback, "true", "false", 1)},
	} {
		turn := s.admitMemory(&inputLease{utterance: i + 1})
		if turn == nil || turn.change == nil {
			t.Fatal("missing explicit request path")
		}
		create := realtimeCreate{}
		d := create.definition(providerAction{memory: turn, memoryEnabled: true})
		var tool *textTool
		for _, o := range d.Tools {
			switch o["name"] {
			case "memory_observe", reportProblemName:
				t.Fatal(o)
			case "memory_change":
				tool = &textTool{Name: "memory_change", Description: o["description"].(string), Parameters: o["parameters"].(object), Validate: func(raw json.RawMessage) bool { _, ok := parseMemoryEdit(string(raw)); return ok }}
			}
		}
		if tool == nil || d.LocalProposals[tool.Name] != interaction.ConversationProposal {
			t.Fatal(d.Tools)
		}
		s.config.textModel = func(_ context.Context, req textRequest) (object, error) {
			if len(req.messages) != 1 || req.messages[0].Text != tc.input || !strings.Contains(req.instructions, explicitSaveInstructions) {
				t.Fatal(req)
			}
			if tc.args == "" {
				return textTerminal(textAnswer()), nil
			}
			return textTerminal(object{"type": "function_call", "name": tool.Name, "call_id": "record", "arguments": tc.args}), nil
		}
		reply, err := s.runTextTurn(t.Context(), textTurn{Input: tc.input, Tool: tool, Instructions: d.Instructions, Current: turn.scope.valid})
		if err != nil {
			t.Fatal(err)
		}
		if reply.Call != nil {
			result := turn.change.executeChange(t.Context(), string(reply.Call.Arguments))
			if result["status"] != changeCommitted || result["sync_status"] != nil {
				t.Fatal(result)
			}
			doc := memoryGit(t, turn.change.source.Root, "show", "main:memories/"+turn.change.id+".md")
			if doc != feedbackHeader+"단위가 빠졌어" {
				t.Fatal(doc)
			}
		}
	}
	if memoryGit(t, r.Sources[0].Root, "rev-list", "--count", "main") != "2" || memoryGit(t, remote, "rev-list", "--count", "main") != "1" {
		t.Fatal("wrong write or sync count")
	}
}
