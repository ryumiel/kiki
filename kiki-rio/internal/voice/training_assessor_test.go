package voice

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

type assessorExchange interface {
	exchangeAssessor(context.Context, *websocket.Conn, trainingInput, string) (string, string, error)
}

func TestTrainingRetiredAssessmentCancelsWorkerAndSkipsQueuedJob(t *testing.T) {
	entered := make(chan struct{}, 1)
	var accepted atomic.Int32
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer c.CloseNow()
		number := accepted.Add(1)
		ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
		defer cancel()
		if number == 2 {
			if _, _, err := c.Read(ctx); err != nil {
				t.Error(err)
				return
			}
			for _, event := range []object{
				{"type": "response.created", "response": object{"id": "successor-response", "metadata": object{"request": "assessment-3"}}},
				{"type": "response.done", "response": object{"id": "successor-response", "status": "completed", "metadata": object{"request": "assessment-3"}, "output": []object{{"type": "function_call", "id": "successor-call", "name": "private_assessment", "arguments": "{\"summary\":\"Successor assessed.\",\"result\":\"correct\"}"}}}},
			} {
				raw, _ := json.Marshal(event)
				if err := c.Write(ctx, websocket.MessageText, raw); err != nil {
					t.Error(err)
					return
				}
			}
			return
		}
		if _, _, err := c.Read(ctx); err == nil {
			entered <- struct{}{}
		}
		if _, _, err := c.Read(ctx); err == nil {
			t.Error("retired queued assessment was sent")
		}
	}))
	defer server.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	p := &trainingProvider{assessmentJobs: make(chan trainingAssessmentJob, 1)}
	p.installAssessor(func(ctx context.Context) (*websocket.Conn, error) {
		c, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http"), nil)
		return c, err
	})
	facts := make(chan providerFact, 2)
	p.startAssessor(ctx, func(f providerFact) bool { facts <- f; return true })
	retired, retire := context.WithCancel(ctx)
	if !p.enqueueAssessment(trainingAssessmentJob{input: trainingInput{Turn: 1, Text: "first"}, ctx: retired}) {
		t.Fatal("first not queued")
	}
	select {
	case <-entered:
	case <-ctx.Done():
		t.Fatal("first assessment not sent")
	}
	if !p.enqueueAssessment(trainingAssessmentJob{input: trainingInput{Turn: 2, Text: "queued"}, ctx: retired}) {
		t.Fatal("second not queued")
	}
	retire()
	if !p.enqueueAssessment(trainingAssessmentJob{input: trainingInput{Turn: 3, Text: "successor"}, ctx: ctx}) {
		t.Fatal("successor not queued")
	}
	select {
	case fact := <-facts:
		if fact.assessment.job.input.Turn != 3 || fact.assessment.result != "correct" || accepted.Load() != 2 {
			t.Fatalf("turn=%d result=%s assessor_connections=%d", fact.assessment.job.input.Turn, fact.assessment.result, accepted.Load())
		}
	case <-ctx.Done():
		t.Fatal("retired work blocked successor")
	}
}

func TestTrainingAssessorAcceptsBookkeepingAcrossAttempts(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer c.CloseNow()
		ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
		defer cancel()
		for _, request := range []string{"request-1", "request-2"} {
			if _, _, err := c.Read(ctx); err != nil {
				return
			}
			for _, event := range []object{
				{"type": "session.created", "session": object{"id": "session-1"}},
				{"type": "session.updated", "session": object{"id": "session-1"}},
				{"type": "rate_limits.updated", "rate_limits": []object{}},
				{"type": "response.created", "response": object{"id": "response-" + request, "metadata": object{"request": request}}},
				{"type": "rate_limits.updated", "rate_limits": []object{}},
				{"type": "conversation.item.done", "item": object{"type": "function_call", "id": "call-" + request, "name": "private_assessment"}},
				{"type": "response.done", "response": object{"id": "response-" + request, "status": "completed", "metadata": object{"request": request}, "output": []object{{"type": "function_call", "id": "call-" + request, "name": "private_assessment", "arguments": `{"summary":"Valid.","result":"correct"}`}}}},
			} {
				raw, _ := json.Marshal(event)
				if c.Write(ctx, websocket.MessageText, raw) != nil {
					return
				}
			}
		}
	}))
	defer server.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	conn, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http"), nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.CloseNow()
	p := &trainingProvider{}
	for i, request := range []string{"request-1", "request-2"} {
		_, result, err := p.exchangeAssessor(ctx, conn, trainingInput{Turn: uint64(i + 1), Text: "current call", Scene: trainingSceneContext{Stage: trainingInitial}}, request)
		if err != nil || result != "correct" {
			t.Fatalf("attempt %d: %q %v", i+1, result, err)
		}
	}
}

