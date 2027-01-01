package voice

import (
	"context"
	"encoding/json"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
)

type primaryScript struct {
	*setupFixture
	*trainingPrimary
	history []string
	turn    *memoryTurn
	origin  *voiceAttachment
}

func newPrimaryScript(t *testing.T) *primaryScript {
	f := newSetupFixture(t, setupFixtureOptions{})
	l := &trainingMaterials{output: radioFixtureOutput()}
	l.ctx, l.cancel = context.WithCancelCause(f.ctx)
	t.Cleanup(func() { l.cancel(context.Canceled) })
	l.guidance.Store(&instructionSet{})
	return &primaryScript{setupFixture: f, trainingPrimary: l.newPrimary(f.setup.openTrainingPrimary)}
}

type scriptedPrimaryTurn struct {
	lineSchema object
	cancel     context.CancelFunc
	reply      *activityReply
	response   object
	done       chan *primaryDecision
}

func (f *primaryScript) connect() {
	f.commands = make(chan object, 32)
	f.watch(f.peers)
	session := f.wsCommand("session.update")["session"].(object)
	if session["instructions"] != primaryDirection || !strings.Contains(session["instructions"].(string), "Call Memory silently") || len(session["tools"].([]any)) != 0 {
		f.t.Fatalf("unexpected persistent instructions or tools: %v", session)
	}
	f.provider(object{"type": "session.updated", "session": session})
}

func (f *primaryScript) message(role, text string) {
	f.t.Helper()
	f.receiveMessage(role, text)()
}

func (f *primaryScript) assistant(role, text string) {
	f.t.Helper()
	body, _ := json.Marshal(lessonResult(role, text))
	f.message("assistant", string(body))
}

func (f *primaryScript) receiveMessage(role, text string) func() {
	f.t.Helper()
	item := f.wsCommand("conversation.item.create")["item"].(object)
	parts := item["content"].([]any)
	part := map[string]string{"user": "input_text", "assistant": "output_text"}[role]
	if item["type"] != "message" || item["role"] != role || len(parts) != 1 ||
		parts[0].(object)["type"] != part || parts[0].(object)["text"] != text {
		f.t.Fatalf("unexpected history item: %v", item)
	}
	f.history = append(f.history, role+":"+text)
	return func() {
		f.provider(object{"type": "conversation.item.added", "item": item})
		f.provider(object{"type": "conversation.item.done", "item": item})
	}
}

func (f *primaryScript) start(text string, memory bool) *scriptedPrimaryTurn {
	f.t.Helper()
	ctx, cancel := context.WithCancel(f.ctx)
	f.t.Cleanup(cancel)
	r := &activityReply{ctx: f.lesson.ctx, guidance: &f.lesson.guidance}
	if f.turn != nil {
		r.generation = &generation{memory: f.turn, origin: f.origin}
	}
	q := &scriptedPrimaryTurn{cancel: cancel, reply: r, done: make(chan *primaryDecision, 1)}
	def := interaction.Definition{}
	if memory {
		def.LocalProposals = map[string]interaction.ProposalCategory{"memory_search": interaction.ConversationProposal}
		def.Tools = []object{{"type": "function", "name": "memory_search", "parameters": object{"type": "object"}}}
	}
	go func() {
		d, err := f.decide(clientActivityJob{local: r}.sourceContext(ctx), trainingInput{
			instructions: "pinned-guide", referenceData: `[{"path":"reference-index","text":"reference-facts"}]`,
		}, def, text)
		if (err == nil) != (d != nil) {
			f.t.Error("decision and error disagree")
		}
		q.done <- d
	}()
	if f.wire == nil {
		f.connect()
	}
	f.message("user", text)
	create := f.wsCommand("response.create")
	response := create["response"].(object)
	_, explicit := response["input"]
	tools := response["tools"].([]any)
	q.lineSchema = tools[0].(object)["parameters"].(object)
	if explicit || response["conversation"] != "none" || response["tool_choice"] != "required" ||
		response["parallel_tool_calls"] != false || tools[0].(object)["name"] != "final_line" ||
		memory && (len(tools) != 2 || tools[1].(object)["name"] != "memory_search") || !memory && len(tools) != 1 {
		f.t.Fatalf("wrong default context or tool offers: %v", response)
	}
	for _, marker := range []string{"pinned-guide", "reference-index", "reference-facts"} {
		if !strings.Contains(response["instructions"].(string), marker) {
			f.t.Fatalf("missing private lesson input %s", marker)
		}
	}
	raw, _ := json.Marshal(create)
	for _, private := range []string{text, "private-query", "raw-result", "never-published", "Old output", sampleClearance, "prior radio transmission"} {
		if strings.Contains(string(raw), private) {
			f.t.Fatalf("unexpected explicit input %q: %s", private, raw)
		}
	}
	q.response = object{"id": "resp-" + create["event_id"].(string), "metadata": response["metadata"], "conversation_id": nil}
	f.provider(object{"type": "response.created", "response": q.response})
	return q
}

