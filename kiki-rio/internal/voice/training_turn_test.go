package voice

import (
	"context"
	"os"
	"strconv"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/training"
)

type trainingFixture struct {
	*voiceService
	router   trainingRouter
	registry *calls.Registry
	assessed []training.Attempt
	remote   string
	pins     memory.Snapshot
	receipts []string
}

func newTrainingFixture(t *testing.T) *trainingFixture {
	t.Helper()
	r, remote := changeFixture(t)
	return trainingWithMemory(t, r, remote)
}

func trainingWithPin(t *testing.T) *trainingFixture {
	t.Helper()
	ref := maintenancePin(t)
	f := trainingWithMemory(t, ref.Source().Registry(), "")
	f.pins = memory.Snapshot{ref.Source(): ref}
	t.Cleanup(func() {
		f.workers.Wait()
		if len(f.events) != 0 || f.operation == nil || len(f.receipts) != 0 {
			t.Error("unexpected training dispatch")
		}
	})
	return f
}

func trainingWithMemory(t *testing.T, r *memory.Registry, remote string) *trainingFixture {
	t.Helper()
	r.Limits.Millis = 60000
	op := &voiceOperation{state: conversation{id: "job"}, ctx: t.Context(), cancel: func() {}, writes: make(chan providerAction, 2)}
	p := &voiceAttachment{attachment: &attachment{session: &op.state}, epoch: &deliveryEpoch{}}
	s := &voiceService{operation: op, current: p, memory: r, events: make(chan any, 2)}
	s.shared.Open()
	s.config.mode = "general"
	t.Cleanup(s.workers.Wait)
	j := new(training.Job)
	id, _ := j.Start(training.Scope{Conversation: 1, Generation: 1}, training.Snapshot{Revision: "one", Clearance: "approved", Completion: "done"})
	j.SelectVoice("speaker", 1)
	response, ok := j.Input(training.Request{Lesson: id, Turn: 1, ID: 1}, "begin")
	d := training.Decision{Action: training.Brief, Line: "briefing"}
	p1 := training.Playback{Response: response, Reservation: 1, Operation: 1, Epoch: 1, Output: 1}
	now := time.Now()
	if !ok || !j.AdmitFinal(p1, training.DirectorResult{Response: response, Decision: d, Success: true}, now) ||
		j.Apply(p1, training.Terminal, d, now) != training.Waiting || j.Apply(p1, training.FullPlayback, training.Decision{}, now) != training.Heard {
		t.Fatal("briefing")
	}
	f := &trainingFixture{voiceService: s, router: trainingRouter{job: j, lesson: id, last: 1}, registry: calls.NewRegistry("job", 100), remote: remote}
	p.send = func(m object) error { f.receipts = append(f.receipts, m["text"].(string)); return nil }
	return f
}

func (f *trainingFixture) begin(t *testing.T, final string) *trainingTurn {
	t.Helper()
	f.activities.selection.ID = LegacyTrainingActivity
	n := f.router.last + 1
	g := &generation{token: n, origin: f.current, epoch: f.current.epoch, response: "model", stop: func() {}}
	f.generation = g
	f.startRequest(g)
	g.memory = f.admitMemory(&inputLease{utterance: int(n), memoryPins: f.pins})
	if g.memory == nil || !g.memory.scope.valid() {
		t.Fatal("memory admission")
	}
	turn := f.beginTrainingTurn(&f.router, final)
	if turn == nil || f.beginTrainingTurn(&f.router, final) != nil || !strings.Contains(turn.definition.Instructions, separateTraining) {
		t.Fatal("input admission")
	}
	return turn
}

func (f *trainingFixture) resolve(t *testing.T, turn *trainingTurn, split trainingSplit) bool {
	t.Helper()
	if c := split.call; c != nil {
		c.ItemID, c.CallID = "item", "call"
		if !f.registry.Register(f.generation.token, "model", c, false) {
			t.Fatal("call registration")
		}
	}
	assess := func(a training.Attempt) {
		f.assessed = append(f.assessed, a)
		if !f.router.job.Assess(a.Response, "accepted") {
			t.Fatal("assessment")
		}
	}
	ask := f.resolveTraining(turn, split, assess)
	if f.resolveTraining(turn, split, assess) {
		t.Fatal("duplicate question")
	}
	return ask
}