func TestTrainingAssessorExchangeJoinsCreatedAndTerminal(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer c.CloseNow()
		ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
		defer cancel()
		_, raw, err := c.Read(ctx)
		if err != nil {
			return
		}
		var request object
		if json.Unmarshal(raw, &request) != nil {
			return
		}
		response := request["response"].(map[string]any)
		if response["conversation"] != "none" {
			t.Error("request was not isolated")
		}
		for _, v := range []object{{"type": "response.created", "response": object{"id": "assessment-1", "metadata": object{"request": "request-1"}}}, {"type": "response.done", "response": object{"id": "assessment-1", "status": "completed", "metadata": object{"request": "request-1"}, "output": []object{{"type": "function_call", "id": "call-1", "name": "private_assessment", "arguments": `{"summary":"Runway omitted.","result":"needs_practice"}`}}}}} {
			b, _ := json.Marshal(v)
			if c.Write(ctx, websocket.MessageText, b) != nil {
				return
			}
		}
	}))
	defer server.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	conn, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http"), nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.CloseNow()
	api, ok := any(&trainingProvider{}).(assessorExchange)
	if !ok {
		t.Fatal("assessor exchange missing")
	}
	summary, result, err := api.exchangeAssessor(ctx, conn, trainingInput{Turn: 1, Text: "current call", Scene: trainingSceneContext{Stage: trainingInitial}}, "request-1")
	if err != nil || summary != "Runway omitted." || result != "needs_practice" {
		t.Fatalf("%q %q %v", summary, result, err)
	}
}

type assessorCodec interface {
	assessorRequest(trainingInput, string) ([]byte, error)
	assessorTerminal([]byte, string, string, string) (string, string, error)
}

type assessmentRecorder interface {
	recordAssessment(trainingTurnID, string, string) bool
}
type assessmentReview interface{ instructorReviewContext() object }

func TestTrainingClearanceReplayDoesNotCreateAttempt(t *testing.T) {
	d := trainingDirection{Action: trainingClearance, Speaker: trainingTower}
	if !trainingDirectionIsAttempt(trainingSceneContext{Stage: trainingInitial}, d) {
		t.Fatal("initial call lost attempt")
	}
	for _, scene := range []trainingSceneContext{{Stage: trainingInitial, Pending: trainingClearance}, {Stage: trainingReadback}, {Stage: trainingReadback, Pending: trainingClearance}} {
		if trainingDirectionIsAttempt(scene, d) {
			t.Fatalf("replay became attempt: %+v", scene)
		}
	}
}

func TestTrainingConversationAssessmentIsNotGraded(t *testing.T) {
	scene := newTrainingScene()
	scene.pending = ""
	id := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: 1}
	if scene.begin(id, "current call", true) != nil {
		t.Fatal("scene setup")
	}
	p := &trainingProvider{scene: scene}
	if !p.recordAssessment(id, "conversation", "conversation") || scene.attempt.State == trainingAssessed {
		t.Fatal("conversation graded as a radio attempt")
	}
}