func primaryCall(name, args string) object {
	return object{"id": "fn-" + name, "type": "function_call", "name": name, "arguments": args, "status": "completed"}
}

func TestConfiguredPrimaryOutput(t *testing.T) {
	for _, tc := range []struct {
		name   string
		output conversationOutput
		args   string
		valid  bool
	}{
		{"single", conversationOutput{}, `{"line":"Check filter."}`, true},
		{"unexpected role", conversationOutput{}, `{"line":"Check filter.","speaker_role":"tower"}`, false},
		{"blank", conversationOutput{}, `{"line":"  "}`, false},
		{"mixed", conversationOutput{}, `{"line":"Stop.","tool":"memory_search","arguments":"{}"}`, false},
		{"missing role", radioFixtureOutput(), `{"line":"Stop."}`, false},
		{"mapped", conversationOutput{map[string]string{"coach": "instructor", "dispatch": "tower"}, "coach"}, `{"speaker_role":"dispatch","line":"Stop."}`, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newPrimaryScript(t)
			f.lesson.output = tc.output
			q := f.start("Check lamp", true)
			properties := q.lineSchema["properties"].(object)
			required := q.lineSchema["required"].([]any)
			if properties["line"] == nil || q.lineSchema["additionalProperties"] != false || !slices.Contains(required, any("line")) {
				t.Fatal(q.lineSchema)
			}
			if tc.output.Voices == nil {
				if len(properties) != 1 || len(required) != 1 {
					t.Fatal("single voice required a role", q.lineSchema)
				}
			} else {
				roles := properties["speaker_role"].(object)["enum"].([]any)
				if !slices.Contains(required, any("speaker_role")) || len(roles) != len(tc.output.Voices) {
					t.Fatal(q.lineSchema)
				}
				for role := range tc.output.Voices {
					if !slices.Contains(roles, any(role)) {
						t.Fatal(q.lineSchema)
					}
				}
			}
			if got := f.finish(q, primaryCall("final_line", tc.args)); (got != nil) != tc.valid {
				t.Fatal("unexpected line admission", got)
			}
		})
	}
}

func (f *primaryScript) finish(q *scriptedPrimaryTurn, calls ...object) *primaryDecision {
	f.t.Helper()
	f.sendResult(q.response, calls...)
	d := <-q.done
	q.cancel()
	return d
}

func (f *primaryScript) sendResult(response object, calls ...object) {
	f.sendOrderedResult(response, "", calls...)
}

func (f *primaryScript) sendOrderedResult(response object, notice string, calls ...object) {
	if len(calls) == 1 {
		call := calls[0]
		f.provider(object{"type": "response.output_item.added", "response_id": response["id"],
			"item": object{"id": call["id"], "type": "function_call", "name": call["name"], "status": "in_progress"}})
		f.provider(object{"type": "response.function_call_arguments.done", "response_id": response["id"],
			"item_id": call["id"], "arguments": call["arguments"]})
		if notice == "before" {
			f.provider(object{"type": "conversation.item.done", "item": call})
		}
		f.provider(object{"type": "response.output_item.done", "response_id": response["id"], "item": call})
		if notice == "after" {
			f.provider(object{"type": "conversation.item.done", "item": call})
		}
	}
	response["status"], response["output"] = "completed", calls
	f.provider(object{"type": "response.done", "response": response})
}