func (f *trainingFixture) result(t *testing.T) object {
	t.Helper()
	select {
	case event := <-f.events:
		e := event.(memoryCompletion)
		f.finishMemory(e)
		f.finishMemory(e)
		if f.operation == nil {
			// A correction can revoke the provider's own citation. Keep the
			// job and lesson, but start the next lookup on a fresh provider.
			if len(f.receipts) != 1 || f.receipts[0] != "Memory change: "+memory.Committed {
				t.Fatal(f.receipts)
			}
			f.receipts = nil
			f.operation = &voiceOperation{state: conversation{id: "job"}, ctx: t.Context(), cancel: func() {}, writes: make(chan providerAction, 2)}
			f.registry = calls.NewRegistry("job", 100)
			return e.result
		}
		if len(f.operation.writes) != 1 {
			t.Fatal("expected one continuation")
		}
		a := <-f.operation.writes
		if a.rioResult == nil || a.rioResult.callID != "call" {
			t.Fatal("uncorrelated result")
		}
		return e.result
	case <-time.After(30 * time.Second):
		t.Fatal("missing Memory result")
	}
	return nil
}

func (f *trainingFixture) checkLesson(t *testing.T, want int) {
	t.Helper()
	a, exists := f.router.job.Review(f.router.lesson)
	if len(f.assessed) != want || exists != (want == 1) {
		t.Fatal(f.assessed, a)
	}
	if exists && (a.Stage != training.InitialCall || a.Attempt != 1 || a.Answer != "X" || a.Assessment != "accepted" || f.assessed[0].Response != a.Response) {
		t.Fatal(a)
	}
}

func TestTrainingMemory(t *testing.T) {
	t.Parallel()
	const request = "단위가 빠졌어. 피드백으로 기록하고 동기화해 줘."
	for _, tc := range []struct {
		name, final, answer, request string
		ask, fail                    bool
	}{
		{"answer", "My answer is X.", "X", "", false, false},
		{"record", request, "", request, false, false},
		{"mixed", "My answer is X. " + request, "X", request, false, false},
		{"failed", "My answer is X. " + request, "X", request, false, true},
		{"ambiguous", "Record that answer", "", "", true, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := trainingWithPin(t)
			ref := memory.PrimaryReference(f.pins)
			var requests atomic.Int32
			// Exercise dispatch, retry and lesson progression. RecordAndSyncPrimary
			// checks the actual stored feedback and remote history.
			f.config.memoryRequest = func(job *memory.Job, ctx context.Context, name, raw string) object {
				n := requests.Add(1)
				if ctx.Err() != nil || tc.request == "" || name != "memory_change" || raw != recordFeedback ||
					f.generation.memory.scope == nil || f.generation.memory.scope.activity != LegacyTrainingActivity ||
					job.Source() != ref.Source() || job.Base() != ref.Revision() || job.Repository() != ref.Repository() ||
					job.Generation() != ref.Generation() || job.ID() != memory.Digest("explicit-memory", "job", strconv.Itoa(1+int(n))) {
					t.Errorf("unexpected training dispatch %d %s %s", n, name, raw)
				}
				if tc.fail && n == 1 {
					return object{"status": "checkout_blocked", "sync_status": "skipped"}
				}
				return object{"status": memory.Committed, "sync_status": "pushed"}
			}
			turn := f.begin(t, tc.final)
			split := trainingSplit{answer: tc.answer, request: tc.request, clarify: tc.ask}
			want := 0
			if tc.answer != "" {
				want = 1
			}
			if tc.request != "" {
				split.call = &calls.Call{Name: "memory_change", Arguments: recordFeedback}
			}
			if f.resolve(t, turn, split) != tc.ask {
				t.Fatal("clarification")
			}
			f.checkLesson(t, want)

			if tc.request != "" {
				result := f.result(t)
				if tc.fail {
					if result["status"] != "checkout_blocked" || result["sync_status"] != "skipped" || requests.Load() != 1 {
						t.Fatal(result)
					}

					retry := f.begin(t, request)
					if f.resolve(t, retry, trainingSplit{request: request, call: &calls.Call{Name: "memory_change", Arguments: recordFeedback}}) {
						t.Fatal("retry")
					}
					result = f.result(t)
				}
				if result["status"] != memory.Committed || result["sync_status"] != "pushed" {
					t.Fatal(result)
				}

				expected := int32(1)
				if tc.fail {
					expected++
				}
				if requests.Load() != expected {
					t.Fatal("unexpected save count", requests.Load())
				}
			} else if f.generation.memory.calls != 0 || requests.Load() != 0 {
				t.Fatal("unexpected Memory call")
			}
			f.checkLesson(t, want)
			j := f.router.job
			if want == 1 {
				a := f.assessed[0]
				p := training.Playback{Response: a.Response, Reservation: 2, Operation: 1, Epoch: 1, Output: 2}
				d := training.Decision{Action: training.Clear, Line: "approved"}
				now := time.Now()
				if !j.AdmitFinal(p, training.DirectorResult{Response: a.Response, Decision: d, Success: true}, now) {
					t.Fatal("clearance")
				}
				announcement := p
				announcement.Output++
				if j.Apply(announcement, training.FullPlayback, training.Decision{}, now) != training.Ignored || j.Apply(p, training.Terminal, d, now) != training.Waiting || j.Apply(p, training.FullPlayback, training.Decision{}, now) != training.Heard {
					t.Fatal("playback credit")
				}
			}
			next, ok := j.Input(training.Request{Lesson: f.router.lesson, Turn: 10, ID: 10}, "next")
			if !ok || next.Attempt != uint64(want+1) || (want == 0 && next.Stage != training.InitialCall) || (want == 1 && next.Stage != training.Readback) {
				t.Fatal(next)
			}
		})
	}
}