func TestTrainingLateAssessmentDoesNotReplaceNewerAttempt(t *testing.T) {
	epoch := &deliveryEpoch{}
	peer := &voiceAttachment{epoch: epoch}
	scene := newTrainingScene()
	scene.pending = ""
	old := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: 1}
	newer := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: 2}
	if scene.begin(old, "old attempt", true) != nil || scene.begin(newer, "new attempt", true) != nil {
		t.Fatal("scene setup")
	}
	provider := &trainingProvider{scene: scene}
	op := &voiceOperation{provider: provider}
	service := &voiceService{operation: op, current: peer}
	input := trainingInput{Operation: op, Peer: peer, Epoch: epoch, Turn: old.Turn, Item: "old-item", Text: "old attempt"}
	service.onProvider(providerFact{kind: factTrainingAssessment, assessment: &trainingAssessmentResult{job: trainingAssessmentJob{input: input, id: old}, summary: "old result", result: "correct"}})
	if scene.attempt.ID != newer || scene.attempt.State != trainingPending || provider.latestAssessment != nil {
		t.Fatal("late assessment replaced the latest attempt")
	}
	if !provider.recordAssessment(newer, "new result", "needs_practice") {
		t.Fatal("new assessment rejected")
	}
	service.onProvider(providerFact{kind: factTrainingAssessment, assessment: &trainingAssessmentResult{job: trainingAssessmentJob{input: input, id: old}, summary: "old result", result: "correct"}})
	if provider.latestAssessment == nil || provider.latestAssessment.Summary != "new result" {
		t.Fatal("late assessment replaced latest result")
	}
}

type advisoryProvider interface {
	trainingAdvisories(string, trainingStage) ([]trainingAdvisory, bool)
}

func TestTrainingAdvisoriesAreBoundedCurrentTurnObservations(t *testing.T) {
	p, ok := any(&trainingProvider{}).(advisoryProvider)
	if !ok {
		t.Fatal("training advisory evidence is missing")
	}
	find := func(items []trainingAdvisory, name string) bool {
		for _, v := range items {
			if v.Item == name {
				return v.Matched
			}
		}
		t.Fatalf("missing %s", name)
		return false
	}
	initial, courtesy := p.trainingAdvisories("Good morning, Navy Fallon Tower, Gunfighter 11, holding short of Runway 31L, ready for departure.", trainingInitial)
	if len(initial) != 4 || !courtesy || !find(initial, "Recipient") || !find(initial, "Callsign") || !find(initial, "Position/runway") || !find(initial, "Readiness") {
		t.Fatalf("initial: %+v %v", initial, courtesy)
	}
	readback, _ := p.trainingAdvisories("Gunfighter 11, Runway 31L, cleared for takeoff, heading 040, Departure 360.2.", trainingReadback)
	if len(readback) != 5 || !find(readback, "Callsign") || !find(readback, "Runway") || !find(readback, "Takeoff") || !find(readback, "Heading") || !find(readback, "Frequency") {
		t.Fatalf("readback: %+v", readback)
	}
	negated, _ := p.trainingAdvisories("Navy Fallon Tower, Gunfighter 11, holding short runway 31L, not ready for departure.", trainingInitial)
	if find(negated, "Readiness") {
		t.Fatalf("negation marked ready: %+v", negated)
	}
	corrected, _ := p.trainingAdvisories("Gunfighter 11, Runway 31L, cleared for takeoff, heading 050 correction heading 040, Departure 360.2.", trainingReadback)
	if !find(corrected, "Heading") {
		t.Fatalf("explicit correction not reflected: %+v", corrected)
	}
	extra, _ := p.trainingAdvisories("Gunfighter 11, Runway 31L, cleared for takeoff, heading 040 1, Departure 360.2 3.", trainingReadback)
	if find(extra, "Heading") || find(extra, "Frequency") {
		t.Fatalf("extra digits ignored: %+v", extra)
	}
}