func TestTrainingPrimaryItemCompletion(t *testing.T) {
	for _, order := range []string{"before", "after"} {
		t.Run(order, func(t *testing.T) {
			f := newPrimaryScript(t)
			q := f.start("request departure", false)
			call := primaryCall("final_line", `{"speaker_role":"tower","line":"Fly heading zero four zero."}`)
			f.sendOrderedResult(q.response, order, call)
			d := <-q.done
			q.cancel()
			if d == nil {
				t.Fatal("matching conversation completion lost the response")
			}
			g := q.output()
			g.activityOutput.role = "tower"
			const line = "Fly heading zero four zero."
			if !d.accept(g, line) || !f.published(d, g, line) {
				t.Fatal("missing publication")
			}
			f.assistant("tower", line)
			f.line("Why?", "instructor", "For separation.", true)
			if f.upgradeCount.Load() != 1 || len(f.history) != 4 {
				t.Fatal("lost history or repeated output")
			}
		})
	}
}

func TestTrainingPrimaryRejectsUnboundCompletion(t *testing.T) {
	const args = `{"speaker_role":"tower","line":"Radio."}`
	for _, fault := range []string{"unbound", "foreign response", "foreign item", "wrong function", "message", "incomplete", "duplicate", "different arguments", "missing terminal", "wrong terminal"} {
		t.Run(fault, func(t *testing.T) {
			f := newPrimaryScript(t)
			q := f.start("Call tower", true)
			call := primaryCall("final_line", args)
			if fault != "unbound" {
				f.provider(object{"type": "response.output_item.added", "response_id": q.response["id"],
					"item": object{"type": "function_call", "id": call["id"], "name": "final_line", "status": "in_progress"}})
			}
			item := primaryCall("final_line", args)
			notice := object{"type": "conversation.item.done", "item": item}
			switch fault {
			case "foreign response":
				notice["response_id"] = "foreign"
			case "foreign item":
				item["id"] = "other"
			case "wrong function":
				item["name"] = "memory_search"
			case "message":
				item["type"] = "message"
			case "incomplete":
				item["status"] = "incomplete"
			case "different arguments":
				item["arguments"] = `{"speaker_role":"instructor","line":"Private."}`
			case "wrong terminal":
				q.response["metadata"] = object{"request": "other"}
			}
			f.provider(notice)
			if fault == "duplicate" {
				f.provider(notice)
			}
			if fault == "missing terminal" {
				f.wire.CloseNow()
			} else {
				q.response["status"], q.response["output"] = "completed", []object{call}
				// Early rejection can already have closed the connection.
				_ = writeRealtime(f.ctx, f.wire, object{"type": "response.done", "response": q.response})
			}
			if d := <-q.done; d != nil || f.conn != nil || len(f.history) != 1 {
				t.Fatal("invalid notification produced output or retained private context")
			}
			q.cancel()
		})
	}
}

func TestTrainingPrimaryCancelledItemCompletion(t *testing.T) {
	f := newPrimaryScript(t)
	q := f.start("Call tower", false)
	q.cancel()
	f.wsCommand("response.cancel")
	call := primaryCall("final_line", `{"line":"partial`)
	call["status"] = "in_progress"
	f.provider(object{"type": "response.output_item.added", "response_id": q.response["id"], "item": call})
	call["status"] = "incomplete"
	f.provider(object{"type": "conversation.item.done", "item": call})
	f.provider(object{"type": "response.output_item.done", "response_id": q.response["id"], "item": call})
	q.response["status"] = "cancelled"
	f.provider(object{"type": "response.done", "response": q.response})
	if <-q.done != nil {
		t.Fatal("cancelled item published")
	}
	f.line("Why?", "instructor", "For separation.", true)
	if len(f.history) != 3 || f.upgradeCount.Load() != 1 {
		t.Fatal("cancelled output retained or conversation lost")
	}
}

func (q *scriptedPrimaryTurn) output() *generation {
	return &generation{activityOutput: &clientActivityOutput{local: q.reply, role: "instructor"}}
}

