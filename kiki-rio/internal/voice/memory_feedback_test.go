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

func (g *gitRequests) feedbackSave(r *memoryRegistry, id, base, local string) *memoryJob {
	g.t.Helper()
	g.expect(r.Sources[0].Root, 1, "commit\n", "cat-file", "-t", base)
	j := admittedJob(g.t, r, id)
	g.unitReport(j, local, true)
	return j
}

func TestRecordAndSyncPrimary(t *testing.T) {
	g := newGitRequests(t)
	base, local, next := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	const dest = "https://example.invalid/feedback"
	r := g.primary(base)
	root := r.Sources[0].Root
	ctx := t.Context()
	first := g.feedbackSave(r, "first", base, local)
	done := g.expectPush(first.source, dest, local, base)
	if got := first.executeChange(ctx, recordFeedback); got["status"] != changeCommitted || got["sync_status"] != "pushed" {
		t.Fatal(got)
	}
	done()
	// A repeated receipt may release its own pending ref but must not
	// create another commit or repeat the transfer.
	g.tip(root, "main", local, 1)
	g.expect(root, 1, "", "update-ref", "--no-deref", "-d", "refs/rio/pending/"+first.id, local)
	if got := first.executeChange(ctx, recordFeedback); got["sync_status"] != "skipped" {
		t.Fatal(got)
	}
	g.check()
	g.expect(root, 1, "commit\n", "cat-file", "-t", local)
	second := admittedJob(t, r, "second")
	e := memoryEdit{Action: "add", Text: "문서에 ‘동기화해 줘’"}
	note := gitDocument{"memories/" + second.id + ".md", strings.Repeat("2", 40), e.Text + "\n"}
	if first.id == second.id || second.base != local {
		t.Fatal("lost the previous feedback")
	}
	g.publication(second, e, gitDocument{}, note, next, "")
	if got := second.executeChange(ctx, `{"action":"add","original":"","text":"문서에 ‘동기화해 줘’","sync_after_save":false}`); got["status"] != changeCommitted || got["sync_status"] != nil {
		t.Fatal(got)
	}
	if got := second.executeChange(ctx, recordFeedback); got["status"] != changeHeld || got["sync_status"] != "skipped" {
		t.Fatal(got)
	}
	g.check()
	g.push(r, "sync", dest, next, next, local)
}

func TestRecordAndSyncRevoked(t *testing.T) {
	g := newGitRequests(t)
	base, local := strings.Repeat("a", 40), strings.Repeat("b", 40)
	r := g.primary(base)
	j := g.feedbackSave(r, "revoked", base, local)
	j.source.primary.checkpoint = func(step string) {
		if step == "committed" {
			r.Retire()
		}
	}
	got := j.executeChange(t.Context(), recordFeedback)
	if got["status"] != changeCommitted || got["sync_status"] != changeHeld || j.source.baseline.Load().commit != local {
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
	g := newGitRequests(t)
	base, local, external := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	j := g.feedbackSave(r, "partial", base, local)
	g.tip(root, "main", local, 2)
	g.clean(root, 1)
	g.expect(root, 1, "", "remote", "get-url", "--all", "origin").result.exitCode = 2
	if got := j.executeChange(t.Context(), recordFeedback); got["status"] != changeCommitted || got["sync_status"] != "origin_unavailable" {
		t.Fatal(got)
	}
	g.check()
	g.push(r, "sync", "https://example.invalid/notes", local, local, base)
	g.expect(root, 1, "commit\n", "cat-file", "-t", local)
	stale := admittedJob(t, r, "stale")
	g.tip(root, "main", external, 2)
	if got := stale.executeChange(t.Context(), recordFeedback); got["status"] != changeHeld || got["sync_status"] != "skipped" {
		t.Fatal(got)
	}
	if got := stale.syncDirection(t.Context(), "sync", stale.base); got != changeHeld {
		t.Fatal(got)
	}
	if stale.source.baseline.Load().commit != local {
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
			var configure func(*serviceConfig)
			var requests atomic.Int32
			base := strings.Repeat("a", 40)
			if blockedEdit {
				g := newGitRequests(t)
				primary := stationFiles(t, "personal", "red bench")
				primary.Kind, primary.Permission = "primary", "read_write"
				gitDirectory(t, primary)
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
				r = g.openSources(r.Path(), map[string]string{primary.ID: base})
				configure = func(c *serviceConfig) { c.fixtureMemory = r }
				root := primary.Root
				guide := gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide}
				g.expect(root, 2, "commit\n", "cat-file", "-t", base)
				g.enumerate(root, base, true, guide)
				g.read(root, base, guide)
				g.tip(root, "main", base, 1)
				g.document(root, base, guide)
				g.expect(root, 1, guide.entry(), "ls-tree", "-z", base, "--", guide.path)
				g.expect(root, 1, "refs/heads/main\n", "symbolic-ref", "--quiet", "HEAD")
				g.expect(root, 1, " M guide.md\n", "status", "--porcelain=v1", "--untracked-files=normal", "--ignore-submodules=none")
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
			// Any publication or network request is unexpected, including a retry.
			src := r.Sources[0]
			if text, err := os.ReadFile(filepath.Join(src.Root, "guide.md")); err != nil || string(text) != "operator edit" || src.baseline.Load().commit != base {
				t.Fatal("dirty checkout changed", err)
			}
		})
	}
}

