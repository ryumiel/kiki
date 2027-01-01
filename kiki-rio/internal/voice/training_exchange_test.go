package voice

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"maps"
	"net"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
)

func fallonSource(t *testing.T) *memory.Source {
	t.Helper()
	return lessonSource(t, lessonDocuments(t))
}

func lessonSource(t *testing.T, docs []gitDocument) *memory.Source {
	t.Helper()
	src := stationFiles(t, "fallon", "ordinary")
	memoryGit(t, src.Root, "init", "-q", "-b", "main")
	commitLesson(t, src, docs)
	grantInstructions(t, src, "training", fallonInstructions()...)
	return src
}

func commitLesson(t *testing.T, src *memory.Source, docs []gitDocument) {
	t.Helper()
	for _, doc := range docs {
		dest := filepath.Join(src.Root, doc.path)
		if err := os.MkdirAll(filepath.Dir(dest), 0700); err != nil {
			t.Fatal(err)
		}
		memoryWrite(t, dest, doc.text)
	}
	memoryGit(t, src.Root, "add", ".")
	memoryGit(t, src.Root, "commit", "-qm", "lesson")
}

func lessonDocuments(t *testing.T) []gitDocument {
	t.Helper()
	var docs []gitDocument
	for i, path := range []string{"common.md", "instructor.md", "lessons/intro/guidance.md", "assessment/rubric.md", "curriculum.md", "lessons/intro/material.md", "activity.yaml"} {
		from := filepath.Join("../../training/fallon", path)
		if path == "lessons/intro/material.md" {
			from = "../../../docs/specs/radio-training-fallon-departure.md"
		}
		data, err := os.ReadFile(from)
		if err != nil {
			t.Fatal(err)
		}
		docs = append(docs, gitDocument{path, strings.Repeat(strconv.Itoa(i+1), 40), string(data)})
	}
	return docs
}

type lessonFrontendListener struct {
	net.Listener
	ctx context.Context
}

func (l lessonFrontendListener) Accept() (net.Conn, error) {
	c, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	return newSupervisedFrontendConn(l.ctx, c), nil
}

func TestTrainingDefinitionRequired(t *testing.T) {
	for name, definition := range map[string]string{
		"six files only":            "",
		"malformed":                 "instructions: [",
		"omitted private reference": "instructions: [{path: common.md, role: instructor}]\nreferences: [instructor.md]\n",
	} {
		t.Run(name, func(t *testing.T) {
			docs := lessonDocuments(t)[:6]
			if definition != "" {
				docs = append(docs, gitDocument{path: "activity.yaml", text: definition})
			}
			s, p := requestFixture(t)
			s.activities.selection.End("dcs")
			s.config = activityOwnerFixtureConfig()
			installFixtureSession(&s.config)
			s.memory = memoryFixture(t, lessonSource(t, docs))
			before := s.activities.selection
			revision := strconv.FormatUint(before.Revision, 10)
			var reply object
			p.send = func(m object) error { reply = m; return nil }
			request := object{"op": "start", "activity": ReservedTrainingActivity, "conversation_id": s.shared.ID(), "activity_revision": revision, "request_id": float64(1)}
			if err := s.handleActivityRequest(p, request); err != nil || reply["type"] != "activity_reply" || reply["result"] != "unavailable" ||
				reply["activity_revision"] != revision || s.activities.selection != before || s.lessonMaterials != nil {
				t.Fatal("failed practice start changed selection or hid failure", reply, err)
			}
		})
	}
}

func TestTrainingProduct(t *testing.T) {
	for _, mode := range []string{"paired", "standalone"} {
		for _, lesson := range []string{"departure", "taxi"} {
			t.Run(mode+"/"+lesson, func(t *testing.T) { exerciseTrainingProduct(t, mode == "standalone", lesson == "taxi") })
		}
	}
}