func (f *primaryScript) line(input, role, line string, publish bool) (*primaryDecision, *generation) {
	f.t.Helper()
	q := f.start(input, false)
	args, _ := json.Marshal(object{"speaker_role": role, "line": line})
	d := f.finish(q, primaryCall("final_line", string(args)))
	g := q.output()
	g.activityOutput.role = role
	if d == nil || d.result["speaker_role"] != role || d.result["line"] != line ||
		d.accept(&generation{}, line) || !d.accept(g, line) || d.accept(g, line) {
		f.t.Fatal("failed to reserve a single matching output")
	}
	if publish {
		if f.published(d, q.output(), line) || f.published(d, g, "wrong text") || !f.published(d, g, line) || f.published(d, g, line) {
			f.t.Fatal("publication identity or single-use check failed")
		}
		f.assistant(role, line)
	}
	return d, g
}

func TestTrainingPrimaryPublicHistory(t *testing.T) {
	f := newPrimaryScript(t)
	_, first := f.line("request clearance", "tower", "Fly heading 270", true)
	first.retired = true // interrupted after publication, no playback credit
	f.line("why that heading?", "instructor", "It keeps traffic separated", true)
	f.line("heading two seven zero", "tower", "Readback correct", true)
	if !slices.Equal(f.history, []string{
		"user:request clearance", `assistant:{"line":"Fly heading 270","speaker_role":"tower"}`,
		"user:why that heading?", `assistant:{"line":"It keeps traffic separated","speaker_role":"instructor"}`,
		"user:heading two seven zero", `assistant:{"line":"Readback correct","speaker_role":"tower"}`,
	}) {
		t.Fatal(f.history)
	}
	old, g := f.line("try again", "tower", "never-published", false)
	q := f.start("find my note", true)
	args := `{"query":"private-query"}`
	d := f.finish(q, primaryCall("memory_search", args))
	if d == nil || d.result["tool"] != "memory_search" || d.result["arguments"] != args ||
		f.published(old, g, "never-published") {
		t.Fatal("wrong proposal or stale output")
	}
	// Only the independent handler's final announcement returns to Primary.
	output := q.output()
	if !d.accept(output, "Found one note") || !f.published(d, output, "Found one note") {
		t.Fatal("missing announcement")
	}
	f.assistant("instructor", "Found one note")
	f.line("resume radio", "tower", "Go ahead", true)
	if f.upgradeCount.Load() != 1 || len(f.history) != 11 {
		t.Fatal("session reset or private output persisted", f.history)
	}
}

func TestTrainingPrimaryCancellationAndEnd(t *testing.T) {
	f := newPrimaryScript(t)
	q := f.start("explain please", false)
	q.cancel()
	if cancel := f.wsCommand("response.cancel"); cancel["response_id"] != q.response["id"] {
		t.Fatal(cancel)
	}
	q.response["status"] = "cancelled"
	f.provider(object{"type": "response.done", "response": q.response})
	if <-q.done != nil {
		t.Fatal("cancelled request produced a decision")
	}
	d, g := f.line("new question", "instructor", "New answer", false)
	f.lesson.cancel(context.Canceled)
	if f.published(d, g, "New answer") || f.upgradeCount.Load() != 1 {
		t.Fatal("late publication or lost connection on individual cancellation")
	}
	select {
	case m, ok := <-f.commands:
		if ok {
			t.Fatal("unexpected write after End", m)
		}
	case <-f.ctx.Done():
		t.Fatal("exercise did not close the connection")
	}
}

func (f *primaryScript) raceCancel(t *testing.T, code string, foreign bool) {
	t.Helper()
	f.line("request departure", "tower", "Heading 270", true)
	q := f.start("repeat please", false)
	q.cancel()
	cancel := f.wsCommand("response.cancel")
	event, _ := cancel["event_id"].(string)
	if cancel["response_id"] != q.response["id"] {
		t.Fatal(cancel)
	}
	if event == "" {
		t.Error("response.cancel lacks correlation ID")
	}
	if foreign {
		event = "foreign-" + event
	}
	q.response["status"] = "completed"
	q.response["output"] = []object{primaryCall("final_line", `{"speaker_role":"tower","line":"never-published"}`)}
	f.provider(object{"type": "response.done", "response": q.response})
	f.provider(object{"type": "error", "error": object{"event_id": event, "code": code}})
	if <-q.done != nil {
		t.Fatal("cancelled request returned its late result")
	}
}