func TestSharedMemoryRequests(t *testing.T) {
	t.Run("General feedback", func(t *testing.T) { runChangeRealtime(t, recordFeedback, changeCommitted, false) })
	// Complete General first. Each DCS connection owns its service and pins.
	for _, tc := range []struct{ name, args, want string }{
		{"DCS feedback", recordFeedback, changeCommitted},
		{"DCS memory", addNote, changeCommitted},
		{"DCS forget", "forget", changeCommitted},
		{"DCS edit", "correct", changeCommitted},
		{"DCS sync", `{"action":"push"}`, "pushed"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			t.Parallel()
			runChangeRealtime(t, tc.args, tc.want, true)
		})
	}
}

func TestSharedPrimaryScopes(t *testing.T) {
	primary := stationFiles(t, "personal", "red bench")
	primary.Kind, primary.Permission = "primary", "read_write"
	secondary := stationFiles(t, "private", "restricted symptom")
	secondary.Activity = "training"
	gitDirectory(t, primary)
	gitDirectory(t, secondary)
	root := primary.Root
	oid, privateOID := strings.Repeat("8", 40), strings.Repeat("7", 40)
	g := newGitRequests(t)
	g.bind(root, "main")
	g.bind(secondary.Root, "main")
	g.tip(root, "main", oid, 1)
	g.tip(secondary.Root, "main", privateOID, 1)
	r, err := loadMemory(g.context(), memoryConfig(t, primary, secondary))
	if err != nil {
		t.Fatal(err)
	}
	r.Limits.Millis = 60000
	path := func(n string) string { return "memories/" + memoryDigest("explicit-memory", "conversation", n) + ".md" }
	none := gitDocument{}
	guide := gitDocument{"guide.md", strings.Repeat("a", 40), initialGuide}
	restricted := gitDocument{"guide.md", strings.Repeat("b", 40), "# Station\n\n## Lobby\nrestricted symptom\n"}
	name := gitDocument{path("1"), strings.Repeat("c", 40), "호칭은 민수\n"}
	correctedName := gitDocument{name.path, strings.Repeat("d", 40), "호칭은 민재\n"}
	feedback := gitDocument{path("2"), strings.Repeat("e", 40), feedbackHeader + "단위가 빠졌어\n"}
	trainingNote := gitDocument{path("10"), strings.Repeat("f", 40), "수업 메모\n"}
	docs := []gitDocument{guide}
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
		g.expect(root, 1, "commit\n", "cat-file", "-t", oid)
		if activity == "training" {
			g.expect(secondary.Root, 1, "commit\n", "cat-file", "-t", privateOID)
		}
		m := s.admitMemory(&inputLease{utterance: n})
		if m == nil || m.change == nil || !m.bindSources() {
			t.Fatal(activity, n)
		}
		if m.change.base != oid || m.change.id != memoryDigest("explicit-memory", "conversation", strconv.Itoa(n)) {
			t.Fatal("wrong admitted revision or job")
		}
		g.check()
		return m
	}
	search := func(m *memoryTurn, word string, hit gitDocument) {
		want := 0
		if hit.path != "" {
			want = 1
		}
		g.enumerate(root, oid, want == 1 && hit != restricted, docs...)
		if m.scope.activity == "training" {
			g.enumerate(secondary.Root, privateOID, hit == restricted, restricted)
		}
		if want == 1 {
			if hit == restricted {
				g.read(secondary.Root, privateOID, hit)
			} else {
				g.read(root, oid, hit)
			}
		}
		t.Helper()
		out := m.lookup.call(ctx, "memory_search", `{"query":"`+word+`"}`)
		if !m.lookup.verifyReply(ctx, out) || out["partial"] == true || len(m.lookup.hits) != want {
			t.Fatal(word, out)
		}
		if want > 0 {
			got := m.lookup.hits[0]
			if got.Path != hit.path || hit == restricted && (got.source != r.Sources[1] || got.Version != privateOID) || hit != restricted && (got.source != r.Sources[0] || got.Version != oid) {
				t.Fatal("unexpected source or version", got)
			}
			read := m.lookup.call(ctx, "memory_read", `{"match":1}`)
			if !m.lookup.verifyReply(ctx, read) || read["citation"] == nil || !strings.Contains(read["text"].(string), word) {
				t.Fatal(read)
			}
		}
		g.check()
	}
	write := func(m *memoryTurn, args, next string, prior, after gitDocument, snapshot ...gitDocument) {
		t.Helper()
		e, ok := parseMemoryEdit(args)
		if !ok {
			t.Fatal("invalid test edit")
		}
		if prior.path != "" {
			g.enumerate(root, oid, true, docs...)
		}
		var tree string
		for _, doc := range snapshot {
			tree += doc.entry()
		}
		g.publication(m.change, e, prior, after, next, tree)
		if result := m.change.executeChange(ctx, args); result["status"] != changeCommitted {
			t.Fatal(result)
		}
		g.check()
		if pin := r.Sources[0].baseline.Load(); pin == nil || pin.commit != next {
			t.Fatal("publication did not advance the registered pin")
		}
		oid, docs = next, snapshot
	}
	write(turn("", 1), `{"action":"add","original":"","text":"호칭은 민수"}`, strings.Repeat("1", 40), none, name, guide, name)
	write(turn("", 2), `{"action":"add","original":"","text":"단위가 빠졌어","category":"feedback"}`, strings.Repeat("2", 40), none, feedback, guide, name, feedback)
	listener := func() *voiceAttachment {
		p := &voiceAttachment{attachment: &attachment{shared: true, hello: true}, out: make(chan deliveryItem, 2)}
		s.peers[p] = struct{}{}
		return p
	}
	original := listener()
	dcs := turn("dcs", 3)
	search(dcs, "민수", name)
	late := listener()
	s.publishMemoryRecord(object{"type": "transcript", "text": "민수"}, dcs.scope)
	if (<-original.out).message["event"].(object)["text"] != "민수" || (<-late.out).message["event"].(object)["text"] == "민수" {
		t.Fatal("late listener received prior citation")
	}
	search(turn("dcs", 4), "단위", feedback)
	// Only Training may see the private guide. Supply the same private
	// text to both turns so an activity filter regression is observable.
	private := func(activity string, n, want int) {
		t.Helper()
		m := turn(activity, n)
		if got := m.lookup.sources; len(got) != 1+want || got[0] != r.Sources[0] || want == 1 && got[1] != r.Sources[1] {
			t.Fatal("unexpected Activity sources", got)
		}
		hit := none
		if want == 1 {
			hit = restricted
		}
		search(m, "restricted", hit)
	}
	private("dcs", 5, 0)
	write(turn("dcs", 6), `{"action":"correct","original":"민수","text":"민재"}`, strings.Repeat("3", 40), name, correctedName, guide, correctedName, feedback)
	if dcs.scope.valid() {
		t.Fatal("old citation survived correction")
	}
	search(turn("", 7), "민재", correctedName)
	training := turn("training", 8)
	search(training, "단위", feedback)
	private("training", 9, 1)
	write(turn("training", 10), `{"action":"add","original":"","text":"수업 메모"}`, strings.Repeat("4", 40), none, trainingNote, guide, correctedName, feedback, trainingNote)
	search(turn("dcs", 11), "수업 메모", trainingNote)
	write(turn("", 12), `{"action":"forget","original":"호칭은 민재","text":""}`, strings.Repeat("5", 40), correctedName, gitDocument{path: name.path}, guide, feedback, trainingNote)
	write(turn("dcs", 13), `{"action":"forget","original":"단위가 빠졌어","text":""}`, strings.Repeat("6", 40), feedback, gitDocument{path: feedback.path}, guide, trainingNote)
	for i, a := range []string{"", "training", "dcs"} {
		search(turn(a, 14+i), "민재", none)
		search(turn(a, 17+i), "단위", none)
	}
	otherStation := stationFiles(t, "personal", "red bench")
	otherStation.Kind = "primary"
	gitDirectory(t, otherStation)
	otherOID := strings.Repeat("8", 40)
	g.bind(otherStation.Root, "main")
	g.tip(otherStation.Root, "main", otherOID, 1)
	independent, err := loadMemory(g.context(), memoryConfig(t, otherStation))
	if err != nil {
		t.Fatal(err)
	}
	g.expect(otherStation.Root, 1, "commit\n", "cat-file", "-t", otherOID)
	g.search(otherStation.Root, otherOID, false, guide)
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
	g := newGitRequests(t)
	base, feedback, ordinary, next := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40), strings.Repeat("d", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	ctx := t.Context()
	const original = "Dec 1 blank after login, cause unknown. User edit: intermittent."
	const merged = feedbackHeader + original + "\nDec 3 blank after reconnect, cause unknown.\n"
	j := admittedJob(t, r, "feedback")
	e := memoryEdit{Action: "add", Category: "feedback", Text: original}
	raw, _ := json.Marshal(e)
	path := "memories/" + j.id + ".md"
	previous := gitDocument{path, strings.Repeat("1", 40), feedbackHeader + original + "\n"}
	g.publication(j, e, gitDocument{}, previous, feedback, "")
	if j.apply(ctx, string(raw)) != changeCommitted {
		t.Fatal("seed")
	}
	if j.source.baseline.Load().commit != feedback {
		t.Fatal("missing feedback")
	}
	r = g.openSources(r.Path(), map[string]string{j.source.ID: ordinary})
	g.expect(root, 1, "commit\n", "cat-file", "-t", ordinary)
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
	g.check()
	r.DisableMaintenance = false
	boat := gitDocument{"memories/ordinary.md", strings.Repeat("2", 40), "Blue boat\n"}
	guide := gitDocument{"guide.md", strings.Repeat("3", 40), initialGuide}
	g.batchCommit(batch.ref, batch.notes, gitDocument{path, strings.Repeat("4", 40), merged}, next, boat, previous, guide)
	if status, commit := batch.run(); status != changeCommitted || commit != next {
		t.Fatal(status, commit)
	}
}

func (g *gitRequests) unitReport(job *memoryJob, next string, sync bool) {
	e := memoryEdit{Action: "add", Text: "단위가 빠졌어", Category: "feedback", SyncAfterSave: sync}
	note := gitDocument{"memories/" + job.id + ".md", strings.Repeat("1", 40), feedbackHeader + e.Text + "\n"}
	g.publication(job, e, gitDocument{}, note, next, "")
}

// A scripted conversational model separates the answer from the request.
// This exercises common admission without replacing the driven lesson owner.
func TestTrainingMemoryText(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	r := g.primary(base)
	g.expect(r.Sources[0].Root, 4, "commit\n", "cat-file", "-t", base)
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
		if (reply.Call != nil) != (tc.args != "") {
			t.Fatal("unexpected training proposal")
		}
		if reply.Call != nil {
			g.unitReport(turn.change, next, false)
			result := turn.change.executeChange(t.Context(), string(reply.Call.Arguments))
			if result["status"] != changeCommitted || result["sync_status"] != nil {
				t.Fatal(result)
			}
		}
	}
	if r.Sources[0].baseline.Load().commit != next {
		t.Fatal("wrong feedback revision")
	}
}