func TestTrainingMemoryName(t *testing.T) {
	p := stationFiles(t, "personal", "red bench")
	p.Kind, p.Permission = "primary", "read_write"
	gitDirectory(t, p)
	root := p.Root
	g := newGitRequests(t)
	base, added, corrected, removed := strings.Repeat("8", 40), strings.Repeat("1", 40), strings.Repeat("2", 40), strings.Repeat("3", 40)
	g.Bind(root, "main")
	g.Tip(root, "main", base, 1)
	r, err := loadMemory(g.context(), memoryConfig(t, p))
	if err != nil {
		t.Fatal(err)
	}
	f := trainingWithMemory(t, r, "")
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	general := f.admitMemory(&inputLease{utterance: 1})
	path := "memories/" + memory.Digest("explicit-memory", "job", "1") + ".md"
	guide := gitDocument{"guide.md", strings.Repeat("a", 40), initialGuide}
	name := gitDocument{path, strings.Repeat("b", 40), "호칭은 민수\n"}
	updated := gitDocument{path, strings.Repeat("c", 40), "호칭은 민재\n"}
	g.publication(general.change, memory.Edit{Action: "add", Text: "호칭은 민수"}, gitDocument{}, name, added, "")
	if out := saveMemory(t.Context(), general.change, `{"action":"add","original":"","text":"호칭은 민수"}`); out["status"] != memory.Committed {
		t.Fatal(out)
	}
	g.Check()
	oid := added
	run := func(request, tool, args string) object {
		t.Helper()
		g.Expect(root, 1, "commit\n", "cat-file", "-t", oid)
		turn := f.begin(t, request)
		j := f.generation.memory.change
		if j == nil || j.Base() != oid {
			t.Fatal("wrong admitted pin")
		}
		if tool == "memory_change" {
			e, ok := parseMemoryEdit(args)
			if !ok {
				t.Fatal(args)
			}
			if e.Action == "correct" {
				g.enumerate(root, added, true, guide, name)
				g.publication(j, e, name, updated, corrected, guide.entry()+updated.entry())
			} else {
				g.enumerate(root, corrected, true, guide, updated)
				g.publication(j, e, updated, gitDocument{path: path}, removed, guide.entry())
			}
		}
		if f.resolve(t, turn, trainingSplit{request: request, call: &calls.Call{Name: tool, Arguments: args}}) {
			t.Fatal(request)
		}
		out := f.result(t)
		g.Check() // Any implicit sync would issue an unlisted request.
		return out
	}
	lookup := func(word string, want int, docs ...gitDocument) {
		// The training fixture consumes the continuation before the provider writer.
		g.enumerate(root, oid, false, docs...)
		t.Helper()
		out := run("호칭 찾아 줘 "+word, "memory_search", `{"query":"`+word+`","intent":"lookup"}`)
		if len(f.generation.memory.lookup.Hits()) != want {
			t.Fatal(out)
		}
	}
	lookup("민수", 1, guide, name)
	if out := run("호칭은 민수 대신 민재로 수정해", "memory_change", `{"action":"correct","original":"민수","text":"민재"}`); out["status"] != memory.Committed {
		t.Fatal(out)
	}
	oid = corrected
	lookup("민재", 1, guide, updated)
	if out := run("호칭은 민재라는 기록을 잊어 줘", "memory_change", `{"action":"forget","original":"호칭은 민재","text":""}`); out["status"] != memory.Committed {
		t.Fatal(out)
	}
	oid = removed
	lookup("민재", 0, guide)
	f.checkLesson(t, 0)
}