func TestTrainingPrimarySettledCancel(t *testing.T) {
	f := newPrimaryScript(t)
	f.raceCancel(t, "response_cancel_not_active", false)
	f.line("why that heading?", "instructor", "Traffic separation", true)
	if f.upgradeCount.Load() != 1 || len(f.history) != 5 {
		t.Fatal("late cancellation error disrupted public history", f.history)
	}
}

func TestTrainingPrimaryUnrelatedCancelError(t *testing.T) {
	for _, tc := range []struct {
		code    string
		foreign bool
	}{
		{"response_cancel_not_active", true},
		{"server_error", false},
	} {
		t.Run(tc.code, func(t *testing.T) {
			f := newPrimaryScript(t)
			f.raceCancel(t, tc.code, tc.foreign)
			d, err := f.decide(f.ctx, trainingInput{}, interaction.Definition{}, "next question")
			if err != errPrivateTextTask || d != nil || f.conn != nil {
				t.Fatal("unrelated provider error was suppressed", err)
			}
			f.wire = nil
			f.line("retry question", "instructor", "Try again", true)
			if f.upgradeCount.Load() != 2 {
				t.Fatal("failed connection retained after provider error")
			}
		})
	}
}

func TestTrainingPrimaryLateResult(t *testing.T) {
	f := newPrimaryScript(t)
	q := f.start("end during request", false)
	f.lesson.cancel(context.Canceled)
	if <-q.done != nil {
		t.Fatal("result survived End")
	}
}

func TestTrainingPrimarySilentMemory(t *testing.T) {
	f := newPrimaryScript(t)
	q := f.start("Search my saved notes", true)
	f.provider(object{"type": "response.output_item.added", "response_id": q.response["id"],
		"item": object{"id": "aside", "type": "message", "role": "assistant", "status": "in_progress"}})
	if <-q.done != nil || f.conn != nil || len(f.history) != 1 {
		t.Fatal("preamble reached the conversation or authorized a tool")
	}
	q.cancel()
}

func TestTrainingPrimaryRejectsPrivateOutput(t *testing.T) {
	line := primaryCall("final_line", `{"speaker_role":"tower","line":"radio"}`)
	memory := primaryCall("memory_search", `{"query":"private-query"}`)
	for name, calls := range map[string][]object{
		"combined":            {line, memory},
		"preamble and lookup": {object{"id": "aside", "type": "message", "role": "assistant", "status": "completed", "content": []object{{"type": "output_text", "text": "Checking."}}}, memory},
		"mixed call":          {primaryCall("memory_search", `{"query":"private-query","line":"radio"}`)},
		"unoffered":           {memory},
		"extra fields":        {primaryCall("final_line", `{"speaker_role":"tower","line":"radio","tool":"memory_search"}`)},
		"ambiguous":           {primaryCall("final_line", `{"speaker_role":"tower","line":"radio","line":"other"}`)},
		"wrong role":          {primaryCall("final_line", `{"speaker_role":"ground","line":"radio"}`)},
	} {
		t.Run(name, func(t *testing.T) {
			f := newPrimaryScript(t)
			q := f.start("practice now", name != "unoffered")
			if f.finish(q, calls...) != nil {
				t.Fatal("accepted invalid provider output")
			}
		})
	}
}

func TestTrainingPrimaryConnectionFailure(t *testing.T) {
	f := newPrimaryScript(t)
	old, g := f.line("first request", "tower", "Old output", false)
	q := f.start("second request", false)
	if len(f.history) != 2 {
		t.Fatal("unpublished radio line counted as history")
	}
	f.finish(q, primaryCall("final_line", `{"speaker_role":"instructor","line":"Try again."}`))
	f.line("ready now", "tower", sampleClearance, true)
	q = f.start("repeat please", false)
	if len(f.history) != 5 {
		t.Fatal("lost published radio line")
	}
	f.wire.CloseNow()
	if <-q.done != nil {
		t.Fatal("decision after connection failure")
	}
	f.wire = nil
	f.history = nil
	q = f.start("fresh request", false)
	if !slices.Equal(f.history, []string{"user:fresh request"}) {
		t.Fatal("radio context survived connection loss")
	}
	f.finish(q, primaryCall("final_line", `{"speaker_role":"instructor","line":"Fresh output"}`))
	if f.published(old, g, "Old output") || f.upgradeCount.Load() != 2 {
		t.Fatal("retired connection reused")
	}
}