func TestTrainingRoleRequestsIncludeCurrentReferenceAndSceneProtocol(t *testing.T) {
	p := &trainingProvider{}
	input := trainingInput{Turn: 1, Item: "item", Text: trainingLessonInitial, Scene: trainingSceneContext{Stage: trainingInitial}}
	contextFrom := func(raw []byte) map[string]any {
		var envelope object
		if json.Unmarshal(raw, &envelope) != nil {
			t.Fatal("bad envelope")
		}
		response := envelope["response"].(map[string]any)
		text := response["input"].([]any)[0].(map[string]any)["content"].([]any)[0].(map[string]any)["text"].(string)
		var context map[string]any
		if json.Unmarshal([]byte(text), &context) != nil {
			t.Fatal("bad role context")
		}
		return context
	}
	director, err := p.directorRequest(input, "director-1")
	if err != nil {
		t.Fatal(err)
	}
	d := contextFrom(director)
	protocol, ok := d["sceneProtocol"].(map[string]any)
	if !ok || protocol["currentTransmission"] != "initial_call" {
		t.Fatalf("missing scene protocol: %v", d)
	}
	reference, ok := d["reference"].(map[string]any)
	if !ok || reference["advisory"] != true || len(reference["checks"].([]any)) != 4 {
		t.Fatalf("missing director advisory: %v", d)
	}
	assessor, err := p.assessorRequest(input, "assessment-1")
	if err != nil {
		t.Fatal(err)
	}
	a := contextFrom(assessor)
	reference, ok = a["reference"].(map[string]any)
	if !ok || len(reference["checks"].([]any)) != 4 {
		t.Fatalf("missing assessor advisory: %v", a)
	}
}

func TestTrainingDirectorDropsRedundantHistoryBeforeCurrentText(t *testing.T) {
	p := &trainingProvider{}
	input := trainingInput{Turn: 1, Item: "item", Text: trainingLessonInitial, Scene: trainingSceneContext{Stage: trainingInitial, Recent: []string{strings.Repeat("old", 6000)}}}
	raw, err := p.directorRequest(input, "director-1")
	if err != nil {
		t.Fatal("current turn was lost to oversized history")
	}
	var envelope object
	if json.Unmarshal(raw, &envelope) != nil {
		t.Fatal("bad envelope")
	}
	response := envelope["response"].(map[string]any)
	text := response["input"].([]any)[0].(map[string]any)["content"].([]any)[0].(map[string]any)["text"].(string)
	var context map[string]any
	if json.Unmarshal([]byte(text), &context) != nil {
		t.Fatal("bad context")
	}
	scene := context["scene"].(map[string]any)
	if scene["historyOmitted"] != "context_capacity" || scene["recentConversation"] != nil || context["finalTranscript"].(map[string]any)["text"] != trainingLessonInitial {
		t.Fatal("history not safely omitted")
	}
}

func TestInstructorContextDropsOldEvidenceBeforeCurrentText(t *testing.T) {
	context := object{"finalTranscript": "current request", "scene": object{"stage": "readback", "latestAttempt": object{"status": "assessed", "stage": "readback", "transcript": strings.Repeat("old", 6000), "summary": "old feedback", "reference": object{"checks": []string{"old"}}}}}
	raw, err := marshalTrainingContext(context)
	if err != nil {
		t.Fatal("current request lost to old evidence")
	}
	var got map[string]any
	if json.Unmarshal(raw, &got) != nil {
		t.Fatal("invalid context")
	}
	latest := got["scene"].(map[string]any)["latestAttempt"].(map[string]any)
	if got["finalTranscript"] != "current request" || latest["status"] != "unavailable" || latest["evidenceOmitted"] != "context_capacity" || latest["transcript"] != nil {
		t.Fatal(got)
	}
}