func TestTrainingMemoryBoundaries(t *testing.T) {
	f := trainingWithPin(t)
	for _, tc := range []struct {
		name, final, quote string
		cancel, exhaust    bool
	}{
		{"assessment alone", "X", "", false, false},
		{"invented instruction", "X", "record feedback", false, false},
		{"overlapping answer", "record X", "record X", false, false},
		{"cancelled", "X record feedback", "record feedback", true, false},
		{"limit", "X record feedback", "record feedback", false, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			turn := f.begin(t, tc.final)
			g := f.generation
			g.retired = tc.cancel
			if tc.exhaust {
				g.memory.lookup.FixtureExhaust()
			}
			ask := f.resolve(t, turn, trainingSplit{answer: "X", request: tc.quote, call: &calls.Call{Name: "memory_change", Arguments: recordFeedback}})
			if ask == tc.cancel || g.memory.calls != 0 {
				t.Fatal(ask, g.memory.calls)
			}
			f.checkLesson(t, 0)
		})
	}
}

func TestTrainingMemoryReadOnly(t *testing.T) {
	f := trainingWithPin(t)
	primary := f.memory.Sources[0]
	primary.Permission = "read_only"
	const request = "Record the missing units."
	for _, answer := range []string{"", "X"} {
		turn := f.begin(t, answer+" "+request)
		if _, offered := turn.definition.LocalProposals["memory_change"]; offered || !strings.Contains(turn.definition.Instructions, memoryUnavailable) {
			t.Fatal("missing unavailable notice or writable grant")
		}
		if f.resolve(t, turn, trainingSplit{answer: answer, request: request}) || f.generation.memory.calls != 0 {
			t.Errorf("clear request with answer %q prompted or dispatched a tool", answer)
		}
		if answer == "" {
			f.checkLesson(t, 0)
		} else {
			f.checkLesson(t, 1)
		}
	}
	if entries, err := os.ReadDir(primary.Root); err != nil || len(entries) != 1 || entries[0].Name() != ".git" {
		t.Fatal("read-only repository changed")
	}
}

func TestTrainingMemoryTransferFailure(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	f := trainingWithMemory(t, g.primary(base), "")
	root := f.memory.Sources[0].Root
	g.Expect(root, 1, "commit\n", "cat-file", "-t", base)
	const request = "단위가 빠졌어. 기록하고 동기화해 줘."
	turn := f.begin(t, request+" X")
	g.unitReport(f.generation.memory.change, next, true)
	g.Tip(root, "main", next, 2)
	g.Clean(root, 1)
	g.Expect(root, 1, "", "remote", "get-url", "--all", "origin").Result.ExitCode = 2
	if f.resolve(t, turn, trainingSplit{answer: "X", request: request, call: &calls.Call{Name: "memory_change", Arguments: recordFeedback}}) {
		t.Fatal("unexpected question")
	}
	out := f.result(t)
	if out["status"] != memory.Committed || out["sync_status"] != "origin_unavailable" || f.memory.Sources[0].Baseline() != next {
		t.Fatal(out)
	}
	f.checkLesson(t, 1)
}