func TestTrainingPrimarySyncedAnnouncement(t *testing.T) {
	f := newPrimaryScript(t)
	git := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	reg := git.primary(base)
	root := reg.Sources[0].Root
	git.search(root, base, true, gitDocument{"guide.md", strings.Repeat("1", 40), initialGuide})
	prior := primarySearch(t, reg, "red bench", 1)
	f.origin = &voiceAttachment{}
	s := &voiceService{memory: reg, config: serviceConfig{mode: "general"}, peers: map[*voiceAttachment]struct{}{f.origin: {}}}
	s.activities.selection.Start(ReservedTrainingActivity, activityCoreBinding{})
	f.origin.attachment = &attachment{hello: true}
	admit := func(pins memory.Snapshot) *memoryTurn {
		return s.admitMemory(&inputLease{isolatedActivity: true, memoryPins: pins})
	}
	f.turn = admit(prior.lookup.Pins())
	f.turn.scope.references.Store(prior.scope.references.Load())
	f.turn.scope.documents.Store(prior.scope.documents.Load())
	q := f.start("find my note", true)
	d := f.finish(q, primaryCall("memory_search", `{"query":"private-query"}`))
	g := q.output()
	g.memoryContext = f.turn.scope
	if d == nil || !d.accept(g, "Red bench.") || !f.published(d, g, "Red bench.") {
		t.Fatal("missing announcement")
	}
	f.assistant("instructor", "Red bench.")
	unchanged, _ := f.line("repeat that", "instructor", "Red bench.", false)
	if unchanged.history == nil || f.upgradeCount.Load() != 1 {
		t.Fatal("dropped current history")
	}

	memoryWrite(t, filepath.Join(root, "guide.md"), "green clock")
	git.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	git.Tip(root, "main", next, 1)
	git.Clean(root, 1)
	git.Expect(root, 1, "", "remote", "get-url", "--all", "origin").Result.ExitCode = 2
	requestSync(t, reg, "sync", "local_only")
	git.search(root, next, false, gitDocument{"guide.md", strings.Repeat("2", 40), "green clock"})
	current := primarySearch(t, reg, "red bench", 0)
	f.turn = admit(current.lookup.Pins())
	if !unchanged.history.valid() || unchanged.history.reusable(current.lookup.Pins()) {
		t.Fatal("expected valid superseded reference")
	}
	f.wire = nil
	fresh, _ := f.line("fresh turn", "instructor", "New context.", true)
	if fresh.history != nil || f.upgradeCount.Load() != 2 {
		t.Fatal("superseded announcement reused")
	}
}

func TestTrainingPrimaryWithdrawnAnnouncement(t *testing.T) {
	f := newPrimaryScript(t)
	ref := maintenancePin(t)
	lifetime := &memoryScope{}
	f.origin = &voiceAttachment{}
	f.turn = &memoryTurn{pins: memory.Snapshot{ref.Source(): ref}}
	scope := &memoryScope{registry: ref.Source().Registry(), lifetime: lifetime, audience: map[*voiceAttachment]bool{f.origin: true}}
	scope.retainReference(ref)
	q := f.start("find my note", true)
	d := f.finish(q, primaryCall("memory_search", `{"query":"private-query"}`))
	g := q.output()
	g.memoryContext = scope
	if d == nil || !d.accept(g, "Found it.") || !f.published(d, g, "Found it.") {
		t.Fatal("announcement missing")
	}
	f.assistant("instructor", "Found it.")
	next, _ := f.line("repeat that", "instructor", "Found it.", false)
	if next.history == nil || !next.history.valid() || next.history.targets.Load() != nil {
		t.Fatal("wrong history scope")
	}
	lifetime.expired.Store(true)
	if next.history.valid() {
		t.Fatal("stale announcement retained")
	}
	f.wire = nil
	f.line("fresh turn", "instructor", "New context.", true)
	if f.upgradeCount.Load() != 2 {
		t.Fatal("withdrawn history reused")
	}
}
