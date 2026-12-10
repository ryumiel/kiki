package voice

import (
	"bufio"
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

func assertTrainingFields(t *testing.T, m object, required []string, optional ...string) {
	t.Helper()
	allowed := make(map[string]bool, len(required)+len(optional))
	for _, k := range required {
		allowed[k] = true
		if _, ok := m[k]; !ok {
			t.Fatalf("missing %s in %v", k, m)
		}
	}
	for _, k := range optional {
		allowed[k] = true
	}
	for k := range m {
		if !allowed[k] {
			t.Fatalf("disallowed field %q in %v", k, m)
		}
	}
}
func expectTrainingStatus(p peer, op any, input, output bool) {
	p.t.Helper()
	m := p.read("status")
	assertTrainingFields(p.t, m, []string{"type", "provider", "core", "operation_id", "input_active", "output_active", "reason", "mode"}, "next_utterance_id")
	if m["mode"] != "training" || m["core"] != "not_applicable" || m["operation_id"] != op || m["input_active"] != input || m["output_active"] != output {
		p.t.Fatal(m)
	}
}

func TestTrainingProductionComposerSyntheticJourney(t *testing.T) {
	testTrainingProductionJourney(t, false, false, false)
}
func TestTrainingProductionComposerStalledAssessorDoesNotGate(t *testing.T) {
	testTrainingProductionJourney(t, true, false, false)
}
func TestTrainingProductionComposerReopensRetiredAssessorWithoutGatingTower(t *testing.T) {
	testTrainingProductionJourney(t, false, true, false)
}
func TestTrainingProductionComposerAdmitsTrustedFallonCue(t *testing.T) {
	testTrainingProductionJourney(t, false, false, true)
}
func testTrainingProductionJourney(t *testing.T, holdAssessor, reconnectAssessor, cueProof bool) {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	var reads, mints, items atomic.Int32
	var checkedParallel atomic.Bool
	cues := make(chan roleCue)
	texts := make(chan string, 8)
	assessments := make(chan string, 16)
	assessorInputs := make(chan object, 16)
	instructorRequests := make(chan string, 8)
	directorConnections := make(chan *websocket.Conn, 2)
	assessorRelease := make(chan struct{})
	retiredAssessment := make(chan struct{}, 1)
	replacementAssessment := make(chan struct{}, 1)
	releaseReplacement := make(chan struct{})
	defer close(releaseReplacement)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/v1/realtime/client_secrets" {
			n := mints.Add(1)
			if holdAssessor && n == 4 {
				<-assessorRelease
				return
			}
			fmt.Fprintf(w, `{"value":"synthetic-ephemeral","expires_at":%d}`, time.Now().Add(time.Minute).Unix())
			return
		}
		c, err := websocket.Accept(w, r, &websocket.AcceptOptions{Subprotocols: []string{"realtime"}})
		if err != nil {
			return
		}
		defer c.CloseNow()
		_, raw, err := c.Read(ctx)
		if err != nil {
			return
		}
		var update object
		if json.Unmarshal(raw, &update) != nil {
			return
		}
		session := update["session"].(map[string]any)
		write := func(v object) bool { b, _ := json.Marshal(v); return c.Write(ctx, websocket.MessageText, b) == nil }
		if session["type"] == "transcription" {
			// The live transcription ACK does not echo the requested delay.
			input := session["audio"].(map[string]any)["input"].(map[string]any)
			delete(input["transcription"].(map[string]any), "delay")
		}
		if !write(object{"type": "session.updated", "session": session}) {
			return
		}
		role := "instructor"
		if session["type"] == "transcription" {
			role = "transcription"
		} else if tools, ok := session["tools"].([]any); ok && len(tools) > 0 {
			role = tools[0].(map[string]any)["name"].(string)
		}
		if role == "radio_scene" {
			directorConnections <- c
			if !write(object{"type": "session.created", "session": object{"id": "session-" + fmt.Sprint(mints.Load())}}) {
				return
			}
		}
		for {
			_, raw, err = c.Read(ctx)
			if err != nil {
				return
			}
			var event object
			if json.Unmarshal(raw, &event) != nil {
				return
			}
			switch role {
			case "transcription":
				if event["type"] == "input_audio_buffer.commit" {
					id := fmt.Sprintf("pilot-%d", items.Add(1))
					words := <-texts
					if !write(object{"type": "input_audio_buffer.committed", "event_id": "ack-" + id, "item_id": id}) || !write(pilotFinal(id, words)) {
						return
					}
				} else if event["type"] == "input_audio_buffer.clear" {
					if !write(object{"type": "input_audio_buffer.cleared", "event_id": fmt.Sprintf("clear-%d", items.Add(1))}) {
						return
					}
				} else if event["type"] != "input_audio_buffer.append" {
					t.Errorf("unexpected transcription command %v", event)
					return
				}
			case "radio_scene", "private_assessment":
				if event["type"] != "response.create" {
					t.Errorf("unexpected private command %v", event)
					return
				}
				response := event["response"].(map[string]any)
				id := response["metadata"].(map[string]any)["request"].(string)
				input := response["input"].([]any)[0].(map[string]any)["content"].([]any)[0].(map[string]any)["text"].(string)
				var host object
				if json.Unmarshal([]byte(input), &host) != nil {
					return
				}
				words := host["finalTranscript"].(map[string]any)["text"].(string)
				if reconnectAssessor && role == "private_assessment" && strings.Contains(words, "point three") {
					retiredAssessment <- struct{}{}
					c.Read(ctx)
					return
				}
				if reconnectAssessor && role == "private_assessment" && words == "repeat clearance" {
					replacementAssessment <- struct{}{}
					select {
					case <-releaseReplacement:
					case <-ctx.Done():
						return
					}
				}
				if !holdAssessor && role == "private_assessment" {
					assessorInputs <- host
				}
				if !holdAssessor && role == "radio_scene" && words == "begin the drill" && checkedParallel.CompareAndSwap(false, true) {
					select {
					case assessed := <-assessorInputs:
						a := assessed["scene"].(map[string]any)
						d := host["scene"].(map[string]any)
						if assessed["finalTranscript"].(map[string]any)["text"] != words || a["stage"] != d["stage"] || a["pending"] != d["pending"] {
							t.Errorf("assessor did not receive frozen final context: %v %v", assessed, host)
						}
					case <-ctx.Done():
						t.Error("assessor did not receive final while director held")
						return
					}
				}
				var args object
				name := role
				if role == "radio_scene" {
					action, speaker, dialogue := "instructor", "instructor", ""
					switch words {
					case "begin the drill":
						action = "brief"
					case trainingLessonInitial:
						action, speaker, dialogue = "clearance", "tower", trainingLessonClearance
					case "repeat clearance":
						action, speaker, dialogue = "clearance", "tower", trainingLessonClearance
					case "unclear radio call":
						action, speaker, dialogue = "clarify", "tower", "Repeat the complete readback."
					case "Gunfighter One One, Runway Three One Left, cleared for takeoff, heading zero four zero, Departure three six zero point three.":
						action, speaker, dialogue = "clarify", "tower", "Gunfighter One One, repeat the complete readback with the correct frequency."
					case trainingLessonReadback:
						action, speaker, dialogue = "complete", "tower", trainingLessonComplete
					}
					args = object{"action": action, "speaker": speaker, "slow": false, "context": "", "dialogue": dialogue}
				} else {
					result := "correct"
					if strings.Contains(words, "point three") {
						result = "needs_practice"
					}
					if words == "unclear radio call" {
						result = "unclear"
					}
					args = object{"summary": "Current attempt assessed.", "result": result}
				}
				encoded, _ := json.Marshal(args)
				rid := "response-" + id
				terminal := object{"type": "response.done", "response": object{"id": rid, "status": "completed", "metadata": object{"request": id}, "output": []object{{"type": "function_call", "id": "call-" + id, "name": name, "arguments": string(encoded)}}}}
				if !write(object{"type": "response.created", "response": object{"id": rid, "metadata": object{"request": id}}}) || !write(terminal) || (role == "radio_scene" && !write(terminal)) {
					return
				}
			case "instructor":
				if event["type"] != "response.create" {
					t.Errorf("unexpected instructor command %v", event)
					return
				}
				response := event["response"].(map[string]any)
				instructions, _ := response["instructions"].(string)
				instructorRequests <- instructions
				spoken := "Instructor response."
				if strings.Contains(instructions, "review my last attempt") {
					spoken = "No assessment is available."
					if strings.Contains(instructions, "needs_practice") {
						spoken = "Your frequency needs practice."
					}
					if strings.Contains(instructions, `"status":"unclear"`) {
						spoken = "Your last call could not be evaluated."
					}
				}
				token := response["metadata"].(map[string]any)["turn"].(string)
				rid := "instructor-" + token
				for _, v := range []object{responseCreated(rid, token), assistantItem(rid, "assistant-"+rid), responsePCM(rid, []byte{1, 2}), responsePartDone(rid), assistantTerminalText(rid, spoken)} {
					if !write(v) {
						return
					}
				}
			default:
				t.Errorf("unknown role %q", role)
				return
			}
		}
	}))
	defer func() { close(assessorRelease); server.Close() }()
	u, _ := url.Parse(server.URL)
	setup := newPersonalSetup("synthetic", func(context.Context, string) (string, error) { reads.Add(1); return "synthetic-token", nil }, trainingTestTransport{u, http.DefaultTransport}, time.Now)
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	cfg := setup.trainingService(func(context.Context) (trainingRoleVoice, error) {
		return &closingTrainingRole{closed: make(chan struct{})}, nil
	})
	cfg.roleCues = cues
	cfg.afterProviderFact = func(f providerFact) {
		if result, ok := f.module.(*trainingAssessmentResult); ok {
			assessments <- result.job.input.Text
		}
	}
	stop := startTestVoice(t, ctx, func(ctx context.Context) error { return serveTestVoice(ctx, ln, cfg) })
	defer stop()
	c, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { c.Close() })
	c.SetDeadline(time.Now().Add(4 * time.Second))
	p := peer{t, c, bufio.NewReaderSize(c, maxLine)}
	p.send(object{"type": "hello", "request_id": 1, "version": 3})
	hello := p.read("hello_reply")
	assertTrainingFields(t, hello, []string{"type", "request_id", "version", "result", "mode", "reason"})
	if hello["mode"] != "training" || hello["version"] != float64(3) || hello["result"] != "ok" {
		t.Fatal(hello)
	}
	expectTrainingStatus(p, nil, false, false)
	p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	p.reply(2)
	expectTrainingStatus(p, nil, false, false)
	p.send(object{"type": "start", "request_id": 3})
	op := p.reply(3)["operation_id"]
	expectTrainingStatus(p, op, false, false)
	select {
	case <-directorConnections:
	case <-ctx.Done():
		t.Fatal("first Director missing")
	}
	heartbeat(p)
	if cueProof {
		cues <- roleCue{operationID: op.(string), phrase: trainingLessonClearance}
		expectTrainingStatus(p, op, false, true)
		frame := p.read("output_audio")
		transcript := p.read("transcript")
		if transcript["role"] != "tower" || transcript["text"] != trainingLessonClearance {
			t.Fatal(transcript)
		}
		done := p.read("output_done")
		if done["output_id"] != frame["output_id"] || done["final_samples"] != float64(1) {
			t.Fatal(done)
		}
		stopAndStart(p, op, 4, 1, estimatedStop(frame["output_id"], 1))
		p.status(op, false, false)
		p.reply(4)
		p.status(op, true, false)
		p.send(object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "played_samples": 1, "state": "complete"})
		heartbeat(p)
		p.send(object{"type": "end", "request_id": 5, "operation_id": op})
		p.reply(5)
		p.status(nil, false, false)
		return
	}
	waitAssessment := func(words string) {
		for {
			select {
			case got := <-assessments:
				if got == words {
					return
				}
			case <-ctx.Done():
				t.Fatalf("missing assessment for %q", words)
			}
		}
	}
	turn := func(request, utterance int, words, role, spoken string, admitted, interruptNext bool) {
		t.Helper()
		texts <- words
		pcm := testPCM(2400, 13)
		if admitted {
			for start := 0; start < len(pcm); start += maxFrame * 2 {
				sendInputFrame(p, op, utterance, start/2, pcm[start:min(start+maxFrame*2, len(pcm))])
			}
			endInput(p, op, request+1, utterance, len(pcm)/2)
		} else {
			sendTurn(p, op, request, utterance, pcm)
		}
		p.reply(request + 1)
		expectPilotFinal(p, op, words)
		expectTrainingStatus(p, op, false, true)
		frame := p.read("output_audio")
		assertTrainingFields(t, frame, []string{"type", "operation_id", "output_id", "start_sample", "pcm_base64"})
		audio, e := base64.StdEncoding.Strict().DecodeString(frame["pcm_base64"].(string))
		if e != nil || len(audio) == 0 || len(audio)%2 != 0 || len(audio) > maxFrame*2 || frame["operation_id"] != op || frame["start_sample"] != float64(0) {
			t.Fatal("invalid output PCM")
		}
		transcript := p.read("transcript")
		assertTrainingFields(t, transcript, []string{"type", "operation_id", "speaker", "role", "text", "final"})
		if transcript["operation_id"] != op || transcript["speaker"] != "rio" || transcript["final"] != true || transcript["role"] != role || transcript["text"] != spoken {
			t.Fatalf("unexpected public transcript: %v", transcript)
		}
		done := p.read("output_done")
		assertTrainingFields(t, done, []string{"type", "operation_id", "output_id", "final_samples"})
		if done["operation_id"] != op || done["final_samples"] != float64(len(audio)/2) || done["output_id"] != frame["output_id"] {
			t.Fatal(done)
		}
		if interruptNext {
			if !holdAssessor {
				if reconnectAssessor && strings.Contains(words, "point three") {
					select {
					case <-retiredAssessment:
					case <-ctx.Done():
						t.Fatal("assessment not held")
					}
				} else {
					waitAssessment(words)
				}
			}
			stopAndStart(p, op, request+2, utterance+1, estimatedStop(frame["output_id"], 1))
			p.status(op, false, false)
			p.reply(request + 2)
			p.status(op, true, false)
			p.send(object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "played_samples": 1, "state": "complete"})
			heartbeat(p)
			return
		}
		p.send(object{"type": "playback", "operation_id": op, "output_id": frame["output_id"], "played_samples": 1, "state": "complete"})
		p.status(op, false, false)
	}
	turn(4, 1, "begin the drill", "instructor", "Instructor response.", false, false)
	<-instructorRequests
	turn(6, 2, trainingLessonInitial, "tower", trainingLessonClearance, false, false)
	if !holdAssessor {
		waitAssessment(trainingLessonInitial)
	}
	wrong := "Gunfighter One One, Runway Three One Left, cleared for takeoff, heading zero four zero, Departure three six zero point three."
	turn(8, 3, wrong, "tower", "Gunfighter One One, repeat the complete readback with the correct frequency.", false, true)
	turn(10, 4, "repeat clearance", "tower", trainingLessonClearance, true, false)
	if reconnectAssessor {
		select {
		case <-replacementAssessment:
		case <-ctx.Done():
			t.Fatal("replacement assessor did not receive successor")
		}
		releaseReplacement <- struct{}{}
		waitAssessment("repeat clearance")
		return
	}
	spokenReview := "Your frequency needs practice."
	if holdAssessor {
		spokenReview = "No assessment is available."
	}
	turn(12, 5, "review my last attempt", "instructor", spokenReview, false, false)
	review := <-instructorRequests
	if !strings.Contains(review, "point three") || (!holdAssessor && !strings.Contains(review, "needs_practice")) || (holdAssessor && !strings.Contains(review, "unavailable")) {
		t.Fatal("review lacked latest private assessment")
	}
	turn(14, 6, "help me with this call", "instructor", "Instructor response.", false, false)
	<-instructorRequests
	turn(16, 7, "review my last attempt", "instructor", spokenReview, false, false)
	secondReview := <-instructorRequests
	if !strings.Contains(secondReview, "point three") || (!holdAssessor && !strings.Contains(secondReview, "needs_practice")) {
		t.Fatal("help replaced the latest attempt")
	}
	turn(18, 8, "unclear radio call", "tower", "Repeat the complete readback.", false, false)
	if !holdAssessor {
		waitAssessment("unclear radio call")
	}
	unclearReview := "Your last call could not be evaluated."
	if holdAssessor {
		unclearReview = "No assessment is available."
	}
	turn(20, 9, "review my last attempt", "instructor", unclearReview, false, false)
	<-instructorRequests
	turn(22, 10, trainingLessonReadback, "tower", trainingLessonComplete, false, true)
	turn(24, 11, wrong, "tower", "Gunfighter One One, repeat the complete readback with the correct frequency.", true, false)
	turn(26, 12, trainingLessonReadback, "tower", trainingLessonComplete, false, false)
	p.c.Close()
	next := replacementPeer(t, ln, ctx)
	idle := next.read("status")
	if idle["operation_id"] != nil || idle["mode"] != "training" {
		t.Fatal(idle)
	}
	heartbeat(next)
	next.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	next.reply(2)
	next.status(nil, false, false)
	next.send(object{"type": "start", "request_id": 3})
	newOp := next.reply(3)["operation_id"]
	if newOp == nil || newOp == op {
		t.Fatal("replacement did not start a fresh operation")
	}
	next.status(newOp, false, false)
	p, op = next, newOp
	turn(4, 1, "review my last attempt", "instructor", "No assessment is available.", false, false)
	noAttempt := <-instructorRequests
	if !strings.Contains(noAttempt, `"status":"none"`) {
		t.Fatal("fresh review did not report no attempt")
	}
	turn(6, 2, "begin the drill", "instructor", "Instructor response.", false, false)
	fresh := <-instructorRequests
	if strings.Contains(fresh, "point three") || strings.Contains(fresh, "needs_practice") || !strings.Contains(fresh, `"status":"none"`) {
		t.Fatal("fresh operation retained prior attempt")
	}
	select {
	case director := <-directorConnections:
		director.CloseNow()
	case <-ctx.Done():
		t.Fatal("replacement Director missing")
	}
	lost := next.read("status")
	if lost["operation_id"] != nil || lost["reason"] != "provider_lost" {
		t.Fatalf("required loss not visible: %v", lost)
	}
	heartbeat(next)
	if reads.Load() != 2 || mints.Load() < 6 {
		t.Fatalf("reads=%d mints=%d", reads.Load(), mints.Load())
	}
}

func TestTrainingProductionComposerReportsRequiredSetupFailure(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 6*time.Second)
	defer cancel()
	var reads atomic.Int32
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Error(w, "unavailable", http.StatusServiceUnavailable)
	}))
	defer server.Close()
	u, _ := url.Parse(server.URL)
	setup := newPersonalSetup("synthetic", func(context.Context, string) (string, error) { reads.Add(1); return "synthetic-token", nil }, trainingTestTransport{u, http.DefaultTransport}, time.Now)
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	cfg := setup.trainingService(func(context.Context) (trainingRoleVoice, error) {
		return &closingTrainingRole{closed: make(chan struct{})}, nil
	})
	stop := startTestVoice(t, ctx, func(ctx context.Context) error { return serveTestVoice(ctx, ln, cfg) })
	defer stop()
	p := realPeer(t, ln)
	readyPeer(p, nil)
	p.send(object{"type": "start", "request_id": 3})
	reply := p.read("reply")
	if reply["request_id"] != float64(3) || reply["result"] != "not_ready" || reply["reason"] != "provider_unavailable" {
		t.Fatal(reply)
	}
	p.status(nil, false, false)
	if reads.Load() != 1 {
		t.Fatalf("source reads=%d", reads.Load())
	}
}