func exerciseTrainingProduct(t *testing.T, standalone, taxi bool) {
	docs := lessonDocuments(t)
	if taxi {
		docs = taxiDocuments(t)
	}
	src := lessonSource(t, docs)
	primary, _ := changeRepositories(t)
	reg := memoryFixture(t, src, primary)
	agent := &primaryScript{setupFixture: newSetupFixture(t, setupFixtureOptions{})}
	type turn struct{ input, role, line string }
	turns := []turn{
		{"Fallon Tower, Gunfighter 11 holding short of runway 31 left, ready for departure.", "tower", sampleClearance},
		{"Gunfighter 11, runway 31 left, cleared for takeoff, Departure 360.2.", "instructor", "Include heading zero four zero."},
		{"Why?", "instructor", "The heading confirms where to fly after takeoff."},
		{"Tower, say again.", "tower", "After departure fly heading zero four zero."},
		{"What does that mean?", "instructor", "Turn to the assigned heading after departure."},
		{"Repeat the instruction please.", "tower", "Gunfighter One One, fly zero four zero after departure."},
		{"Gunfighter 11, runway 31 left, cleared for takeoff, heading 040, Departure 360.2.", "tower", "Gunfighter One One, readback correct."},
		{"Departure, Gunfighter 11 checking in.", "tower", "Gunfighter One One, Departure."},
	}
	if taxi {
		turns = []turn{
			{"Ground, request taxi.", "tower", "Taxi via Alpha, hold short of runway 27."},
			{"Taxi via Bravo.", "instructor", "Check the taxiway. Ground assigned Alpha."},
			{"Why?", "instructor", "Bravo would take you off the assigned route."},
			{"Ground, say again.", "tower", "Hold short of runway two seven."},
			{"What does that mean?", "instructor", "Stop before the runway holding position marking."},
			{"Repeat the instruction please.", "tower", "Taxi via Alpha and hold short of two seven."},
			{"Taxi via Alpha, hold short of runway 27.", "tower", "Readback correct."},
		}
	}
	const lookup = "Please search my saved material for ordinary."
	const unavailable = "Explain the last transmission."
	turns = append(turns,
		turn{unavailable, "instructor", "This line fails synthesis."},
		turn{lookup, "instructor", "I found the guide."},
		turn{"Save that or say again?", "instructor", "Which would you like me to do?"})
	var calls, saves, continuations atomic.Int32
	f := newRealtimeFixtureWithConfig(t, func(ln net.Listener) net.Listener {
		if standalone {
			return lessonFrontendListener{ln, t.Context()}
		}
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(cfg *serviceConfig) {
		cfg.fixtureMemory = reg
		cfg.clientPolicy = true
		if standalone {
			cfg.requiredActivity = ReservedTrainingActivity
		}
		cfg.trainingSession = func(l *trainingMaterials) trainingSession {
			return l.newPrimary(agent.setup.openTrainingPrimary)
		}
		cfg.activityModel = func(_ context.Context, _ int, instructions, input string, _ object, _ func(string) bool) (object, error) {
			var data struct {
				Request string
				Result  struct{ Matches []memory.Hit }
			}
			if json.Unmarshal([]byte(input), &data) != nil || data.Request != lookup ||
				len(data.Result.Matches) != 1 || data.Result.Matches[0].Path != "guide.md" ||
				strings.Contains(instructions, trainingIntent) || strings.Contains(instructions, strings.TrimSpace(docs[3].text)) {
				t.Error("unexpected Memory continuation", input)
			}
			continuations.Add(1)
			return object{"tool": "", "arguments": "", "line": "I found the guide."}, nil
		}
		cfg.memoryRequest = func(_ *memory.Job, _ context.Context, name, raw string) object {
			saves.Add(1)
			return object{"status": "checkout_blocked"}
		}
		cfg.activitySpeech = func(ctx context.Context, text string, slow bool) ([]byte, error) {
			i := int(calls.Add(1)) - 1
			if i >= len(turns) || text != turns[i].line || instructorVoice(ctx) != (turns[i].role == "instructor") || slow {
				t.Errorf("unexpected synthesis %d: %s", i, text)
			}
			if i < len(turns) && turns[i].input == unavailable {
				return nil, errTrainingVoice
			}
			return activityOwnerFixtureConfig().activitySpeech(ctx, text, slow)
		}
	})
	p := attachOwnerFixture(t, f.ln, false)
	a := p
	if !standalone {
		a = attachOwnerFixture(t, f.ln, false)
	}
	a.answer(a.request("register", object{"activity_id": ReservedTrainingActivity, "driven": true, "instructions": "invalid owner", "capability_ids": []string{}, "publication_id": a.publication}), "unavailable")
	a.send(object{"type": activityRequest, "request_id": 20, "op": "start", "activity": ReservedTrainingActivity, "conversation_id": a.conversation, "activity_revision": "0"})
	if reply := a.until("activity_reply", nil); reply["result"] != "ok" {
		t.Fatal(reply)
	}
	if !standalone {
		p.until("activity_state", object{"activity_revision": "1"})
	}
	if calls.Load() != 0 || len(agent.peers) != 0 || len(f.peers) != 0 {
		t.Fatal("selection started voice or speech")
	}
	p.send(object{"type": "media_ready", "request_id": 100, "ready": true})
	p.until("reply", object{"request_id": float64(100), "result": "ok"})
	p.send(object{"type": "start", "request_id": 101})
	op := p.until("reply", object{"request_id": float64(101), "result": "ok"})["operation_id"]
	f.watch(f.peers)
	if !standalone {
		a.c.Close()
	}

	stop := noStopReport()
	for i, step := range turns {
		id := i + 1
		stopAndStart(p.peer, op, 102+i*2, id, stop)
		stop = noStopReport()
		p.until("reply", object{"request_id": float64(102 + i*2), "result": "ok"})
		pcm := testPCM(2400, 2)
		for start := 0; start < len(pcm); start += maxFrame * 2 {
			sendInputFrame(p.peer, op, id, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
			f.wsCommand("input_audio_buffer.append")
		}
		endInput(p.peer, op, 103+i*2, id, len(pcm)/2)

		f.wsCommand("input_audio_buffer.commit")
		item := "utterance" + strconv.Itoa(id)
		f.provider(f.committed(item))
		f.provider(pilotFinal(item, step.input))
		f.provider(pilotFinal(item, step.input))
		if i == 0 {
			agent.connect()
		}
		agent.message("user", step.input)
		create := agent.wsCommand("response.create")
		response := create["response"].(object)
		// The random request ID can contain "040". Verify its correlation
		// separately and scan every other field for scenario content.
		metadata := response["metadata"].(object)
		if len(metadata) != 1 || metadata["request"] != create["event_id"] {
			t.Fatal("unexpected request metadata")
		}
		content := maps.Clone(response)
		delete(content, "metadata")
		raw, _ := json.Marshal(content)
		if step.input == lookup && !strings.Contains(response["instructions"].(string), "Call Memory silently") {
			t.Fatal("lookup lacks silent call instructions")
		}
		if _, override := response["input"]; override || response["conversation"] != "none" || response["parallel_tool_calls"] != false {
			t.Fatal("history or tool choice", response)
		}
		for _, doc := range docs {
			if doc.path == "activity.yaml" {
				continue
			}
			marker := strings.TrimSpace(doc.text)
			if doc.path == "curriculum.md" || doc.path == "lessons/intro/material.md" || doc.path == "surface.md" {
				quoted, _ := json.Marshal(doc.text)
				marker = string(quoted)
			}
			if !strings.Contains(response["instructions"].(string), marker) {
				t.Errorf("missing %s", doc.path)
			}
		}
		for _, bad := range []string{"mixed request save first", "training_review", "needs_practice", "correct_error", "initial_call", "repeat_slowly", "\"stage\"", "\"assessment\""} {
			if strings.Contains(string(raw), bad) {
				t.Fatal("injected lesson control", bad)
			}
		}
		if taxi {
			// Memory edits can name a Markdown heading.
			for _, bad := range []string{"departure", "gunfighter", "fly heading", "040", "frequency", "readback", "takeoff", "31 left"} {
				if strings.Contains(strings.ToLower(string(raw)), bad) {
					t.Fatal("injected departure content", bad)
				}
			}
		}
		answer, _ := json.Marshal(lessonResult(step.role, step.line))
		resp := object{"id": "resp-" + create["event_id"].(string), "metadata": response["metadata"], "conversation_id": nil}
		agent.provider(object{"type": "response.created", "response": resp})
		if step.input == lookup {
			agent.sendOrderedResult(resp, "after", primaryCall("memory_search", `{"source":"fallon","query":"ordinary","intent":"lookup"}`))
		} else {
			agent.sendOrderedResult(resp, "before", primaryCall("final_line", string(answer)))
		}
		if step.input == unavailable {
			p.untilWithout("status", object{"reason": "activity_playback_unavailable"}, "output_audio", "output_done")
			// The next provider message must be the new user request.
			continue
		}
		agent.assistant(step.role, step.line)
		p.untilWithout("output_audio", nil, "client_activity_fact")
		done := p.until("output_done", nil)
		if i == 3 {
			stop = estimatedStop(done["output_id"], 1)
		} else {
			p.send(object{"type": "playback", "operation_id": op, "output_id": done["output_id"], "state": "complete", "played_samples": done["final_samples"]})
		}
		t.Logf("%s -> %s: %s", step.input, step.role, step.line)
	}
	if int(calls.Load()) != len(turns) || saves.Load() != 0 || continuations.Load() != 1 || agent.upgradeCount.Load() != 1 || len(agent.history) != len(turns)*2-1 {
		t.Fatal("unexpected speech, save or history count")
	}
	p.send(object{"type": activityRequest, "request_id": 180, "op": "end", "activity": ReservedTrainingActivity, "conversation_id": p.conversation, "activity_revision": "1"})
	if reply := p.until("activity_reply", nil); reply["result"] != "ok" {
		t.Fatal(reply)
	}
}

func TestTrainingProductMemory(t *testing.T) {
	for _, mode := range []string{"standalone", "paired"} {
		cases := []string{"empty", "partial", "lookup", "correct", "forget", "invalid", "fallon", "withdraw", "handoff", "unpublished", "bad-intent", "unknown", "oversize", "missing", "save", "mixed", "followup"}
		if mode == "paired" {
			cases = append(cases, "limit-low", "limit-high", "prior-normal", "prior-withdraw", "prior-current", "prior-target", "compare", "forget-during-setup")
		}
		cases = append(cases, "prior-dependent")
		for _, intent := range cases {
			t.Run(mode+"/"+intent, func(t *testing.T) {
				exerciseTrainingMemory(t, mode == "standalone", intent, nil)
			})
		}
	}
}

// Seed the same local Primary through a General voice request before the
// standalone or paired Training job opens its lesson.
func saveGeneralNickname(t *testing.T, primary *memory.Source) {
	t.Helper()
	reg := memoryFixture(t, primary)
	f := newRealtimeTransportFixture(t, func(ln net.Listener) net.Listener { return &sharedFixtureListener{Listener: ln} }, nil, func(cfg *serviceConfig) { cfg.fixtureMemory = reg }, realtimeTestTransport{eventDriven: true})
	p, snap := joinShared(t, f.ln, object{"type": "hello", "request_id": 1, "version": 4})
	defer p.c.Close()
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
	token := f.create(pcm)
	f.provider(pilotFinal("pilot-1", "Remember my nickname Indigo"))
	f.provider(responseCreated("save", token))
	f.provider(object{"type": "response.done", "response": object{"id": "save", "status": "completed", "output": []object{{"id": "name", "type": "function_call", "status": "completed", "call_id": "nickname", "name": "memory_change", "arguments": `{"action":"add","original":"","text":"Call me Indigo"}`}}}})
	reply := f.wsCommand("conversation.item.create")["item"].(object)
	if !strings.Contains(reply["output"].(string), memory.Committed) {
		t.Fatal(reply)
	}
}

func TestConfiguredMemoryAnnouncement(t *testing.T) {
	for name, output := range map[string]conversationOutput{
		"narrator": {Voices: map[string]string{"narrator": "instructor", "dispatch": "tower"}, Announcement: "narrator"},
		"single":   {},
		"mapped":   {Voices: map[string]string{"narrator": "instructor", "dispatch": "tower"}, Announcement: "dispatch"},
	} {
		t.Run(name, func(t *testing.T) { exerciseTrainingMemory(t, false, "empty", &output) })
	}
}

func exerciseTrainingMemory(t *testing.T, standalone bool, intent string, output *conversationOutput) {
	t.Helper()
	queued, release := make(chan struct{}, 1), make(chan struct{})
	defer func() {
		select {
		case <-release:
		default:
			close(release)
		}
	}()

	var reg *memory.Registry
	var primary *memory.Source
	var before string
	var withdrawal *setupWithdrawal
	var controlled *trainingMemoryGit
	// Only integration cases cross from a General save to a fresh registry
	// and inspect the resulting repository after a Training lookup and edit.
	if intent == "correct" && !standalone || intent == "forget" && standalone {
		src := fallonSource(t)
		primary, _ = changeRepositories(t)
		saveGeneralNickname(t, primary)
		reg = memoryFixture(t, src, primary)
		before = memoryGit(t, primary.Root, "rev-parse", "HEAD")
	} else {
		reg, controlled = newTrainingMemoryGit(t, intent)
		if intent == "forget-during-setup" {
			withdrawal = &setupWithdrawal{controlled, make(chan error, 1)}
		}
	}
	if intent == "partial" {
		reg.Limits.Hits = 2
	}
	prior := strings.HasPrefix(intent, "prior-")
	invalidQuery := map[string]string{
		"bad-intent": `{"query":"Indigo","intent":"bad"}`,
		"missing":    `{"query":"Indigo"}`,
		"unknown":    `{"query":"Indigo","source":"unregistered","intent":"lookup"}`,
		"oversize":   `{"query":"` + strings.Repeat("x", reg.Limits.Query+1) + `","intent":"lookup"}`,
	}[intent]
	limit := map[string]int{"limit-low": 2, "limit-high": 10}[intent]
	if limit != 0 {
		reg.Limits.Calls = limit
		reg.Limits.Millis = 30000
	}
	var lookups atomic.Int32
	var oldTarget atomic.Value
	compare := intent == "compare" || intent == "forget-during-setup"
	var adapter *setupFixture
	if compare {
		adapter = newSetupFixture(t, setupFixtureOptions{})
	}
	var saves atomic.Int32
	f := newRealtimeTransportFixture(t, func(ln net.Listener) net.Listener {
		if standalone {
			return lessonFrontendListener{ln, t.Context()}
		}
		return &capabilityFixtureListener{Listener: ln}
	}, nil, func(cfg *serviceConfig) {
		if standalone {
			cfg.requiredActivity = ReservedTrainingActivity
		}
		if intent == "withdraw" || intent == "handoff" {
			cfg.beforeActivityPCM = func() {
				select {
				case queued <- struct{}{}:
				default:
				}
				select {
				case <-release:
				case <-t.Context().Done():
				}
			}
		}
		if intent == "unpublished" {
			var pending atomic.Bool
			cfg.observeMemoryResult = func(name, status string) {
				if name == "memory_search" {
					pending.Store(true)
				}
			}
			cfg.beforeActivityDispatch = func() {
				if pending.Swap(false) {
					queued <- struct{}{}
					select {
					case <-release:
					case <-t.Context().Done():
					}
				}
			}
		}
		cfg.fixtureMemory = reg
		cfg.clientPolicy = true
		if output != nil {
			cfg.conversationLoader = func(ctx context.Context, r *memory.Registry) (*conversationBundle, error) {
				bundle, err := loadTrainingConversation(ctx, r)
				if err == nil {
					bundle.output = *output
				}
				return bundle, err
			}
		}
		speak := activityOwnerFixtureConfig().activitySpeech
		cfg.activitySpeech = func(ctx context.Context, line string, slow bool) ([]byte, error) {

			if instructorVoice(ctx) != (output == nil || output.Announcement == "narrator") {
				t.Error("Memory announcement used wrong voice")
			}
			if intent == "empty" && line != "No matches." {
				t.Error("incorrect empty search response")
			}
			if invalidQuery != "" && strings.Contains(line, "Indigo") {
				t.Error("invalid lookup returned Primary data")
			}
			if intent == "partial" && line != "Partial results include A and B." {
				t.Error("unqualified comparison", line)
			}
			return speak(ctx, line, slow)
		}
		cfg.activityModel = func(ctx context.Context, lane int, instructions, input string, schema object, _ func(string) bool) (object, error) {
			var data struct {
				Utterance, Request string
				Tools              []struct{ Name string }
				Result             struct {
					Matches     []memory.Hit
					Citation    memory.Hit
					Text, Error string
				}
			}
			if err := json.Unmarshal([]byte(input), &data); err != nil {
				t.Error(err)
			}
			if strings.Contains(instructions, "separate response containing only") {
				t.Error("Realtime instructions on Activity request")
			}
			if intent == "empty" {
				if data.Utterance != "" {
					return object{"tool": "memory_search", "arguments": `{"source":"fallon","query":"absentmarker","intent":"lookup"}`}, nil
				}
				if data.Result.Error != "" || len(data.Result.Matches) != 0 || !strings.Contains(input, `"matches":[]`) || strings.Contains(input, `"partial":true`) {
					t.Error("expected complete zero-hit search", input)
				}
				return object{"tool": "", "arguments": "", "line": "No matches."}, nil
			}
			if limit != 0 {
				if data.Utterance != "" {
					return object{"tool": "memory_list", "arguments": "{}"}, nil
				}
				offered := false
				for _, tool := range data.Tools {
					if tool.Name == "memory_list" {
						offered = true
					}
				}
				n := int(lookups.Add(1))
				if offered && n < limit {
					return object{"tool": "memory_list", "arguments": "{}", "line": ""}, nil
				}
				if offered || n != limit {
					t.Error("lookup budget", n, limit, offered)
				}
				return object{"tool": "", "arguments": "", "line": "Done."}, nil
			}
			if lane != 0 {
				t.Error("extra model call")
			}
			if data.Utterance == "again" {
				if intent == "prior-current" {
					return object{"tool": "memory_search", "arguments": `{"query":"Indigo","intent":"lookup"}`}, nil
				}
				if intent == "prior-target" {
					raw, _ := json.Marshal(object{"action": "forget", "target": oldTarget.Load(), "original": "Call me Indigo", "text": ""})
					return object{"tool": "memory_change", "arguments": string(raw)}, nil
				}
				if strings.Contains(input, "Indigo") {
					t.Error("prior result in new proposal")
				}
				return object{"tool": "memory_search", "arguments": `{"source":"fallon","query":"ordinary","intent":"lookup"}`}, nil
			}
			if data.Request == "again" {
				if prior {
					if len(data.Result.Matches) == 1 {
						return object{"tool": "memory_read", "arguments": `{"match":1}`, "line": ""}, nil
					}
					if intent == "prior-current" {
						if data.Result.Text != "Call me Indigo" {
							t.Error("missing current dependency")
						}
					} else if !strings.Contains(data.Result.Text, "ordinary") || strings.Contains(input, "Indigo") || strings.Contains(input, "memories/") || strings.Contains(instructions, "Indigo") {
						t.Error("wrong second input", input)
					}
					queued <- struct{}{}
					select {
					case <-release:
					case <-ctx.Done():
						return nil, ctx.Err()
					}
					return object{"tool": "", "arguments": "", "line": "Second result."}, nil
				}
				if strings.Contains(input, "Indigo") || strings.Contains(input, "memories/") {
					t.Error("prior read entered new request")
				}
				return object{"tool": "", "arguments": "", "line": "New search."}, nil
			}

			action := intent
			if prior || compare || intent == "unpublished" || intent == "withdraw" || intent == "handoff" || intent == "followup" {
				action = "lookup"
			}
			if action == "invalid" {
				action = "forget"
			}
			if data.Utterance != "" {
				if intent == "save" || intent == "mixed" {
					result := object{"tool": "memory_change", "arguments": recordFeedback}
					if intent == "mixed" {
						result["line"] = "Also speak."
						result["speaker_role"] = "tower"
					}
					return result, nil
				}
				if intent == "partial" {
					return object{"tool": "memory_search", "arguments": `{"source":"fallon","query":"checkpoint","intent":"lookup"}`}, nil
				}
				if intent == "fallon" {
					return object{"tool": "memory_search", "arguments": `{"source":"fallon","query":"ordinary","intent":"lookup"}`}, nil
				}
				args := `{"query":"Indigo","intent":"` + action + `"}`
				if invalidQuery != "" {
					args = invalidQuery
				}

				return object{"tool": "memory_search", "arguments": args}, nil
			}
			if data.Request != "nickname" || strings.Contains(instructions, "Fallon coaching") {
				t.Error("wrong Memory continuation", input)
			}
			if intent == "followup" {
				return object{"tool": "memory_read", "arguments": `{"match":1}`, "line": "Also speak."}, nil
			}
			if intent == "partial" {
				switch {
				case len(data.Result.Matches) == 2:
					return object{"tool": "memory_read", "arguments": `{"match":1}`, "line": ""}, nil
				case strings.Contains(data.Result.Text, "checkpoint a.md"):
					if !strings.Contains(input, `"partial":true`) || !strings.Contains(input, `"b.md"`) || !strings.Contains(input, `"match":2`) {
						t.Error("cannot qualify incomplete search or select second match")
						return object{"tool": "", "arguments": "", "line": "Only A."}, nil
					}
					return object{"tool": "memory_read", "arguments": `{"match":2}`, "line": ""}, nil
				case strings.Contains(data.Result.Text, "checkpoint b.md") && strings.Contains(input, "checkpoint a.md") && strings.Contains(input, `"partial":true`):
					return object{"tool": "", "arguments": "", "line": "Partial results include A and B."}, nil
				default:
					t.Error("unexpected lookup", input)
					return nil, nil
				}
			}
			if intent == "fallon" {
				if len(data.Result.Matches) != 1 || data.Result.Matches[0].Path != "guide.md" {
					t.Error("missing ordinary Fallon guide", input)
				}
				return object{"tool": "", "arguments": "", "line": "Found."}, nil
			}

			if invalidQuery != "" {
				if data.Result.Error != "invalid" || len(data.Result.Matches) > 0 || data.Result.Text != "" {
					t.Error("invalid query returned data", input)
				}
				return object{"tool": "", "arguments": "", "line": "No lookup result."}, nil
			}
			if compare {
				switch {
				case len(data.Result.Matches) == 1:
					return object{"tool": "memory_read", "arguments": `{"match":` + strconv.Itoa(data.Result.Matches[0].Match) + `}`, "line": ""}, nil
				case data.Result.Text == "Call me Indigo":
					return object{"tool": "memory_search", "arguments": `{"source":"fallon","query":"ordinary"}`, "line": ""}, nil
				case strings.Contains(data.Result.Text, "ordinary"):
					if withdrawal != nil {
						if !strings.Contains(input, "Call me Indigo") || !activitySourcesValid(ctx) {
							t.Error("expected live nickname in pending comparison")
						}
						result, err := adapter.setup.runClientActivityModel(ctx, instructions, input, schema, nil)
						if ctx.Err() != nil || activitySourcesValid(ctx) {
							t.Error("expected withdrawal with live model context")
						}
						select {
						case withdrawal.finished <- err:
						case <-adapter.ctx.Done():
							t.Error("comparison did not finish before fixture deadline")
						}
						return result, err
					}
					return adapter.setup.runClientActivityModel(ctx, instructions, input, schema, nil)
				default:
					t.Error("unexpected comparison result", input)
					return nil, nil
				}
			}
			if intent == "unpublished" {
				t.Error("withdrawn result entered model")
				return nil, nil
			}
			if len(data.Result.Matches) == 1 {
				return object{"tool": "memory_read", "arguments": `{"match":1}`, "line": ""}, nil
			}
			if data.Result.Citation.Target == "" || data.Result.Text != "Call me Indigo" {
				t.Error(input)
				return nil, nil
			}
			if action == "lookup" {
				if prior {
					oldTarget.Store(data.Result.Citation.Target)
				}
				return object{"tool": "", "arguments": "", "line": "Your nickname is Indigo."}, nil
			}
			target := data.Result.Citation.Target
			if intent == "invalid" {
				target += "stale"
			}
			text := ""
			if action == "correct" {
				text = "Call me Amber"
			}
			raw, _ := json.Marshal(object{"action": action, "target": target, "original": data.Result.Text, "text": text})
			return object{"tool": "memory_change", "arguments": string(raw), "line": ""}, nil
		}

		installFixtureSession(cfg)
		if controlled != nil && (intent == "correct" || intent == "forget") {
			cfg.memoryRequest = controlled.edit(t, intent)
		}
		if intent == "prior-dependent" || intent == "prior-normal" || intent == "prior-target" {
			model := cfg.activityModel
			cfg.trainingSession = func(*trainingMaterials) trainingSession {
				return &historyFixtureSession{fixtureSession: fixtureSession{model}}
			}
		}
		if intent == "save" || intent == "mixed" {
			cfg.memoryRequest = func(_ *memory.Job, _ context.Context, name, raw string) object {
				if name != "memory_change" || raw != recordFeedback {
					t.Error("wrong Memory operation", name, raw)
				}
				saves.Add(1)
				return object{"status": "checkout_blocked"}
			}
		}
	}, realtimeTestTransport{eventDriven: true})
	p := attachOwnerFixture(t, f.ln, false)
	p.send(object{"type": activityRequest, "request_id": 20, "op": "start", "activity": ReservedTrainingActivity, "conversation_id": p.conversation, "activity_revision": "0"})
	p.until("activity_reply", object{"result": "ok"})
	p.send(object{"type": "media_ready", "request_id": 100, "ready": true})
	p.until("reply", object{"request_id": float64(100), "result": "ok"})
	p.send(object{"type": "start", "request_id": 101})
	op := p.until("reply", object{"request_id": float64(101), "result": "ok"})["operation_id"]
	f.watch(f.peers)
	if err := p.c.SetDeadline(time.Now().Add(25 * time.Second)); err != nil {
		t.Fatal(err)
	}
	stop := noStopReport()
	send := func(id int, text string) {
		t.Helper()
		request := 102 + id*2
		stopAndStart(p.peer, op, request, id, stop)
		stop = noStopReport()
		if got := p.until("reply", object{"request_id": float64(request)}); got["result"] != "ok" {
			t.Fatal(got)
		}
		pcm := testPCM(2400, 2)
		for start := 0; start < len(pcm); start += maxFrame * 2 {
			sendInputFrame(p.peer, op, id, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
			f.wsCommand("input_audio_buffer.append")
		}
		endInput(p.peer, op, request+1, id, len(pcm)/2)
		f.wsCommand("input_audio_buffer.commit")
		item := "pilot-" + strconv.Itoa(id)
		f.provider(f.committed(item))
		f.provider(pilotFinal(item, text))
	}
	play := func() {
		t.Helper()
		p.until("output_audio", nil)
		done := p.until("output_done", nil)
		p.send(object{"type": "playback", "operation_id": op, "output_id": done["output_id"], "state": "complete", "played_samples": done["final_samples"]})
	}

	request := "nickname"
	if intent == "save" || intent == "mixed" {
		request = "Record that the explanation missed the units and sync it."
	}
	send(1, request)
	if intent == "mixed" || intent == "followup" {
		p.untilWithout("status", object{"reason": "activity_playback_unavailable"}, "output_audio")
		if saves.Load() != 0 {
			t.Fatal("combined result executed")
		}
		return
	}
	if intent == "save" {
		play()
		if saves.Load() != 1 {
			t.Fatal("save count", saves.Load())
		}
		return
	}
	if prior {
		play()
		send(2, "again")
		if intent == "prior-target" {
			play()
			controlled.unchanged(t, reg)
			return
		}
		select {
		case <-queued:
		case <-time.After(10 * time.Second):
			t.Fatal("no second read")
		}
		if intent != "prior-normal" {
			controlled.forget(t, t.Context(), reg)
		}
		close(release)
		if intent == "prior-current" || intent == "prior-dependent" {
			p.untilWithout("status", object{"reason": "activity_playback_unavailable"}, "output_audio")
			return
		}
		play()
		return
	}
	if compare {
		if withdrawal != nil {
			withdrawal.check(t, adapter, reg)
			return
		}
		checkMemoryAdapter(t, adapter)
		play()
		send(2, "again")
		play()
		return
	}
	if intent == "empty" || intent == "partial" || limit != 0 || invalidQuery != "" {
		play()
		return
	}
	if intent == "unpublished" {
		select {
		case <-queued:
		case <-time.After(10 * time.Second):
			t.Fatal("missing withdrawal point")
		}
		controlled.forget(t, t.Context(), reg)
		close(release)
		for {
			status := p.untilWithout("status", nil, "output_audio", "output_done")
			if status["reason"] == "activity_playback_unavailable" || status["operation_id"] == nil {
				break
			}
		}
		return
	}
	if intent == "fallon" {
		p.until("output_audio", nil)
		return
	}
	if intent == "withdraw" || intent == "handoff" {
		select {
		case <-queued:
		case <-time.After(10 * time.Second):
			t.Fatal("no queued audio")
		}
		var next *ownerFixturePeer
		if intent == "withdraw" {
			memoryWrite(t, reg.Path(), "{}")
		} else {
			next = attachOwnerFixture(t, f.ln, false)
			next.send(selectVoiceRequest(next.voiceState, 80))
			next.untilWithout(voiceSelectReply, object{"result": "busy_reply"}, "output_audio")
			if err := p.c.Close(); err != nil {
				t.Fatal(err)
			}
			p = nil
			paused := next.untilWithout(voiceStateType, object{"role": "paused"}, "output_audio")
			close(release)
			next.send(selectVoiceRequest(paused, 81))
			if got := next.untilWithout(voiceSelectReply, nil, "output_audio"); got["result"] != "ok" {
				for id := 82; got["result"] != "ok"; id++ {
					if got["result"] != "busy_transition" || id > 120 {
						t.Fatal(got)
					}
					time.Sleep(10 * time.Millisecond)
					next.send(selectVoiceRequest(paused, id))
					got = next.untilWithout(voiceSelectReply, nil, "output_audio")
				}
			}
		}
		if next == nil {
			close(release)
		}
		for _, listener := range []*ownerFixturePeer{p, next} {
			if listener != nil {
				listener.send(object{"type": "heartbeat"})
				listener.untilWithout("heartbeat", nil, "output_audio", "output_done")
			}
		}
		return
	}
	if intent == "lookup" {
		p.until("output_audio", nil)
		done := p.until("output_done", nil)
		p.send(object{"type": "playback", "operation_id": op, "output_id": done["output_id"], "state": "complete", "played_samples": done["final_samples"]})
		if standalone {
			return
		}
		checkPublishedHistory(t, f.ln, p.conversation, "nickname", "Your nickname is Indigo.")
		p.send(object{"type": activityRequest, "request_id": 180, "op": "end", "activity": ReservedTrainingActivity, "conversation_id": p.conversation, "activity_revision": "1"})
		p.until("activity_reply", object{"result": "ok"})
		memoryWrite(t, reg.Path(), "{}")
		if err := p.c.Close(); err != nil {
			t.Fatal(err)
		}
		rejoined := checkPublishedHistory(t, f.ln, p.conversation, "nickname", "Your nickname is Indigo.")
		rejoined.send(restartRequest(2, object{"conversation_id": p.conversation}))
		ack := (&ownerFixturePeer{peer: rejoined}).untilWithout("conversation_restart_reply", object{"result": "ok"}, "output_audio")
		if ack["conversation_id"] == p.conversation {
			t.Fatal("restart preserved old identity")
		}
		checkPublishedHistory(t, f.ln, ack["conversation_id"])
		return
	}
	status := p.until("status", object{"operation_id": nil})
	if intent == "invalid" {
		controlled.unchanged(t, reg)
		return
	}
	if status["reason"] != "operation_ended" {
		t.Fatal(status)
	}
	if controlled != nil {
		controlled.Check()
		if reg.Sources[1].Baseline() != strings.Repeat("c", 40) {
			t.Fatal("Training edit did not advance the Primary")
		}
		return
	}
	if memoryGit(t, primary.Root, "rev-parse", "HEAD") == before {
		t.Fatal(status, "edit not committed")
	}
	checkedSearch(t, reg.Lookup(""), "Indigo", 0)
	if strings.HasSuffix(intent, "correct") {
		checkedSearch(t, reg.Lookup(""), "Amber", 1)
	}
}

type setupWithdrawal struct {
	*trainingMemoryGit
	finished chan error
}

type trainingMemoryGit struct {
	*gitRequests
	note gitDocument
}

// The saved nickname and lesson are present at registration. Only the reads
// required by the scenario are allowed. Writes need separate expectations.
func newTrainingMemoryGit(t *testing.T, intent string) (*memory.Registry, *trainingMemoryGit) {
	t.Helper()
	g := newGitRequests(t)
	src := stationFiles(t, "fallon", "ordinary")
	gitDirectory(t, src)
	grantInstructions(t, src, "training", fallonInstructions()...)
	p := stationFiles(t, "personal", "Call me Indigo")
	p.Kind, p.Permission = "primary", "read_write"
	gitDirectory(t, p)
	lesson, base := strings.Repeat("a", 40), strings.Repeat("b", 40)
	r := g.openSources(memoryConfig(t, src, p), map[string]string{src.ID: lesson, p.ID: base})
	g.Expect(src.Root, 1, "commit\n", "cat-file", "-t", lesson)
	for _, doc := range lessonDocuments(t) {
		g.document(src.Root, lesson, doc)
	}
	guide := gitDocument{"guide.md", strings.Repeat("8", 40), "# Station\n\n## Lobby\nordinary\n"}
	note := gitDocument{"memories/nickname.md", strings.Repeat("1", 40), "# Station\n\n## Lobby\nCall me Indigo\n"}
	// Each turn pins both sources at admission and checks lesson guidance.
	turns := 1
	if strings.HasPrefix(intent, "prior-") || intent == "compare" {
		turns++
	}
	if intent == "prior-target" {
		g.Tip(p.Root, "main", base, 1)
	}
	g.Expect(p.Root, turns+1, "commit\n", "cat-file", "-t", base)
	g.Expect(src.Root, turns*2+1, "commit\n", "cat-file", "-t", lesson)
	switch intent {
	case "bad-intent", "missing", "unknown", "oversize", "save", "mixed", "limit-low", "limit-high":
		// Invalid inputs, list calls and dispatch checks must never read a blob.
	case "empty", "fallon":
		g.enumerate(src.Root, lesson, intent == "fallon", guide)
	case "partial":
		var docs []gitDocument
		for i, path := range []string{"a.md", "b.md", "c.md"} {
			docs = append(docs, gitDocument{path, strings.Repeat(strconv.Itoa(i+1), 40), "checkpoint " + path})
		}
		g.enumerate(src.Root, lesson, true, docs...)
		g.read(src.Root, lesson, docs[0])
		g.read(src.Root, lesson, docs[1])
	default:
		g.enumerate(src.Root, lesson, false, guide)
		g.enumerate(p.Root, base, true, note)
		if intent != "unpublished" && intent != "followup" {
			g.read(p.Root, base, note)
		}
		switch intent {
		case "prior-current":
			g.enumerate(src.Root, lesson, false, guide)
			g.enumerate(p.Root, base, true, note)
			g.read(p.Root, base, note)
		case "prior-dependent", "prior-normal", "prior-withdraw", "compare", "forget-during-setup":
			g.enumerate(src.Root, lesson, true, guide)
			g.read(src.Root, lesson, guide)
		}
		if intent == "compare" {
			g.enumerate(src.Root, lesson, true, guide)
		}
	}
	return r, &trainingMemoryGit{g, note}
}

func (g *trainingMemoryGit) unchanged(t *testing.T, reg *memory.Registry) {
	t.Helper()
	g.Check() // An attempted write already fails the recorder, even if it aborts.
	if reg.Sources[1].Baseline() != strings.Repeat("b", 40) {
		t.Fatal("stale citation changed the Primary baseline")
	}
}

// Exercise the other attachment mode for each edit without a second repository.
// Only the job and citation identifiers are dynamic. Rio builds the edit and
// must publish the expected bytes through its ordinary permission checks.
func (g *trainingMemoryGit) edit(t *testing.T, action string) func(*memory.Job, context.Context, string, string) object {
	return func(job *memory.Job, ctx context.Context, name, raw string) object {
		edit, ok := parseMemoryEdit(raw)
		edited := editedGuide()
		edited.path = g.note.path
		want := memory.Edit{Action: action, Original: "Call me Indigo", Target: edit.Target}
		if action == "correct" {
			want.Text = "Call me Amber"
			edited.text = strings.Replace(g.note.text, want.Original, want.Text, 1)
		}
		if !ok || name != "memory_change" || edit.Target == "" || edit != want {
			t.Error("unexpected Training edit", name, raw)
			return nil
		}
		g.publication(job, want, g.note, edited, strings.Repeat("c", 40), edited.entry())
		copy := *job
		return saveMemory(ctx, &copy, raw)
	}
}

func (g *trainingMemoryGit) forget(t *testing.T, ctx context.Context, reg *memory.Registry) {
	t.Helper()
	p := reg.Sources[1]
	g.Expect(p.Root, 1, "commit\n", "cat-file", "-t", p.Baseline())
	job := admittedJob(t, reg, "withdraw-name")
	g.enumerate(p.Root, job.Base(), true, g.note)
	edited := editedGuide()
	edited.path = g.note.path
	next := strings.Repeat("c", 40)
	g.publication(job, memory.Edit{Action: "forget", Original: "Call me Indigo"}, g.note, edited, next, edited.entry())
	if result := saveMemory(ctx, job, `{"action":"forget","original":"Call me Indigo","text":""}`); result["status"] != memory.Committed || p.Baseline() != next || !reg.IsCurrent() {
		t.Fatal(result)
	}
	g.Check()
}

func (w *setupWithdrawal) check(t *testing.T, f *setupFixture, reg *memory.Registry) {
	t.Helper()
	select {
	case f.wire = <-f.peers:
		defer f.wire.CloseNow()
	case <-f.ctx.Done():
		t.Fatal("no model connection")
	}
	kind, raw, err := f.wire.Read(f.ctx)
	var update object
	if err != nil || kind != websocket.MessageText || json.Unmarshal(raw, &update) != nil || update["type"] != "session.update" {
		t.Fatal("expected session.update", err)
	}
	session := update["session"].(object)
	instructions := session["instructions"].(string)
	if strings.Contains(instructions, "Indigo") || strings.Contains(instructions, "ordinary") {
		t.Fatal("lookup text in session.update")
	}
	w.Check()
	w.forget(t, f.ctx, reg)
	f.provider(object{"type": "session.updated", "session": session})
	// Read the wire directly: the normal command watcher also closes its
	// channel on malformed frames, cancellation and other read failures.
	_, _, err = f.wire.Reader(f.ctx)
	if !errors.Is(err, io.EOF) {
		t.Fatal("expected model EOF without another command", err)
	}
	select {
	case err := <-w.finished:
		if err != errPrivateTextTask || f.ctx.Err() != nil {
			t.Fatal("expected rejection after successful setup", err, f.ctx.Err())
		}
	case <-f.ctx.Done():
		t.Fatal("model did not retire")
	}
}

// Drive the production isolated Activity adapter through a local WebSocket.
// The acknowledgment separates the two source-bearing write boundaries.
func checkMemoryAdapter(t *testing.T, f *setupFixture) {
	t.Helper()
	f.watch(f.peers)
	session := f.wsCommand("session.update")["session"].(object)
	instructions := session["instructions"].(string)
	if strings.Contains(instructions, "Indigo") || strings.Contains(instructions, "ordinary") {
		t.Fatal("lookup text in session instructions")
	}
	f.provider(object{"type": "session.updated", "session": session})
	frame := f.wsCommand("response.create")
	input := frame["response"].(object)["input"].([]any)[0].(object)["content"].([]any)[0].(object)["text"].(string)
	for _, want := range []string{"Call me Indigo", "ordinary", "memories/", "guide.md"} {
		if !strings.Contains(input, want) {
			t.Errorf("missing passage or citation %q", want)
		}
	}
	req := frame["event_id"]
	f.provider(object{"type": "response.created", "response": object{"id": "comparison", "metadata": object{"request": req}}})
	f.provider(object{"type": "response.done", "response": object{"id": "comparison", "status": "completed", "metadata": object{"request": req}, "output": []object{{"type": "function_call", "id": "compare-result", "name": "activity_result", "arguments": `{"tool":"","arguments":"","line":"Compared both notes."}`}}}})
}

func ackTrainingDelete(t *testing.T, f *realtimeFixture, id string) {
	t.Helper()
	if cmd := f.wsCommand("conversation.item.delete"); cmd["item_id"] != id {
		t.Fatal("wrong retired item", cmd)
	}
	f.provider(object{"type": "conversation.item.deleted", "item_id": id})
}

func TestTrainingProductReturnToGeneral(t *testing.T) {
	for _, mode := range []string{"standalone", "paired", "missing-ack", "prior-general", "prior-unchanged", "prior-lookup", "prior-lookup-unchanged"} {
		t.Run(mode, func(t *testing.T) {
			src := fallonSource(t)

			var attempts atomic.Int32
			prior := strings.HasPrefix(mode, "prior-")
			lookup := strings.HasPrefix(mode, "prior-lookup")
			withdrawn := mode == "prior-general" || mode == "prior-lookup"
			reg := memoryFixture(t, src)
			if prior {
				primary, _ := changeRepositories(t)
				saveGeneralNickname(t, primary)
				reg = memoryFixture(t, src, primary)
			}
			f := newRealtimeTransportFixture(t, func(ln net.Listener) net.Listener {
				if mode == "standalone" {
					return lessonFrontendListener{ln, t.Context()}
				}
				return &capabilityFixtureListener{Listener: ln}
			}, nil, func(cfg *serviceConfig) {
				cfg.fixtureMemory = reg
				cfg.clientPolicy = true
				withdraw := func(ctx context.Context) {
					if result := saveMemory(ctx, admittedJob(t, reg, "withdraw-prior"), `{"action":"forget","original":"Call me Indigo","text":""}`); result["status"] != memory.Committed {
						t.Error(result)
					}
				}
				speak := activityOwnerFixtureConfig().activitySpeech
				cfg.activitySpeech = func(ctx context.Context, text string, slow bool) ([]byte, error) {
					if mode == "prior-general" {
						withdraw(ctx)
					}
					return speak(ctx, text, slow)
				}
				cfg.activityModel = func(ctx context.Context, lane int, instructions, input string, _ object, _ func(string) bool) (object, error) {
					if strings.Contains(input, `"utterance":`) {
						if lookup && strings.Contains(input, "again") {
							attempts.Add(1)
							if withdrawn {
								withdraw(ctx)
							}
							return object{"tool": "memory_search", "arguments": `{"source":"fallon","query":"ordinary","intent":"lookup"}`}, nil
						}
						return lessonResult("instructor", "Call the tower."), nil
					}
					if !lookup || strings.Contains(input, "Indigo") || !strings.Contains(input, "guide.md") {
						t.Error("unexpected follow-up", input)
					}
					return object{"tool": "", "arguments": "", "line": "Found."}, nil
				}
				installFixtureSession(cfg)
			}, realtimeTestTransport{eventDriven: true})
			p := attachActivityFixture(t, f.ln, false, true, baseDefinitionFeature, baseGeneralFeature, generalFeature)
			baseRequest(p.peer, p.conversation, 12, "register", "ok", object{"definition": baseDefinitionFixture("", "")})
			p.send(object{"type": "media_ready", "request_id": 100, "ready": true})
			p.until("reply", object{"request_id": float64(100), "result": "ok"})
			p.send(object{"type": "start", "request_id": 101})
			op := p.until("reply", object{"request_id": float64(101), "result": "ok"})["operation_id"]
			f.watch(f.peers)
			if err := p.c.SetDeadline(time.Now().Add(20 * time.Second)); err != nil {
				t.Fatal(err)
			}
			selectLesson := func(action string, revision int) {
				p.send(object{"type": activityRequest, "request_id": 20 + revision, "op": action, "activity": ReservedTrainingActivity, "conversation_id": p.conversation, "activity_revision": strconv.Itoa(revision)})
				p.until("activity_reply", object{"result": "ok"})
			}
			inputs := []string{"First General", "brief", "Second General", "brief"}
			back := 2
			if lookup {
				inputs = []string{"First General", "brief", "search again", "Second General"}
				back = 3
			}
			for id, text := range inputs {
				general := id == 0 || id == back
				if id == 1 {
					selectLesson("start", 0)
				}
				if id == back {
					selectLesson("end", 1)
					if withdrawn {
						p.send(object{"type": "utterance_start", "request_id": 180, "operation_id": op, "utterance_id": id + 1, "interruption": object{"kind": "none"}})
						p.until("reply", object{"request_id": float64(180), "reason": "operation_ended"})
						f.commands = make(chan object, 32)
						p.send(object{"type": "start", "request_id": 181})
						op = p.until("reply", object{"request_id": float64(181), "result": "ok"})["operation_id"]
						f.watch(f.peers)
						restored := f.wsCommand("conversation.item.create")["item"].(object)
						body, _ := json.Marshal(restored)
						if restored["id"] != "rio-general-restore" || !strings.Contains(string(body), "First General") || strings.Contains(string(body), "Indigo") || strings.Contains(string(body), "brief") || strings.Contains(string(body), "search again") || strings.Contains(string(body), "Found.") {
							t.Fatal("wrong restored General context", string(body))
						}
					}
				}
				if id > back && prior {
					break
				}
				if id > back {
					selectLesson("start", 2)
				}
				request := 102 + id*2
				p.send(object{"type": "utterance_start", "request_id": request, "operation_id": op, "utterance_id": id + 1, "interruption": object{"kind": "none"}})
				p.until("reply", object{"request_id": float64(request), "result": "ok"})
				pcm := testPCM(2400, 2)
				for start := 0; start < len(pcm); start += maxFrame * 2 {
					sendInputFrame(p.peer, op, id+1, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
					f.wsCommand("input_audio_buffer.append")
				}
				endInput(p.peer, op, request+1, id+1, len(pcm)/2)
				if id == back && mode == "missing-ack" {
					if cmd := f.wsCommand("conversation.item.delete"); cmd["item_id"] != "pilot-1" {
						t.Fatal("wrong pending deletion", cmd)
					}
					f.deadline <- time.Now()
					select {
					case cmd, ok := <-f.commands:
						if ok {
							t.Fatal("provider reused before deletion confirmed", cmd["type"])
						}
					case <-f.ctx.Done():
						t.Fatal("provider did not close")
					}
					return
				}
				if id == back && !withdrawn {
					for n := 1; n < back; n++ {
						ackTrainingDelete(t, f, "pilot-"+strconv.Itoa(n))
					}
				}
				if general {
					f.wsCommand("session.update")
				}
				f.wsCommand("input_audio_buffer.commit")
				item := "pilot-" + strconv.Itoa(id)
				f.provider(f.committed(item))
				f.provider(pilotFinal(item, text))
				if general {
					response := f.wsCommand("response.create")["response"].(object)
					if response["conversation"] != nil || response["input"] != nil {
						t.Fatal("lost default General history")
					}
					key := "general-" + strconv.Itoa(id)
					if prior && id == 0 {
						response = readGeneralNickname(t, f, response)
					}
					f.provider(object{"type": "response.created", "response": object{"id": key, "metadata": response["metadata"]}})
					f.provider(responsePCM(key, testPCM(1440, 2)))
					f.provider(responsePartDone(key))
					f.provider(responseTerminal(key))
				}
				{
					p.until("output_audio", nil)
					done := p.until("output_done", nil)
					p.send(object{"type": "playback", "operation_id": op, "output_id": done["output_id"], "state": "complete", "played_samples": done["final_samples"]})
				}
			}
			if lookup {
				if attempts.Load() != 1 {
					t.Fatal("Memory requests", attempts.Load())
				}
				checkPublishedHistory(t, f.ln, p.conversation, "First General", "brief", "Call the tower.", "search again", "Found.", "Second General")
			}
			if mode == "paired" {
				checkPublishedHistory(t, f.ln, p.conversation, "First General", "brief", "Call the tower.", "Second General", "brief", "Call the tower.")
			}
		})
	}
}

func readGeneralNickname(t *testing.T, f *realtimeFixture, response object) object {
	t.Helper()
	for i, name := range []string{"memory_search", "memory_read"} {
		raw := []string{`{"query":"Indigo","intent":"lookup"}`, `{"match":1}`}[i]
		f.provider(object{"type": "response.created", "response": object{"id": name, "metadata": response["metadata"]}})
		f.provider(object{"type": "response.done", "response": object{"id": name, "status": "completed", "output": []object{{"id": "item-" + name, "type": "function_call", "status": "completed", "call_id": "call-" + name, "name": name, "arguments": raw}}}})
		result := f.wsCommand("conversation.item.create")["item"].(object)
		if i == 1 && !strings.Contains(result["output"].(string), "Indigo") {
			t.Fatal(result)
		}
		response = f.wsCommand("response.create")["response"].(object)
	}
	return response
}