func TestTrainingAssessmentOnlyUpdatesMatchingAttempt(t *testing.T) {
	scene := newTrainingScene()
	scene.pending = ""
	id := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: 1}
	if err := scene.begin(id, "radio call", true); err != nil {
		t.Fatal(err)
	}
	p := &trainingProvider{scene: scene}
	recorder, ok := any(p).(assessmentRecorder)
	if !ok {
		t.Fatal("assessment owner association is missing")
	}
	stale := id
	stale.Turn++
	if recorder.recordAssessment(stale, "unrelated", "correct") {
		t.Fatal("wrong turn accepted")
	}
	if scene.context().Attempt.State != trainingPending {
		t.Fatal("wrong turn changed attempt")
	}
	if !recorder.recordAssessment(id, "Runway omitted.", "needs_practice") {
		t.Fatal("current assessment rejected")
	}
	if scene.context().Attempt.State != trainingAssessed {
		t.Fatal("current attempt not assessed")
	}
	if recorder.recordAssessment(id, "late replacement", "correct") {
		t.Fatal("duplicate assessment accepted")
	}
	review, ok := any(p).(assessmentReview)
	if !ok {
		t.Fatal("assessment review projection is missing")
	}
	encoded, err := json.Marshal(review.instructorReviewContext())
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(encoded), "Runway omitted.") || !strings.Contains(string(encoded), "needs_practice") || strings.Contains(string(encoded), "peer") || strings.Contains(string(encoded), "\"ID\"") {
		t.Fatalf("unexpected review context: %s", encoded)
	}
	if !scene.advanceEpoch("op", "peer", 2) {
		t.Fatal("epoch did not advance")
	}
	next := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 2, Turn: 2}
	if err := scene.begin(next, "new attempt", true); err != nil {
		t.Fatal(err)
	}
	if recorder.recordAssessment(id, "stale", "correct") {
		t.Fatal("retired epoch accepted")
	}
	encoded, err = json.Marshal(review.instructorReviewContext())
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(encoded), "Runway omitted.") || !strings.Contains(string(encoded), "pending") || !strings.Contains(string(encoded), "new attempt") {
		t.Fatalf("stale review: %s", encoded)
	}
}

func TestTrainingAssessorWorkerReturnsPrivateAssociatedResult(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer c.CloseNow()
		ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
		defer cancel()
		_, raw, err := c.Read(ctx)
		if err != nil {
			return
		}
		var request object
		if json.Unmarshal(raw, &request) != nil {
			return
		}
		response := request["response"].(map[string]any)
		id := response["metadata"].(map[string]any)["request"]
		for _, v := range []object{{"type": "response.created", "response": object{"id": "assessment-1", "metadata": object{"request": id}}}, {"type": "response.done", "response": object{"id": "assessment-1", "status": "completed", "metadata": object{"request": id}, "output": []object{{"type": "function_call", "id": "call-1", "name": "private_assessment", "arguments": `{"summary":"Runway omitted.","result":"needs_practice"}`}}}}} {
			b, _ := json.Marshal(v)
			if c.Write(ctx, websocket.MessageText, b) != nil {
				return
			}
		}
		c.Read(ctx)
	}))
	defer server.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	scene := newTrainingScene()
	scene.pending = ""
	id := trainingTurnID{Operation: "op", Peer: "peer", Epoch: 1, Turn: 1}
	if err := scene.begin(id, "radio call", true); err != nil {
		t.Fatal(err)
	}
	p := &trainingProvider{scene: scene, assessmentJobs: make(chan trainingAssessmentJob, 1)}
	p.installAssessor(func(ctx context.Context) (*websocket.Conn, error) {
		c, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(server.URL, "http"), nil)
		return c, err
	})
	facts := make(chan providerFact, 1)
	p.startAssessor(ctx, func(f providerFact) bool { facts <- f; return true })
	input := trainingInput{Turn: 1, Text: "radio call", Scene: scene.context()}
	if !p.enqueueAssessment(trainingAssessmentJob{input: input, id: id}) {
		t.Fatal("assessment not queued")
	}
	select {
	case fact := <-facts:
		if fact.kind != factTrainingAssessment || fact.assessment == nil || fact.assessment.job.id != id || fact.assessment.result != "needs_practice" {
			t.Fatal(fact)
		}
		if !p.recordAssessment(id, fact.assessment.summary, fact.assessment.result) {
			t.Fatal("current assessment rejected")
		}
	case <-ctx.Done():
		t.Fatal("private assessment did not arrive")
	}
}

func TestTrainingAssessorCodecIsPrivateAndRejectsMismatchedResults(t *testing.T) {
	codec, ok := any(&trainingProvider{}).(assessorCodec)
	if !ok {
		t.Fatal("assessor codec is missing")
	}
	input := trainingInput{Turn: 9, Item: "private-item", Text: "current radio call", Scene: trainingSceneContext{Stage: trainingInitial, Attempt: &trainingAttempt{ID: trainingTurnID{Operation: "private-operation", Peer: "private-peer", Epoch: 44, Turn: 9}, Transcript: "older attempt"}}}
	raw, err := codec.assessorRequest(input, "request-9")
	if err != nil {
		t.Fatal(err)
	}
	for _, value := range []string{"private-item", "private-operation", "private-peer", "older attempt"} {
		if strings.Contains(string(raw), value) {
			t.Fatalf("private identity or older attempt leaked: %s", raw)
		}
	}
	var request object
	if json.Unmarshal(raw, &request) != nil {
		t.Fatal("invalid request")
	}
	response := request["response"].(map[string]any)
	if response["conversation"] != "none" || response["tool_choice"].(map[string]any)["name"] != "private_assessment" {
		t.Fatal(request)
	}
	terminal := object{"type": "response.done", "response": object{"id": "response-9", "status": "completed", "metadata": object{"request": "request-9"}, "output": []object{{"type": "function_call", "id": "call-9", "name": "private_assessment", "arguments": `{"summary":"Runway was omitted.","result":"needs_practice"}`}}}}
	encode := func(v object) []byte {
		b, e := json.Marshal(v)
		if e != nil {
			t.Fatal(e)
		}
		return b
	}
	summary, verdict, err := codec.assessorTerminal(encode(terminal), "request-9", "response-9", "call-9")
	if err != nil || verdict != "needs_practice" || summary != "Runway was omitted." {
		t.Fatalf("got %q %q: %v", summary, verdict, err)
	}
	if _, _, err := codec.assessorTerminal(encode(terminal), "request-9", "response-9", "other-call"); err == nil {
		t.Fatal("terminal did not match the completed assessment item")
	}
	for _, tc := range []struct{ name, request, response, args string }{
		{"wrong request", "old", "response-9", `{"summary":"x","result":"correct"}`},
		{"wrong response", "request-9", "old", `{"summary":"x","result":"correct"}`},
		{"unknown verdict", "request-9", "response-9", `{"summary":"x","result":"maybe"}`},
		{"duplicate key", "request-9", "response-9", `{"summary":"x","result":"correct","result":"unclear"}`},
		{"extra field", "request-9", "response-9", `{"summary":"x","result":"correct","extra":true}`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			terminal["response"].(object)["output"].([]object)[0]["arguments"] = tc.args
			if _, _, err := codec.assessorTerminal(encode(terminal), tc.request, tc.response, "call-9"); err == nil {
				t.Fatal("invalid assessment accepted")
			}
		})
	}
}
func TestCurrentAssessmentWithRetiredBufferedSlot(t *testing.T) {
	for _, buffered := range []bool{false, true} {
		name := "worker_already_removed_retired_job"
		if buffered {
			name = "worker_has_not_yet_removed_retired_job"
		}
		t.Run(name, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			retired, retire := context.WithCancel(ctx)
			s := new(voiceService)
			provider := &trainingProvider{assessmentJobs: make(chan trainingAssessmentJob, 1)}
			op := &voiceOperation{ctx: ctx, state: conversation{id: "training"}}
			peer := &voiceAttachment{epoch: &deliveryEpoch{}, epochID: 2}
			fresh := trainingInput{Operation: op, Peer: peer, Epoch: peer.epoch, Turn: 3, Text: "fresh"}
			provider.assessmentJobs <- trainingAssessmentJob{input: trainingInput{Turn: 2, Text: "retired"}, ctx: retired}
			retire()
			if !buffered {
				<-provider.assessmentJobs
			}
			s.startTrainingAssessment(op, provider, fresh)
			if unavailable := op.assessmentPending; unavailable != nil {
				t.Errorf("fresh turn=%d prematurely marked %s", unavailable.job.input.Turn, unavailable.result)
			}
			select {
			case queued := <-provider.assessmentJobs:
				if queued.input.Turn != 3 {
					t.Errorf("buffer still holds retired turn=%d", queued.input.Turn)
				}
			default:
				t.Error("current assessment was not queued")
			}
		})
	}
}
