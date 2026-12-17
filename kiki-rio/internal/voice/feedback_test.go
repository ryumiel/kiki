package voice

import (
	"bufio"
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
	bolt "go.etcd.io/bbolt"
)

func (p capabilityFixtureConn) PairingFeedbackEnrollment() ([32]byte, <-chan struct{}) {
	return [32]byte{1}, p.revoked
}

func (s *feedbackStore) save(key string, f feedbackFields) object {
	return s.reserveAndSave(key, f, func() bool { return true })
}

func openFeedbackTest(t *testing.T, dir string) *feedbackStore {
	t.Helper()
	s := &feedbackStore{dir: dir}
	if err := s.open(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(s.close)
	return s
}
func TestFeedbackCrashRecovery(t *testing.T) {
	for _, phase := range []string{"reserved", "published"} {
		t.Run(phase, func(t *testing.T) {
			dir := t.TempDir()
			s := openFeedbackTest(t, dir)
			s.fault = func(at string) error {
				if at == phase {
					return os.ErrPermission
				}
				return nil
			}
			f := feedbackFields{Title: "Settings", Observation: "한글\nβ "}
			key := newConversationID()
			if s.save(key, f)["reason"] != "unavailable" || s.lookup(key, false)["result"] != "pending" || len(s.list(&feedbackPage{}, 1, "")["items"].([]object)) != 0 {
				t.Fatal("leaked pending record")
			}
			if s.save(key, feedbackFields{Title: "changed", Observation: "different"})["reason"] != "conflict" {
				t.Fatal("pending binding lost")
			}
			s.close()
			s = openFeedbackTest(t, dir)
			receipt := s.lookup(key, false)
			if receipt["result"] != "saved" {
				t.Fatal(receipt)
			}
			id := receipt["record_id"].(string)
			if s.save(key, f)["record_id"] != id {
				t.Fatal("changed receipt")
			}
			file := filepath.Join(dir, id+".md")
			if err := os.WriteFile(file, []byte("changed"), 0600); err != nil {
				t.Fatal(err)
			}
			if s.lookup(key, false)["reason"] != "unavailable" || s.save(key, f)["reason"] != "unavailable" {
				t.Fatal("changed file acknowledged")
			}
			if err := os.Remove(file); err != nil {
				t.Fatal(err)
			}
			if s.save(key, f)["reason"] != "unavailable" {
				t.Fatal("recreated missing original")
			}
		})
	}
}
func TestFeedbackBoundaries(t *testing.T) {
	s := openFeedbackTest(t, t.TempDir())
	r := feedbackRecord{Fields: feedbackFields{Title: "Settings", Observation: "Panel went blank."}, ID: "2b930ec948fe435ea88ed416e2830b07", Created: "2026-12-12T03:04:05Z"}
	cases, err := os.ReadFile("../../../contracts/fixtures/rio-shared-conversation-v1.json")
	if err != nil {
		t.Fatal(err)
	}
	var fixture struct {
		Invalid []struct{ Direction, Line string } `json:"invalid_feedback_unicode"`
		Cases   []struct {
			ID      string
			Message object
		} `json:"wire_cases"`
	}
	if err = json.Unmarshal(cases, &fixture); err != nil {
		t.Fatal(err)
	}
	for _, tc := range fixture.Invalid {
		if tc.Direction == "client" {
			if _, err := decodeShared([]byte(tc.Line), true); err == nil {
				t.Fatal("surrogate accepted")
			}
		}
	}
	found := false
	for _, c := range fixture.Cases {
		if c.ID == "feedback_markdown" {
			found = c.Message["markdown"] == r.render()
		}
	}
	if !found {
		t.Fatal("golden Markdown drift")
	}
	f := r.Fields
	f.Observation += strings.Repeat("<>&\"\\", feedbackLimit)[:feedbackLimit-len(r.render())]
	key := newConversationID()
	over := f
	over.Observation += "!"
	if s.save(key, over)["reason"] != "too_large" || s.lookup(key, false)["result"] != "unknown" {
		t.Fatal("oversize reserved")
	}
	id := s.save(key, f)["record_id"].(string)
	read := s.lookup(id, true)
	read["type"] = "feedback_read_reply"
	read["request_id"] = maxID
	b, err := feedbackLine(read)
	if err != nil || len(read["markdown"].(string)) != feedbackLimit || !bytes.Contains(b, []byte("<>&")) {
		t.Fatal(err)
	}
	var decoded object
	if json.Unmarshal(b, &decoded) != nil || decoded["markdown"] != read["markdown"] {
		t.Fatal("read byte drift")
	}
	summaries := []object{}
	for range 50 {
		summaries = append(summaries, object{"title": strings.Repeat("\t", 255) + "a", "created_at": r.Created, "record_id": id})
	}
	b, err = feedbackLine(object{"type": "feedback_list_reply", "request_id": maxID, "result": "ok", "items": summaries, "next_cursor": strings.Repeat("x", 256)})
	if err != nil || json.Unmarshal(b, &decoded) != nil || len(decoded["items"].([]any)) != 50 {
		t.Fatal("page overflow")
	}
	bad := object{"type": "feedback_submit", "request_id": 1, "intent_id": key, "title": "T", "observation": "x" + strings.Repeat("\x01", 12000)}
	raw, _ := json.Marshal(bad)
	if _, err := decodeShared(raw, true); err == nil {
		t.Fatal("encoded overflow")
	}
	if _, err := decodeShared([]byte(`{"type":"feedback_submit","request_id":1,"intent_id":"0123456789abcdef0123456789abcdef","text":"\ud800"}`), true); err == nil {
		t.Fatal("invalid Unicode")
	}
}

func TestFeedbackConcurrentCorrectionAndPaging(t *testing.T) {
	s := openFeedbackTest(t, t.TempDir())
	key := newConversationID()
	f := feedbackFields{Title: "Title", Observation: "A"}
	var wg sync.WaitGroup
	ids := make(chan any, 8)
	for range cap(ids) {
		wg.Go(func() { ids <- s.save(key, f)["record_id"] })
	}
	wg.Wait()
	first := (<-ids).(string)
	for len(ids) > 0 {
		if <-ids != first {
			t.Fatal("duplicate")
		}
	}
	if s.save(newConversationID(), f)["record_id"] == first {
		t.Fatal("deduplicated independent request")
	}
	page := &feedbackPage{}
	token := s.list(page, 1, "")["next_cursor"].(string)
	f.Corrects = first
	f.Expected = "B"
	f.Steps = "C"
	id := s.save(newConversationID(), f)["record_id"].(string)
	if !strings.Contains(s.lookup(id, true)["markdown"].(string), "Corrects: "+first+"\n\n## Observation\n\nA\n\n## Expected\n\nB\n\n## Steps\n\nC\n") {
		t.Fatal("correction")
	}
	if s.list(&feedbackPage{}, 1, token)["reason"] != "invalid_cursor" || s.list(page, 2, token)["reason"] != "invalid_cursor" {
		t.Fatal("cursor scope")
	}
	if s.list(page, 1, token)["items"].([]object)[0]["record_id"] != first {
		t.Fatal("page shifted")
	}
}

func feedbackClient(t *testing.T, ln net.Listener, snapshot ...*object) peer {
	t.Helper()
	conn, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	conn.SetDeadline(time.Now().Add(10 * time.Second))
	p := peer{t, conn, bufio.NewReaderSize(conn, maxLine)}
	p.send(object{"type": "hello", "version": 3, "request_id": 1, "optional_features": []string{feedbackFeature}})
	features, _ := p.read("hello_reply")["optional_features"].([]any)
	if !slices.Contains(features, any(feedbackFeature)) {
		t.Fatal(features)
	}
	ready := readBaseFixture(p, "conversation_ready")
	if len(snapshot) > 0 {
		*snapshot[0] = ready
	}
	return p
}

func TestFeedbackLineSeparators(t *testing.T) {
	value := "\u2028\u2029\\u2028\\u2029"
	line, err := feedbackLine(object{"text": value})
	if err != nil || string(line) != "{\"text\":\"\u2028\u2029\\\\u2028\\\\u2029\"}\n" {
		t.Fatalf("%q %v", line, err)
	}
}

func TestFeedbackSharedRestart(t *testing.T) {
	dir := t.TempDir()
	key := newConversationID()
	var id any
	for _, phase := range []string{"submit", "recover"} {
		t.Run(phase, func(t *testing.T) {
			f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) { c.feedbackDir = dir })
			p := feedbackClient(t, f.ln)
			if phase == "submit" {
				p.send(object{"type": "feedback_submit", "request_id": 2, "intent_id": key, "title": "Panel", "observation": "the panel went blank."})
				id = readBaseFixture(p, "feedback_submit_reply")["record_id"]
			}
			p.send(object{"type": "feedback_status", "request_id": 3, "intent_id": key})
			if id == nil || readBaseFixture(p, "feedback_status_reply")["record_id"] != id {
				t.Fatal("form receipt")
			}
			p.send(object{"type": "feedback_read", "request_id": 4, "record_id": id})
			if !strings.HasSuffix(readBaseFixture(p, "feedback_read_reply")["markdown"].(string), "the panel went blank.\n") {
				t.Fatal("form original")
			}
		})
	}
}

func TestFeedbackIntentAndRestart(t *testing.T) {
	dir := t.TempDir()
	f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) { c.feedbackDir = dir })
	var ready object
	p := feedbackClient(t, f.ln, &ready)
	key := newConversationID()
	n := 2
	submit := func(text, want string) object {
		t.Helper()
		n++
		p.send(object{"type": "feedback_submit", "request_id": n, "intent_id": key, "text": text})
		r := readBaseFixture(p, "feedback_submit_reply")
		if r["result"] != want || r["request_id"] != float64(n) {
			t.Fatal(r)
		}
		return r
	}
	p.send(object{"type": "feedback_submit", "request_id": 2, "intent_id": key, "title": " ", "observation": "A"})
	if r := readBaseFixture(p, "feedback_submit_reply"); r["reason"] != "invalid" {
		t.Fatal(r)
	}
	for _, text := range []string{"Report that the panel froze.", "The panel froze."} {
		if got := submit(text, "error"); got["reason"] != "unavailable" {
			t.Fatal(got)
		}
	}
	p.send(object{"type": "feedback_status", "request_id": 30, "intent_id": key})
	if readBaseFixture(p, "feedback_status_reply")["result"] != "unknown" {
		t.Fatal("reserved without model")
	}
	p.send(restartRequest(10, ready))
	if readBaseFixture(p, "conversation_restart_reply")["result"] != "ok" {
		t.Fatal("restart")
	}
	f.noCreate()
	key = newConversationID()
	p.send(object{"type": "feedback_submit", "request_id": 20, "intent_id": key, "title": "Title", "observation": "A\r\nB\rC "})
	form := readBaseFixture(p, "feedback_submit_reply")
	p.send(object{"type": "feedback_read", "request_id": 21, "record_id": form["record_id"]})
	if !strings.HasSuffix(readBaseFixture(p, "feedback_read_reply")["markdown"].(string), "A\nB\nC \n") {
		t.Fatal("form bytes")
	}
	other := openFeedbackTest(t, t.TempDir())
	if other.lookup(key, false)["result"] != "unknown" || other.lookup(form["record_id"].(string), true)["reason"] != "not_found" {
		t.Fatal("cross-host lookup")
	}
}

func TestFeedbackVoiceAuthorization(t *testing.T) {
	p := &feedbackSession{}
	revoked := make(chan struct{})
	peer := &voiceAttachment{attachment: &attachment{shared: true, hello: true}}
	s := &voiceService{}
	cmd := command{data: object{"optional_features": []any{feedbackFeature}}}
	s.negotiateFeedback(peer, cmd)
	if peer.feedbackActive() {
		t.Fatal("supervision alone")
	}
	peer.capabilityEnrollment.revoked = revoked
	s.negotiateFeedback(peer, command{})
	if peer.feedbackActive() {
		t.Fatal("not negotiated")
	}
	p.revoked = revoked
	peer.feedback = p
	close(revoked)
	if peer.feedbackActive() || s.writeDeliveryMessage(peer, object{"type": "feedback_read_reply"}) == nil {
		t.Fatal("revoked delivery")
	}
}

func TestFeedbackStorageFailure(t *testing.T) {
	path := filepath.Join(t.TempDir(), "file")
	if err := os.WriteFile(path, nil, 0600); err != nil {
		t.Fatal(err)
	}
	s := feedbackStore{dir: path}
	if s.open() == nil {
		t.Fatal("file accepted as directory")
	}
}

func TestFeedbackGrokCommitOffer(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	g.expect(root, 3, "commit\n", "cat-file", "-t", base)
	dir := t.TempDir()
	f := newGrokFixtureWithListener(t, func(c *serviceConfig) { c.fixtureMemory = r; c.feedbackDir = dir }, nil, privateTaskFixtureListener, nil)
	p := feedbackClient(t, f.ln)
	p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	p.reply(2)
	p.status(nil, false, false)
	p.send(object{"type": "start", "request_id": 3})
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	p.read("conversation_event")
	f.watch(f.peers)
	p.send(object{"type": "feedback_submit", "request_id": 4, "intent_id": newConversationID(), "text": "Report the blank page."})
	if r := readBaseFixture(p, "feedback_submit_reply"); r["reason"] != "unavailable" {
		t.Fatal(r)
	}
	f.noCreate()
	sendTurn(p, op, 5, 1, testPCM(8, 13))
	f.wsCommand("input_audio_buffer.append")
	update := f.wsCommand("session.update")["session"].(object)
	if tools, _ := update["tools"].([]any); slices.ContainsFunc(tools, func(tool any) bool { return tool.(object)["name"] == reportProblemName }) {
		t.Fatal("legacy Outbox offer")
	}
	if !slices.ContainsFunc(update["tools"].([]any), func(tool any) bool { return tool.(object)["name"] == "memory_change" }) {
		t.Fatal("missing Memory offer")
	}
	f.wsCommand("input_audio_buffer.commit")
	f.provider(f.committed("grok-pilot"))
	p.reply(6)
	f.provider(object{"type": "response.created", "response": object{"id": "grok-feedback"}})
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	job := r.lookup("").changeJob(op.(string), "1")
	g.unitReport(job, next, false)
	args := strings.Replace(recordFeedback, "true", "false", 1)
	f.provider(object{"type": "response.function_call_arguments.done", "response_id": "grok-feedback", "call_id": "report-call", "name": "memory_change", "arguments": args})
	f.provider(object{"type": "response.done", "response_id": "grok-feedback", "response": object{"status": "completed", "output": []object{{"type": "function_call", "id": "report-item", "call_id": "report-call"}}}})
	if tools := f.wsCommand("session.update")["session"].(object)["tools"].([]any); len(tools) != 0 {
		t.Fatal(tools)
	}
	if item := f.wsCommand("conversation.item.create")["item"].(object); item["call_id"] != "report-call" || !strings.Contains(item["output"].(string), changeCommitted) {
		t.Fatal(item)
	}
	f.wsCommand("response.create")
	p.send(object{"type": "feedback_list", "request_id": 7, "limit": 50})
	if len(readBaseFixture(p, "feedback_list_reply")["items"].([]any)) != 0 {
		t.Fatal("Outbox or remote write")
	}
	if r.Sources[0].baseline.Load().commit != next {
		t.Fatal("missing local feedback")
	}
}

func TestFeedbackDrivenActivityRetainsResponseOwnership(t *testing.T) {
	p := &voiceAttachment{attachment: &attachment{shared: true}, feedback: &feedbackSession{revoked: make(chan struct{}), retired: make(chan struct{})}}
	a := &clientActivity{definition: &clientActivityDefinition{driven: true}, incarnation: "active"}
	s := voiceService{peers: map[*voiceAttachment]struct{}{p: {}}}
	s.config.textModel = func(context.Context, textRequest) (object, error) { panic("unexpected model dispatch") }
	s.activities.client = a
	j := feedbackJob{peer: p, retired: p.feedback.retired}
	if s.beginFeedbackText(j, "Report the blank page.") {
		t.Fatal("bypassed selected Activity before voice")
	}
	s.activities.client = nil
	s.operation = &voiceOperation{activityOwner: a}
	if s.beginFeedbackText(j, "Report the blank page.") {
		t.Fatal("bypassed live Activity")
	}
}

func TestFeedbackNoConversationalModel(t *testing.T) {
	dir := t.TempDir()
	f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) {
		c.feedbackDir = dir
		c.immediate = &responderProvider{slot: make(chan struct{}, 1), respond: DeterministicReply}
	})
	p := feedbackClient(t, f.ln)
	p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	p.reply(2)
	p.status(nil, false, false)
	p.send(object{"type": "start", "request_id": 3})
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	p.read("conversation_event")
	sendTurn(p, op, 4, 1, testPCM(17, 41))
	p.reply(5)
	readBaseFixture(p, "output_done")
	observer := feedbackClient(t, f.ln)
	observer.send(object{"type": "feedback_status", "request_id": 2, "operation_id": op, "utterance_id": 1})
	if r := readBaseFixture(observer, "feedback_status_reply"); r["result"] != "unknown" {
		t.Fatal(r)
	}
	observer.send(object{"type": "feedback_list", "request_id": 3, "limit": 50})
	if len(readBaseFixture(observer, "feedback_list_reply")["items"].([]any)) != 0 {
		t.Fatal("unexpected report")
	}
	f.noCreate()
}

func TestFeedbackNoImplicitVoice(t *testing.T) {
	dir := t.TempDir()
	f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) { c.feedbackDir = dir })
	p := feedbackClient(t, f.ln)
	p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	p.reply(2)
	p.status(nil, false, false)
	p.send(object{"type": "start", "request_id": 3})
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	p.read("conversation_event")
	f.watch(f.peers)
	pcm := testPCM(17, 41)
	sendTurn(p, op, 4, 1, pcm)
	f.commit(pcm)
	f.provider(f.committed("pilot-1"))
	response := f.wsCommand("response.create")["response"].(object)
	if tools, _ := response["tools"].([]any); slices.ContainsFunc(tools, func(tool any) bool { return tool.(object)["name"] == reportProblemName }) {
		t.Fatal("legacy Outbox offer")
	}
	f.provider(responseCreated("r1", response["metadata"].(object)["turn"].(string)))
	p.reply(5)
	f.provider(pilotFinal("pilot-1", "The panel went blank."))
	p.read("conversation_event")
	f.provider(assistantItem("r1", "assistant-r1"))
	sendAnswer(f, p, op, 32, false)
	f.provider(responsePartDone("r1"))
	f.provider(assistantTerminalText("r1", "Report that the panel went blank."))
	p.read("output_done")
	p.read("conversation_event")
	p.send(object{"type": "feedback_list", "request_id": 6, "limit": 50})
	if len(readBaseFixture(p, "feedback_list_reply")["items"].([]any)) != 0 {
		t.Fatal("implicit save")
	}
}

func TestFeedbackSupervisedAndHostIsolation(t *testing.T) {
	for _, conn := range []net.Conn{newSupervisedFrontendConn(context.Background(), nil), newSupervisedRelayConn(context.Background(), nil)} {
		p := &voiceAttachment{conn: conn, attachment: &attachment{shared: true}}
		p.capabilityEnrollment.device, p.capabilityEnrollment.revoked = conn.(capabilityPairing).PairingCapabilityEnrollment()
		s := &voiceService{}
		s.negotiateFeedback(p, command{data: object{"optional_features": []any{feedbackFeature}}})
		if p.feedback != nil || s.feedbackJobs != nil {
			t.Fatal("supervision offered feedback")
		}
	}
	root := t.TempDir()
	key := newConversationID()
	for index, host := range []byte{1, 2, 1} {
		ctx, cancel := context.WithCancel(context.Background())
		s := &voiceService{ctx: ctx, events: make(chan any, 1), feedbackJobs: make(chan feedbackJob, 1), feedbackHost: [32]byte{host}, config: serviceConfig{feedbackDir: root}}
		s.launch(s.runFeedback)
		p := &voiceAttachment{feedback: &feedbackSession{revoked: make(chan struct{})}}
		j := feedbackJob{peer: p, request: object{"type": "feedback_status"}, intent: feedbackIntent{id: key}}
		s.feedbackJobs <- j
		status := (<-s.events).(feedbackResult).message["result"]
		if status != []string{"unknown", "unknown", "saved"}[index] {
			t.Fatal("cross-host status")
		}
		if index == 0 {
			j.request = object{"type": "feedback_submit"}
			j.fields = feedbackFields{Title: "T", Observation: "A"}
			s.feedbackJobs <- j
			if (<-s.events).(feedbackResult).message["result"] != "saved" {
				t.Fatal("save")
			}
		}
		cancel()
		s.workers.Wait()
	}
}

func TestFeedbackTextReplayAfterRestartWithoutModel(t *testing.T) {
	dir := t.TempDir()
	var pin [32]byte
	pin[0] = 1
	store := openFeedbackTest(t, filepath.Join(dir, hex.EncodeToString(pin[:])))
	text := "Report that the panel froze."
	digest := sha256.Sum256([]byte(text))
	key := newConversationID()
	store.fault = func(string) error { return os.ErrPermission }
	fields := feedbackFields{Title: "Problem report", Observation: "The panel froze.", TextDigest: hex.EncodeToString(digest[:])}
	if store.save(key, fields)["reason"] != "unavailable" || store.replayText(key, fields.TextDigest)["reason"] != "unavailable" {
		t.Fatal("acknowledged failed publication")
	}
	store.fault = nil
	if store.replayText(key, "other")["reason"] != "conflict" || store.lookup(key, false)["result"] != "pending" {
		t.Fatal("changed retry or status published the reservation")
	}
	replay := store.replayText(key, fields.TextDigest)
	if replay["result"] != "saved" {
		t.Fatal(replay)
	}
	store.close()
	f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) { c.feedbackDir = dir })
	p := feedbackClient(t, f.ln)
	p.send(object{"type": "feedback_submit", "request_id": 2, "intent_id": key, "text": text})
	r := readBaseFixture(p, "feedback_submit_reply")
	if r["result"] != "saved" || r["record_id"] != replay["record_id"] {
		t.Fatal(r)
	}
	p.send(object{"type": "feedback_status", "request_id": 3, "intent_id": key})
	if status := readBaseFixture(p, "feedback_status_reply"); status["record_id"] != r["record_id"] {
		t.Fatal(status)
	}
	f.noCreate()
}

func TestFeedbackLedgerSyncBeforeAdmission(t *testing.T) {
	store := feedbackStore{dir: t.TempDir()}
	defer store.close()
	store.syncDir = func(dir string) error {
		if _, err := os.Stat(filepath.Join(dir, "outbox.db")); err != nil {
			t.Fatal(err)
		}
		return os.ErrPermission
	}
	if store.open() == nil || store.db != nil {
		t.Fatal("admitted without ledger directory sync")
	}
	store.syncDir = nil
	if err := store.open(); err != nil {
		t.Fatal(err)
	}
}

// Keep the working files and host ledger on disk. The committed tree contains
// only the public guide, and the lookup must never ask Git for a private file.
func feedbackGuide(t *testing.T, guide *memorySource, text string) *memoryRegistry {
	t.Helper()
	g := newGitRequests(t)
	gitDirectory(t, guide)
	pin := strings.Repeat("a", 40)
	r := g.openSources(memoryConfig(t, guide), map[string]string{guide.ID: pin})
	g.search(guide.Root, pin, false, gitDocument{"guide.md", strings.Repeat("1", 40), text})
	return r
}

func TestFeedbackHostDirectoryCannotRedirectIntoMemory(t *testing.T) {
	guide := stationFiles(t, "ordinary", "visible reference")
	dir := filepath.Join(t.TempDir(), "host")
	if err := os.Symlink(guide.Root, dir); err != nil {
		t.Skipf("directory links unavailable: %v", err)
	}
	store := feedbackStore{dir: dir}
	defer store.close()
	if store.open() == nil {
		t.Fatal("followed redirected host directory")
	}
	if _, err := os.Stat(filepath.Join(guide.Root, "outbox.db")); !os.IsNotExist(err) {
		t.Fatal("opened ledger in a Memory source")
	}
	if out := feedbackGuide(t, guide, "# Station\n\n## Lobby\nvisible reference\n").lookup("").call(t.Context(), "memory_search", `{"query":"visible"}`); len(out["matches"].([]memoryHit)) != 1 {
		t.Fatal(out)
	}
}

func TestFeedbackMissingConfigPreservesMemory(t *testing.T) {
	guide := stationFiles(t, "ordinary", "visible reference")
	g := newGitRequests(t)
	gitDirectory(t, guide)
	pin := strings.Repeat("a", 40)
	r := g.openSources(memoryConfig(t, guide), map[string]string{guide.ID: pin})
	dir := filepath.Join(guide.Root, "Kiki", "Rio", "Feedback", strings.Repeat("a", 64))
	store := openFeedbackTest(t, dir)
	saved := store.save(newConversationID(), feedbackFields{Title: "Private", Observation: "visible only in Feedback"})
	path, err := filepath.Rel(guide.Root, filepath.Join(dir, saved["record_id"].(string)+".md"))
	if err != nil {
		t.Fatal(err)
	}
	store.close()
	for _, name := range []string{"APPDATA", "XDG_CONFIG_HOME", "HOME"} {
		t.Setenv(name, "")
	}
	if root := feedbackRoot(); root != "" {
		t.Skip("host supplies config independently of environment")
	}
	g.search(guide.Root, pin, false, gitDocument{"guide.md", strings.Repeat("1", 40), "# Station\n\n## Lobby\nvisible reference\n"})
	if out := r.lookup("").call(t.Context(), "memory_search", `{"query":"visible"}`); len(out["matches"].([]memoryHit)) != 1 {
		t.Fatal(out)
	}
	if _, _, err := r.Sources[0].workingDocument(t.Context(), filepath.ToSlash(path), feedbackLimit); err == nil {
		t.Fatal("previous Outbox read without current config")
	}
	if _, _, err := r.Sources[0].workingDocument(t.Context(), "guide.md", feedbackLimit); err != nil {
		t.Fatal(err)
	}
}

func TestFeedbackExcludedFromWorkingFiles(t *testing.T) {
	parent := t.TempDir()
	for _, name := range []string{"APPDATA", "XDG_CONFIG_HOME", "HOME"} {
		t.Setenv(name, parent)
	}
	root := feedbackRoot()
	if rel, err := filepath.Rel(parent, root); err != nil || !filepath.IsLocal(rel) {
		t.Fatal("expected private test root")
	}
	guide := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Root: parent, Kind: "git", Branch: "main"}}
	memoryWrite(t, filepath.Join(parent, "guide.md"), "visible reference")
	r := feedbackGuide(t, guide, "visible reference")
	dir := filepath.Join(root, "host")
	store := openFeedbackTest(t, dir)
	saved := store.save(newConversationID(), feedbackFields{Title: "Private", Observation: "private reference"})
	id := saved["record_id"].(string)
	s := r.Sources[0]
	path, err := filepath.Rel(s.Root, filepath.Join(dir, id+".md"))
	if err != nil {
		t.Fatal(err)
	}
	if _, _, err := s.workingDocument(t.Context(), filepath.ToSlash(path), feedbackLimit); err == nil {
		t.Fatal("Memory read a private original")
	}
	out := r.lookup("").call(t.Context(), "memory_search", `{"query":"reference"}`)
	hits := out["matches"].([]memoryHit)
	if len(hits) != 1 || hits[0].Path != "guide.md" {
		t.Fatal(out)
	}
}

func TestFeedbackPrivateResponseOutsideMemory(t *testing.T) {
	for _, scenario := range []string{"answer", "revoked", "restart", "activity", "core revoked", "disconnect"} {
		t.Run(scenario, func(t *testing.T) {
			ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
			defer cancel()
			revoked := make(chan struct{})
			var result object
			p := &voiceAttachment{attachment: &attachment{shared: true, send: func(m object) error { result = m; return nil }}, connectionDone: make(chan struct{}), feedback: &feedbackSession{revoked: revoked, retired: make(chan struct{})}}
			scope := &memoryScope{activity: "test"}
			op := &voiceOperation{state: conversation{id: newConversationID()}, memoryContext: scope, provider: &realtimeProvider{}, writes: make(chan providerAction, 1)}
			s := &voiceService{ctx: ctx, events: make(chan any, 1), operation: op, memoryScope: scope, peers: map[*voiceAttachment]struct{}{p: {}}, feedbackJobs: make(chan feedbackJob, 1)}
			s.shared.Open()
			op.sharedID = s.shared.ID()
			core := make(chan struct{})
			s.activities.selection.Core.enrollment = core
			p.hello = true
			started := make(chan struct{})
			s.config.textModel = func(ctx context.Context, r textRequest) (object, error) {
				close(started)
				if scenario == "answer" {
					return textTerminal(textAnswer()), nil
				}
				<-ctx.Done()
				item := feedbackChangeCall()
				return textTerminal(item), nil
			}
			s.handleFeedback(p, object{"type": "feedback_submit", "intent_id": newConversationID(), "request_id": 2, "text": "The settings page is blank."})
			j := <-s.feedbackJobs
			s.finishFeedbackResult(j.reply(nil))
			select {
			case <-started:
			case <-ctx.Done():
				t.Fatal("no model admission")
			}
			switch scenario {
			case "revoked":
				close(revoked)
			case "core revoked":
				close(core)
			case "disconnect":
				close(p.connectionDone)
				delete(s.peers, p)
			case "restart":
				p.feedback.restart()
				s.shared.restart()
			case "activity":
				s.activitySelectionChanged()
			}
			select {
			case e := <-s.events:
				s.finishFeedbackText(e.(feedbackTextResult))
			case <-ctx.Done():
				t.Fatal("text did not settle")
			}
			// The Activity change also starts an enrollment watcher. Once
			// the text result has settled, stop only that independent worker.
			if scenario == "activity" {
				if s.activities.stopWatching == nil {
					t.Fatal("missing enrollment watcher")
				}
				close(s.activities.stopWatching)
				s.activities.stopWatching = nil
			}
			s.workers.Wait()
			if scenario == "activity" && ctx.Err() != nil {
				t.Fatal("watcher cleanup exceeded the test deadline")
			}
			if scenario == "answer" && result["result"] != "ignored" || scenario != "answer" && result != nil && result["reason"] != "unavailable" {
				t.Fatal(result)
			}
			if len(s.feedbackJobs) != 0 || len(s.feedbackCandidates) != 0 || s.feedbackTurnActive || s.operation != op || s.generation != nil || len(op.writes) != 0 || len(op.memoryItems) != 0 || len(s.shared.Snapshot()) != 0 || s.workingHistory(op).text != "" {
				t.Fatal("private exchange affected shared state or reserved a report")
			}
			s.expireMemoryActivity()
			if len(op.provider.(*realtimeProvider).dcsHistory) != 0 || s.workingHistory(op).text != "" {
				t.Fatal("private text entered restoration")
			}
		})
	}
}

func TestFeedbackDirectorySyncRetry(t *testing.T) {
	s := openFeedbackTest(t, t.TempDir())
	s.syncDir = func(string) error { return os.ErrPermission }
	key := newConversationID()
	f := feedbackFields{Title: "Title", Observation: "Observation"}
	for range 2 {
		if s.save(key, f)["reason"] != "unavailable" || s.lookup(key, false)["result"] != "pending" {
			t.Fatal("acknowledged without directory sync")
		}
	}
	s.syncDir = nil
	if s.save(key, f)["result"] != "saved" {
		t.Fatal("retry failed")
	}
}

func TestFeedbackStatusNeverResumesReservations(t *testing.T) {
	s := openFeedbackTest(t, t.TempDir())
	key := newConversationID()
	s.fault = func(string) error { return os.ErrPermission }
	if s.save(key, feedbackFields{Title: "Problem", Observation: "A"})["reason"] != "unavailable" {
		t.Fatal("reservation failed")
	}
	s.fault = nil
	for _, id := range []string{newConversationID(), key} {
		job := feedbackJob{intent: feedbackIntent{id: id}, request: object{"type": "feedback_status"}}
		want := "unknown"
		if id == key {
			want = "pending"
		}
		if got := job.execute(s)["result"]; got != want {
			t.Fatalf("status = %v, want %v", got, want)
		}
	}
	files, err := filepath.Glob(filepath.Join(s.dir, "*.md"))
	if err != nil || len(files) != 0 {
		t.Fatalf("status published an original: %v %v", files, err)
	}
	s.close()
	recovered := openFeedbackTest(t, s.dir)
	files, err = filepath.Glob(filepath.Join(s.dir, "*.md"))
	if err != nil || len(files) != 1 || recovered.lookup(key, false)["result"] != "saved" {
		t.Fatal("startup did not recover the reservation")
	}
}

// These are user turns, not model proposals. The second attachment has no
// voice generation. Its own prior observation may supply a referent.
func TestFeedbackObserverFormWithoutModel(t *testing.T) {
	dir := t.TempDir()
	f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) { c.feedbackDir = dir })
	owner, observer := feedbackClient(t, f.ln), feedbackClient(t, f.ln)
	key := newConversationID()
	observer.send(object{"type": "feedback_submit", "request_id": 2, "intent_id": key, "text": "Report that the panel froze."})
	if r := readBaseFixture(observer, "feedback_submit_reply"); r["reason"] != "unavailable" {
		t.Fatal(r)
	}
	var id any
	for n := 3; n <= 5; n++ {
		observation := "Panel froze."
		if n == 5 {
			observation = "Other problem."
		}
		observer.send(object{"type": "feedback_submit", "request_id": n, "intent_id": key, "title": "Panel", "observation": observation})
		r := readBaseFixture(observer, "feedback_submit_reply")
		if n == 5 {
			if r["reason"] != "conflict" {
				t.Fatal(r)
			}
		} else if r["result"] != "saved" || id != nil && r["record_id"] != id {
			t.Fatal(r)
		} else {
			id = r["record_id"]
		}
	}
	owner.send(object{"type": "feedback_list", "request_id": 2, "limit": 50})
	if len(readBaseFixture(owner, "feedback_list_reply")["items"].([]any)) != 1 {
		t.Fatal("wrong count")
	}
	f.noCreate()
}

// Scripted model output checks dispatch, not the provider's interpretation.
func feedbackChangeCall() object {
	item := reportCall()
	item["name"] = "memory_change"
	item["arguments"] = `{"action":"add","category":"feedback","text":"Blank page."}`
	return item
}

// The paired fixture identifies this host by its fixed enrollment pin.
// Verify the exact intent path, both local parents and the payload before
// allowing a receipt or a transport request.
func (g *gitRequests) expectFeedback(r *memoryRegistry, key, base, next, text string, sync bool) {
	pin := [32]byte{1}
	g.expect(r.Sources[0].Root, 1, "commit\n", "cat-file", "-t", base)
	j := r.lookup("").changeJob("feedback-text", memoryDigest(hex.EncodeToString(pin[:]), key))
	if j == nil || j.base != base {
		g.t.Fatal("unexpected feedback pin")
	}
	note := gitDocument{"memories/" + j.id + ".md", "1" + next[1:], feedbackHeader + text + "\n"}
	g.publication(j, memoryEdit{Action: "add", Category: "feedback", Text: text, SyncAfterSave: sync}, gitDocument{}, note, next, "")
}

func (g *gitRequests) receipt(root, oid string) {
	g.expect(root, 1, "commit\n", "cat-file", "-t", oid)
	g.tip(root, "main", oid, 2)
	g.expect(root, 1, "", "merge-base", "--is-ancestor", oid, oid)
}

func TestFeedbackConversationalText(t *testing.T) {
	g := newGitRequests(t)
	base, first, next := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	reg := g.primary(base)
	root := reg.Sources[0].Root
	const dest = "https://example.invalid/feedback"
	t.Cleanup(g.transfers(reg.Sources[0], listOrigin(dest, base), fetchOrigin(dest, base), gitTransfer{args: []string{"push", "--porcelain", "--no-follow-tags", "--recurse-submodules=no", "--", dest, next + ":refs/heads/main"}}))
	g.expect(root, 2, "commit\n", "cat-file", "-t", base)
	dir := t.TempDir()
	requests := make(chan textRequest, 1)
	replies := make(chan object, 1)
	var calls atomic.Int32
	f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) {
		c.fixtureMemory = reg
		c.feedbackDir = dir
		c.textModel = func(ctx context.Context, r textRequest) (object, error) {
			calls.Add(1)
			select {
			case requests <- r:
			case <-ctx.Done():
				return nil, ctx.Err()
			}
			select {
			case reply := <-replies:
				if reply == nil {
					return nil, errTextUnavailable
				}
				return reply, nil
			case <-ctx.Done():
				return nil, ctx.Err()
			}
		}
	})
	request := func() textRequest {
		t.Helper()
		select {
		case r := <-requests:
			return r
		case <-f.ctx.Done():
			t.Fatal("missing model request")
			return textRequest{}
		}
	}
	observer := feedbackClient(t, f.ln)
	key := newConversationID()
	n := 1
	turn := func(text, args, want string) object {
		t.Helper()
		n++
		observer.send(object{"type": "feedback_submit", "request_id": n, "intent_id": key, "text": text})
		r := request()
		input := r.messages
		if len(r.tools) != 1 || r.tools[0]["name"] != "memory_change" || input[len(input)-1] != (textMessage{"user", text}) || r.instructions != feedbackInstructions {
			t.Fatal(r)
		}
		if n == 3 {
			observer.send(object{"type": "feedback_status", "request_id": 22, "intent_id": key})
			if status := readBaseFixture(observer, "feedback_status_reply"); status["result"] != "pending" {
				t.Fatal("live request lost before the publisher took ownership", status)
			}
			observer.send(object{"type": "feedback_submit", "request_id": 23, "intent_id": key, "text": text})
			heartbeat(observer)
		}
		if n == 3 && (len(input) != 2 || input[0] != (textMessage{"user", "설정 화면이 안 보여."})) {
			t.Fatal("missing prior observation")
		}
		if text == "The window is blank." && (len(input) != 3 || input[0] != (textMessage{"user", "Report a problem and sync it."}) || input[1].Role != "assistant") {
			t.Fatal("missing pending clarification")
		}
		item := textAnswer()
		if args != "" {
			item = feedbackChangeCall()
			item["arguments"] = args
		}
		replies <- textTerminal(item)
		result := readBaseFixture(observer, "feedback_submit_reply")
		if n == 3 {
			second := readBaseFixture(observer, "feedback_submit_reply")
			if result["request_id"] == float64(23) {
				result, second = second, result
			}
			if second["request_id"] != float64(23) || second["record_id"] != result["record_id"] {
				t.Fatal(second)
			}
		}
		if result["result"] != want || result["request_id"] != float64(n) {
			t.Fatal(result)
		}
		f.noCreate()
		return result
	}
	turn("설정 화면이 안 보여.", "", "ignored")
	key = newConversationID()
	args := "{\"action\":\"add\",\"category\":\"feedback\",\"text\":\"설정 화면이 안 보여.\"}"
	g.expectFeedback(reg, key, base, first, "설정 화면이 안 보여.", false)
	turn("방금 말한 문제를 신고해 줘.", args, changeCommitted)
	g.check()
	g.receipt(root, first)
	g.expect(root, 5, "commit\n", "cat-file", "-t", first)
	retry := func(text string) object {
		n++
		observer.send(object{"type": "feedback_submit", "request_id": n, "intent_id": key, "text": text})
		result := readBaseFixture(observer, "feedback_submit_reply")
		f.noCreate()
		return result
	}
	if retry("방금 말한 문제를 신고해 줘.")["result"] != changeCommitted {
		t.Fatal("retry")
	}
	if retry("Report another problem.")["reason"] != "conflict" {
		t.Fatal("conflicting content")
	}
	for _, failure := range []object{nil, {"status": "incomplete"}, textTerminal(feedbackChangeCall(), feedbackChangeCall())} {
		n++
		observer.send(object{"type": "feedback_submit", "request_id": n, "intent_id": newConversationID(), "text": "Report the blank panel."})
		request()
		replies <- failure
		if r := readBaseFixture(observer, "feedback_submit_reply"); r["reason"] != "unavailable" || r["request_id"] != float64(n) {
			t.Fatal(r)
		}
	}
	key = newConversationID()
	if oversized := turn("Report this.", "{\"action\":\"add\",\"category\":\"feedback\",\"text\":\""+strings.Repeat("x", 3000)+"\"}", "error"); oversized["reason"] != "too_large" {
		t.Fatal(oversized)
	}
	key = newConversationID()
	turn("Report a problem and sync it.", "{}", "needs_observation")
	g.check()
	g.expect(root, 1, "commit\n", "cat-file", "-t", first)
	g.expectFeedback(reg, key, first, next, "The window is blank.", true)
	g.tip(root, "main", next, 9)
	g.clean(root, 4)
	g.origin(root, dest, 6)
	g.expect(root, 1, "", "merge-base", "--is-ancestor", next, base).result.exitCode = 1
	g.expect(root, 1, "", "merge-base", "--is-ancestor", base, next)
	g.receipt(root, next)
	saved := turn("The window is blank.", `{"action":"add","category":"feedback","text":"The window is blank.","sync_after_save":true}`, changeCommitted)
	if saved["sync_status"] != "pushed" || retry("The window is blank.")["sync_status"] != "pushed" ||
		reg.Sources[0].baseline.Load().commit != next {
		t.Fatal("clarified transfer or replay", saved)
	}
	g.check()
	g.expect(root, 3, "commit\n", "cat-file", "-t", next)
	observer.send(object{"type": "feedback_list", "request_id": 30, "limit": 50})
	if len(readBaseFixture(observer, "feedback_list_reply")["items"].([]any)) != 0 {
		t.Fatal("wrong count")
	}
	key = newConversationID()
	if r := retry(strings.Repeat("x", activityTextArgumentLimit+1)); r["reason"] != "too_large" {
		t.Fatal(r)
	}
	key = newConversationID()
	turn("Report a problem.", "{}", "needs_observation")
	n++
	observer.send(object{"type": "feedback_submit", "request_id": n, "intent_id": key, "text": "Blank page."})
	if r := request(); len(r.messages) != 3 || r.messages[0] != (textMessage{"user", "Report a problem."}) || r.messages[1].Role != "assistant" {
		t.Fatal("missing clarification")
	}
	observer.send(object{"type": "feedback_submit", "request_id": 40, "intent_id": newConversationID(), "title": "Another report", "observation": "No audio."})
	if r := readBaseFixture(observer, "feedback_submit_reply"); r["result"] != "saved" {
		t.Fatal(r)
	}
	item := feedbackChangeCall()
	item["arguments"] = `{"action":"add","category":"feedback","text":"Blank page."}`
	replies <- textTerminal(item)
	if r := readBaseFixture(observer, "feedback_submit_reply"); r["reason"] != "unavailable" {
		t.Fatal(r)
	}
	observer.send(object{"type": "feedback_status", "request_id": 41, "intent_id": key})
	if r := readBaseFixture(observer, "feedback_status_reply"); r["result"] != "unknown" {
		t.Fatal(r)
	}
	if calls.Load() != 10 {
		t.Fatal("unexpected inference count", calls.Load())
	}
}

// Exercise the real reservation and model path. At publication, require
// exactly the requested local saves and reject any inherited sync request.
// TestFeedbackConversationalText checks commit requests, retries and transfer.
func clarificationPrimary(t *testing.T, want int32) func(*serviceConfig) {
	t.Helper()
	ref := maintenancePin(t)
	var saves atomic.Int32
	t.Cleanup(func() {
		if got := saves.Load(); got != want {
			t.Errorf("Primary saves = %d, want %d", got, want)
		}
	})
	return func(c *serviceConfig) {
		c.fixtureMemory = ref.source.registry
		c.feedbackCommit = func(j feedbackJob, ctx context.Context) object {
			saves.Add(1)
			edit, ok := parseMemoryEdit(j.arguments)
			if !ok || edit.Action != "add" || edit.Category != "feedback" || edit.Text != "Blank page." || edit.SyncAfterSave || j.change.source != ref.source || !j.eligible() || ctx.Err() != nil {
				t.Error("unexpected feedback publication")
			}
			j.change.noCandidate = false
			return object{"result": changeCommitted}
		}
	}
}

func TestFeedbackRetiredBeforeOpenAIWrite(t *testing.T) {
	primary := clarificationPrimary(t, 0)
	provider := newSetupFixture(t, setupFixtureOptions{})
	dir := t.TempDir()
	f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) {
		primary(c)
		c.feedbackDir = dir
		c.textModel = func(ctx context.Context, r textRequest) (object, error) {
			if len(r.messages) == 1 {
				item := feedbackChangeCall()
				item["arguments"] = "{}"
				return textTerminal(item), nil
			}
			return provider.setup.openAIText(ctx, r)
		}
	})
	p := feedbackClient(t, f.ln)
	key := newConversationID()
	p.send(object{"type": "feedback_submit", "request_id": 2, "intent_id": key, "text": "Record and sync a report."})
	if r := readBaseFixture(p, "feedback_submit_reply"); r["result"] != "needs_observation" {
		t.Fatal(r)
	}
	p.send(object{"type": "feedback_submit", "request_id": 3, "intent_id": key, "text": "Blank page."})
	provider.watch(provider.peers)
	session := provider.wsCommand("session.update")["session"]
	p.send(object{"type": "feedback_submit", "request_id": 4, "intent_id": newConversationID(), "title": "Separate", "observation": "No audio."})
	if r := readBaseFixture(p, "feedback_submit_reply"); r["result"] != "saved" {
		t.Fatal(r)
	}
	provider.provider(object{"type": "session.updated", "session": session})
	select {
	case _, ok := <-provider.commands:
		if ok {
			t.Fatal("retired clarification sent after form")
		}
	case <-provider.ctx.Done():
		t.Fatal("provider did not disconnect")
	}
	if r := readBaseFixture(p, "feedback_submit_reply"); r["reason"] != "unavailable" {
		t.Fatal(r)
	}
}

func TestFeedbackContinueReportScope(t *testing.T) {
	for _, raw := range []string{`{"continue_report":false}`, `{"continue_report":"true"}`, `{"continue_report":true,"sync_after_save":true}`, `{"action":"add","category":"feedback","text":"Blank page.","continue_report":true}`} {
		if _, _, ok := parseReport([]byte(raw), true); ok {
			t.Fatal(raw)
		}
	}
	if _, _, ok := parseReport([]byte(`{"continue_report":true}`), false); ok {
		t.Fatal("continuation outside clarification")
	}
}

func TestFeedbackReplacementClarification(t *testing.T) {
	const original = "Record and synchronize my original report."
	const replacement = "Instead, record a different problem locally."
	const amendment = "It happened after launch."
	const question = "What did you observe for your pending problem report?"
	const answer = "Blank page."
	for _, name := range []string{"grok", "openai"} {
		t.Run(name, func(t *testing.T) {
			primary := clarificationPrimary(t, 1)
			provider := newSetupFixture(t, setupFixtureOptions{})
			want := []textMessage{{"user", replacement}, {"assistant", question}, {"user", amendment}, {"assistant", question}, {"user", answer}}
			grok := grokTextFixture(func(r *http.Request) (*http.Response, error) {
				var body object
				if json.NewDecoder(r.Body).Decode(&body) != nil {
					return nil, errTextInvalid
				}
				var got []textMessage
				for _, m := range body["input"].([]any)[1:] {
					msg := m.(object)
					got = append(got, textMessage{msg["role"].(string), msg["content"].(string)})
				}
				if !slices.Equal(got, want) {
					t.Error("Grok replacement history", got)
				}
				b, _ := json.Marshal(textTerminal(feedbackChangeCall()))
				return peerResponse(200, string(b)), nil
			}).config.textModel
			dir := t.TempDir()
			f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) {
				primary(c)
				c.feedbackDir = dir
				c.textModel = func(ctx context.Context, r textRequest) (object, error) {
					if msg := r.messages[len(r.messages)-1].Text; msg != answer {
						item := feedbackChangeCall()
						item["arguments"] = "{}"
						if msg == amendment {
							item["arguments"] = `{"continue_report":true}`
						}
						return textTerminal(item), nil
					}
					if name == "grok" {
						return grok(ctx, r)
					}
					return provider.setup.openAIText(ctx, r)
				}
			})
			p := feedbackClient(t, f.ln)
			key := newConversationID()
			// Without retirement these replacements exhaust the 16-message limit.
			messages := append(slices.Repeat([]string{original}, 8), replacement, amendment, answer)
			for i, msg := range messages {
				p.send(object{"type": "feedback_submit", "request_id": i + 2, "intent_id": key, "text": msg})
				if msg != answer {
					if r := readBaseFixture(p, "feedback_submit_reply"); r["result"] != "needs_observation" {
						t.Fatal(r)
					}
				}
			}
			if name == "openai" {
				provider.watch(provider.peers)
				session := provider.wsCommand("session.update")["session"]
				provider.provider(object{"type": "session.updated", "session": session})
				req := provider.wsCommand("response.create")["response"].(object)
				var got []textMessage
				for _, m := range req["input"].([]any) {
					msg := m.(object)
					got = append(got, textMessage{msg["role"].(string), msg["content"].([]any)[0].(object)["text"].(string)})
				}
				if !slices.Equal(got, want) {
					t.Error("OpenAI replacement history", got)
				}
				provider.provider(object{"type": "response.created", "response": object{"id": "response", "metadata": req["metadata"]}})
				response := textTerminal(feedbackChangeCall())
				response["metadata"] = req["metadata"]
				provider.provider(object{"type": "response.done", "response": response})
			}
			if r := readBaseFixture(p, "feedback_submit_reply"); r["result"] != changeCommitted || r["sync_status"] != nil {
				t.Fatal(r)
			}
		})
	}
}

func TestFeedbackClarificationScope(t *testing.T) {
	const original = "Record a problem and synchronize it."
	const reference = "Record a problem with the second page locally. I will describe the symptom."
	const question = "What did you observe for your pending problem report?"
	for _, tc := range []struct {
		name, answer    string
		newIntent, save bool
	}{
		{"cancel", "Cancel the report.", false, false},
		{"new-observation", "Record what I just described locally.", false, true},
		{"reference", "It was blank.", false, true},
		{"withdraw-sync", "Blank page. Save locally only.", false, true},
		{"replace", "Instead, record a different problem locally. Blank page.", false, true},
		{"unrelated", "What is the weather?", false, false},
		{"new-intent", "Record the blank page.", true, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var wantSaves int32
			if tc.save {
				wantSaves = 1
			}
			primary := clarificationPrimary(t, wantSaves)
			requests := make(chan []textMessage, 4)
			dir := t.TempDir()
			f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) {
				primary(c)
				c.feedbackDir = dir
				c.textModel = func(_ context.Context, r textRequest) (object, error) {
					requests <- r.messages
					msg := r.messages[len(r.messages)-1].Text
					item := feedbackChangeCall()
					switch msg {
					case "Don't synchronize.":
						item["arguments"] = `{"continue_report":true}`
					case original, reference:
						item["arguments"] = "{}"
					case tc.answer:
						if !tc.save {
							return textTerminal(textAnswer()), nil
						}
					default:
						return textTerminal(textAnswer()), nil
					}
					return textTerminal(item), nil
				}
			})
			p := feedbackClient(t, f.ln)
			key := newConversationID()
			n := 1
			send := func(text, want string, prior ...textMessage) {
				t.Helper()
				n++
				p.send(object{"type": "feedback_submit", "request_id": n, "intent_id": key, "text": text})
				if result := readBaseFixture(p, "feedback_submit_reply"); result["result"] != want || result["sync_status"] != nil {
					t.Fatal(result)
				}
				select {
				case got := <-requests:
					if !slices.Equal(got, append(prior, textMessage{"user", text})) {
						t.Fatal(got)
					}
				default:
					t.Fatal("missing model request")
				}
			}
			send(original, "needs_observation")
			prior := []textMessage{{"user", original}, {"assistant", question}}
			if tc.newIntent {
				key = newConversationID()
				prior = nil
			}
			if tc.name == "reference" {
				const latest = "Cancel that report. Separately, I opened the home page and then the settings page."
				send(latest, "ignored", prior...)
				key = newConversationID()
				prior = []textMessage{{"user", latest}}
				send(reference, "needs_observation", prior...)
				prior = append(prior, textMessage{"user", reference}, textMessage{"assistant", question})
			}
			if tc.name == "new-observation" {
				const latest = "Cancel that report. Separately, the page is blank."
				send(latest, "ignored", prior...)
				key = newConversationID()
				prior = []textMessage{{"user", latest}}
			}
			if tc.name == "withdraw-sync" {
				send("Don't synchronize.", "needs_observation", prior...)
				prior = append(prior, textMessage{"user", "Don't synchronize."}, textMessage{"assistant", question})
			}
			result := "ignored"
			if tc.save {
				result = changeCommitted
			}
			send(tc.answer, result, prior...)
			key = newConversationID()
			if tc.save {
				send("Next turn.", "ignored")
			} else {
				send("Next turn.", "ignored", textMessage{"user", tc.answer})
			}
		})
	}
}

func TestFeedbackClarificationLimits(t *testing.T) {
	// Observe the real Grok envelope size. The same user messages then fill
	// its request exactly, exceeding the larger OpenAI envelope.
	for _, mode := range []string{"raw", "count", "grok", "openai", "ambiguous"} {
		t.Run(mode, func(t *testing.T) {
			primary := clarificationPrimary(t, 0)
			provider := newSetupFixture(t, setupFixtureOptions{})
			sizes := make(chan int, 4)
			sentSize := func() int {
				t.Helper()
				select {
				case size := <-sizes:
					return size
				default:
					t.Fatal("missing Grok request")
					return 0
				}
			}
			grok := grokTextFixture(func(r *http.Request) (*http.Response, error) {
				var body object
				if json.NewDecoder(r.Body).Decode(&body) != nil {
					t.Error("invalid request")
				}
				messages := body["input"].([]any)
				if len(messages) != 4 || messages[0].(object)["role"] != "system" || messages[1].(object)["role"] != "user" || messages[2].(object)["role"] != "assistant" || messages[3].(object)["role"] != "user" {
					t.Error("wrong Grok clarification order")
				}
				sizes <- int(r.ContentLength)
				b, _ := json.Marshal(textTerminal(textAnswer()))
				return peerResponse(200, string(b)), nil
			}).config.textModel
			var calls atomic.Int32

			dir := t.TempDir()
			f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) {
				primary(c)
				c.feedbackDir = dir
				c.textModel = func(ctx context.Context, r textRequest) (object, error) {
					calls.Add(1)
					msg := r.messages[len(r.messages)-1].Text
					if msg == "Fresh." {
						if len(r.messages) != 1 {
							t.Error("rejected history survived")
						}
						return textTerminal(textAnswer()), nil
					}
					if strings.HasPrefix(msg, "Report") {
						item := feedbackChangeCall()
						item["arguments"] = "{}"
						if len(r.messages) > 1 && (mode == "count" || mode == "raw") {
							item["arguments"] = `{"continue_report":true}`
						}
						return textTerminal(item), nil
					}
					if msg == "x" {
						return grok(ctx, r)
					}
					switch mode {
					case "openai":
						return provider.setup.openAIText(ctx, r)
					case "grok":
						return grok(ctx, r)
					default:
						return nil, errTextInvalid
					}
				}
			})
			p := feedbackClient(t, f.ln)
			id := 1
			key := newConversationID()
			send := func(msg, want string) {
				t.Helper()
				id++
				p.send(object{"type": "feedback_submit", "request_id": id, "intent_id": key, "text": msg})
				r := readBaseFixture(p, "feedback_submit_reply")
				if r["result"] != want && !(r["result"] == "error" && r["reason"] == want) {
					t.Fatal(r)
				}
			}
			const prompt = "Report and sync. "
			switch mode {
			case "count", "raw":
				n, size := 9, 1
				if mode == "raw" {
					n, size = 2, 15000
				}
				for range n {
					send(prompt+strings.Repeat("a", size), "needs_observation")
				}
				send(strings.Repeat("x", 3000), "too_large")
				if calls.Load() != int32(n) {
					t.Fatal("oversize sent")
				}
			case "ambiguous":
				send(prompt, "needs_observation")
				send("Observation", "unavailable")
				if calls.Load() != 2 {
					t.Fatal("expected uncertain exchange")
				}
				return
			default:
				first := prompt + strings.Repeat("<", 6000)

				send(first, "needs_observation")
				send("x", "ignored")
				room := maxLine - sentSize() + 1
				boundary := strings.Repeat("<", room/6) + strings.Repeat("x", room%6)

				// Calibrate and exercise the boundary with identical fresh histories.
				p = feedbackClient(t, f.ln)
				key = newConversationID()
				send(first, "needs_observation")
				if mode == "grok" {
					send(boundary, "ignored")
					if sentSize() != maxLine {
						t.Fatal("wrong Grok boundary")
					}
				} else {
					send(boundary, "too_large")
				}
				p = feedbackClient(t, f.ln)
				key = newConversationID()
				send(first, "needs_observation")
				send(strings.Repeat("<", 6000), "too_large")
				if len(sizes) != 0 {
					t.Fatal("oversized Grok request sent")
				}
				provider.expectCounts(0, 0, 0)
			}
			send("Fresh.", "ignored")
			p.send(object{"type": "feedback_submit", "request_id": 100, "intent_id": newConversationID(), "title": "New report", "observation": "Blank page."})
			if r := readBaseFixture(p, "feedback_submit_reply"); r["result"] != "saved" {
				t.Fatal(r)
			}
		})
	}
}

func TestFeedbackFormDuringPrimarySync(t *testing.T) {
	reg := maintenancePin(t).source.registry
	dir := t.TempDir()
	f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) { c.fixtureMemory = reg; c.feedbackDir = dir })
	p := feedbackClient(t, f.ln)
	db, err := reg.Sources[0].lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	p.send(object{"type": "feedback_submit", "request_id": 2, "intent_id": newConversationID(), "title": "Display", "observation": "Blank page."})
	if got := readBaseFixture(p, "feedback_submit_reply"); got["result"] != "saved" {
		t.Fatal(got)
	}
}

func primaryTextSubmit(p peer, key string, id int) object {
	p.send(object{"type": "feedback_submit", "request_id": id, "intent_id": key, "text": "Record the blank page."})
	return readBaseFixture(p, "feedback_submit_reply")
}

func TestFeedbackBoundReceiptDuringSync(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	reg := g.primary(base)
	// Load the service separately so its receipt reader competes for the
	// same checkout journal through an independent registration.
	service := g.openSources(reg.Path(), map[string]string{reg.Sources[0].ID: base})
	p, key := feedbackPeerForRegistry(t, service), newConversationID()
	root := reg.Sources[0].Root
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	g.expectFeedback(service, key, base, next, "Blank page.", false)
	if got := primaryTextSubmit(p, key, 2); got["result"] != changeCommitted {
		t.Fatal(got)
	}
	g.check()
	db, err := reg.Sources[0].lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	host := [32]byte{1}
	id := memoryDigest("explicit-memory", "feedback-text", memoryDigest(hex.EncodeToString(host[:]), key))
	receipt, err := readCandidate(db, id)
	if err != nil || !receipt.Published || receipt.Commit != next || receipt.TextDigest == "" || receipt.Repository != reg.Sources[0].repositoryKey("") || receipt.Branch != "main" {
		t.Fatal("missing bound receipt", err)
	}
	g.expect(root, 1, "commit\n", "cat-file", "-t", next)
	p.send(object{"type": "feedback_status", "request_id": 3, "intent_id": key})
	form := newConversationID()
	p.send(object{"type": "feedback_submit", "request_id": 4, "intent_id": form, "title": "Problem", "observation": "Blank."})
	replies := make([]object, 2)
	for i := range replies {
		line, err := readLine(p.r)
		if err != nil {
			t.Fatalf("read reply %d after %v: %v", i+1, replies[:i], err)
		}
		if err := json.Unmarshal(line, &replies[i]); err != nil {
			t.Fatal(err)
		}
	}
	if !boundReceiptReplies(replies) {
		t.Fatalf("want status 3 unavailable and submit 4 saved, got %v", replies)
	}
	// The next reply on this connection must confirm the saved form.
	// A queued duplicate of either reply above cannot be skipped.
	p.send(object{"type": "feedback_status", "request_id": 5, "intent_id": form})
	if got := p.read("feedback_status_reply"); got["request_id"] != float64(5) || got["result"] != "saved" {
		t.Fatalf("want form status 5 saved, got %v", got)
	}
}

func TestFeedbackUnreadableJournal(t *testing.T) {
	g := newGitRequests(t)
	base := strings.Repeat("a", 40)
	reg := g.primary(base)
	g.expect(reg.Sources[0].Root, 3, "commit\n", "cat-file", "-t", base)
	p, key := feedbackPeerForRegistry(t, reg), newConversationID()
	src := reg.Sources[0]
	path := filepath.Join(src.common, pendingName+".lock")
	db, err := src.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}
	original, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, path, "not a readable journal")
	if got := primaryTextSubmit(p, key, 2); got["reason"] != "unavailable" {
		t.Error(got)
	}
	if err := os.WriteFile(path, original, 0600); err != nil {
		t.Fatal(err)
	}
	p.send(object{"type": "feedback_status", "request_id": 3, "intent_id": key})
	if got := readBaseFixture(p, "feedback_status_reply"); got["reason"] != "unavailable" {
		t.Error(got)
	}
	if got := primaryTextSubmit(p, key, 4); got["reason"] != "unavailable" || src.baseline.Load().commit != base {
		t.Fatal(got)
	}
}

func TestFeedbackPushFailure(t *testing.T) {
	const refspec = "abc:refs/heads/main"
	push := &memoryPush{feedbackRefspec: refspec}
	for _, output := range []string{"", "!\tabc:refs/heads/other\t[rejected] (stale info)\n", "!\t" + refspec + "\t[remote failure] (remote failed to report status)\n"} {
		if push.failure([]byte(output), errMemory) != errPushUnknown {
			t.Fatal("unconfirmed rejection", output)
		}
	}
	if push.failure([]byte("!\t"+refspec+"\t[rejected] (fetch first)\n"), errMemory) != errMemory {
		t.Fatal("confirmed rejection")
	}
}

func TestFeedbackUnwritableSyncReceipt(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	reg := g.primary(base)
	root := reg.Sources[0].Root
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	p := &voiceAttachment{attachment: &attachment{}, feedback: &feedbackSession{revoked: make(chan struct{})}}
	j := feedbackJob{registry: reg, peer: p, intent: feedbackIntent{id: newConversationID()}}
	m := reg.lookup("").changeJob("feedback-text", memoryDigest("host", j.intent.id))
	m.textDigest = memoryDigest("Report the blank page and sync it.")
	m.syncReceipt = "unknown"
	e, ok := parseMemoryEdit(`{"action":"add","category":"feedback","text":"Blank page.","sync_after_save":true}`)
	g.publication(m, memoryEdit{Action: "add", Text: "Blank page.", Category: "feedback", SyncAfterSave: true}, gitDocument{}, gitDocument{"memories/" + m.id + ".md", strings.Repeat("1", 40), feedbackHeader + "Blank page.\n"}, next, "")
	g.receipt(root, next)
	if !ok || m.applyEdit(t.Context(), e) != changeCommitted || m.dispatched == "" {
		t.Fatal("missing local commit")
	}
	path := filepath.Join(m.source.common, pendingName+".lock")
	db, err := bolt.Open(path, 0600, &bolt.Options{ReadOnly: true, Timeout: time.Second})
	if err != nil {
		t.Fatal(err)
	}
	blocked := m.syncDirection(t.Context(), "sync", m.dispatched)
	status := m.recordFeedbackSync(db, m.dispatched, "sync_failed")
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}
	binding := m.textDigest + memoryDigest(m.repository, m.source.Branch)
	got := j.primaryReceipt(t.Context(), "host", binding)
	if blocked != "unknown" || status != "unknown" || got["result"] != changeCommitted || got["sync_status"] != status {
		t.Fatal(blocked, status, got)
	}
	if m.source.baseline.Load().commit != next {
		t.Fatal("unexpected publication")
	}
}

func feedbackReceiver(t *testing.T, remote, mode string) {
	t.Helper()
	hooks := t.TempDir()
	memoryGit(t, remote, "config", "core.hooksPath", filepath.ToSlash(hooks))
	hook, script := "pre-receive", "#!/bin/sh\necho received >> attempts\nexit 1\n"
	if mode == "lost" {
		// The ref has moved but receive-pack has not acknowledged the push.
		hook, script = "post-receive", `#!/bin/sh
echo received >> attempts
for i in 1 2 3 4 5 6 7 8 9 10; do
    if test -f release; then touch done; exit 0; fi
    sleep 1
done
exit 1
`
	}
	if err := os.WriteFile(filepath.Join(hooks, hook), []byte(script), 0700); err != nil {
		t.Fatal(err)
	}
}

func (g *gitRequests) feedbackPush(j *memoryJob, local string, canceled bool) func() {
	const dest = "https://example.invalid/feedback"
	root, base := j.source.Root, j.base
	e := memoryEdit{Action: "add", Category: "feedback", Text: "Blank page.", SyncAfterSave: true}
	note := gitDocument{"memories/" + j.id + ".md", strings.Repeat("1", 40), feedbackHeader + e.Text + "\n"}
	g.publication(j, e, gitDocument{}, note, local, "")
	g.tip(root, "main", local, 5)
	g.clean(root, 2)
	g.origin(root, dest, 4)
	g.expect(root, 1, "", "merge-base", "--is-ancestor", local, base).result.exitCode = 1
	g.expect(root, 1, "", "merge-base", "--is-ancestor", base, local)
	var push gitTransfer
	if !canceled {
		g.tip(root, "main", local, 3)
		g.clean(root, 1)
		g.origin(root, dest, 1)
		spec := local + ":refs/heads/main"
		push = gitTransfer{args: []string{"push", "--porcelain", "--no-follow-tags", "--recurse-submodules=no", "--", dest, spec}, output: "!\t" + spec + "\t[remote rejected] (pre-receive hook declined)\n", exitCode: 1}
	}
	return g.transfers(j.source, listOrigin(dest, base), fetchOrigin(dest, base), push)
}

func TestFeedbackPushReceipt(t *testing.T) {
	parallelGitTest(t)
	for _, mode := range []string{"before-start", "rejected", "lost", "contended"} {
		t.Run(mode, func(t *testing.T) {
			var reg *memoryRegistry
			var remote string
			var g *gitRequests
			local := strings.Repeat("b", 40)
			if mode == "lost" || mode == "rejected" {
				reg, remote = changeFixture(t)
				feedbackReceiver(t, remote, mode)
			} else {
				g = newGitRequests(t)
				base := strings.Repeat("a", 40)
				reg = g.primary(base)
				g.expect(reg.Sources[0].Root, 1, "commit\n", "cat-file", "-t", base)
			}
			src := reg.Sources[0]
			ctx, cancel := context.WithCancel(t.Context())
			defer cancel()
			dispatches := 0
			committed := false
			var unlock func() error
			src.primary.checkpoint = func(step string) {
				if step == "sync-returned" && mode == "contended" {
					db, err := src.lockRecovery()
					if err != nil {
						t.Fatal(err)
					}
					unlock = db.Close
				}
				if step == "committed" {
					committed = true
				}
				if committed && step == "dispatch" {
					dispatches++
					if mode == "before-start" {
						cancel()
					}
				}
			}
			p := &voiceAttachment{attachment: &attachment{}, feedback: &feedbackSession{revoked: make(chan struct{})}}
			j := feedbackJob{registry: reg, peer: p, intent: feedbackIntent{id: newConversationID()}, candidate: &feedbackCandidate{}, request: object{"type": "feedback_submit"}}
			j.fields.TextDigest = memoryDigest("Report the blank page and sync it.")
			j.arguments = `{"action":"add","category":"feedback","text":"Blank page.","sync_after_save":true}`
			store := feedbackStore{dir: t.TempDir()}
			if err := store.open(); err != nil {
				t.Fatal(err)
			}
			defer store.close()
			if r := j.primaryReceipt(ctx, "host", ""); r != nil || j.change == nil {
				t.Fatal(r)
			}
			if _, err := store.primaryBinding(j.intent.id, j.change); err != nil {
				t.Fatal(err)
			}
			want, remoteCount := "sync_failed", "1"
			waitFile := func(name string) {
				t.Helper()
				deadline := time.Now().Add(8 * time.Second)
				for {
					if _, err := os.Stat(filepath.Join(remote, name)); err == nil {
						return
					}
					if time.Now().After(deadline) {
						t.Fatal("missing receiver signal", name)
					}
					time.Sleep(10 * time.Millisecond)
				}
			}
			var result object
			if mode == "lost" {
				want, remoteCount = "unknown", "2"
				response := make(chan object, 1)
				go func() { response <- j.commitText(ctx) }()
				waitFile("attempts")
				cancel()
				result = <-response
				memoryWrite(t, filepath.Join(remote, "release"), "")
				waitFile("done")
			} else {
				var done func()
				if g != nil {
					done = g.feedbackPush(j.change, local, mode == "before-start")
				}
				result = j.commitText(ctx)
				if g != nil {
					done()
					if src.baseline.Load().commit != local {
						t.Fatal("missing local feedback")
					}
				}
			}
			check := func(r object) {
				t.Helper()
				if r["result"] != changeCommitted || r["sync_status"] != want {
					t.Error(mode, r)
				}
			}
			check(result)
			if mode == "contended" && (unlock == nil || unlock() != nil) {
				t.Fatal("missing checkout contention")
			}
			for _, kind := range []string{"feedback_status", "feedback_submit"} {
				j.request = object{"type": kind}
				if kind == "feedback_status" {
					j.candidate = nil
				} else {
					j.candidate = &feedbackCandidate{}
				}
				if r := j.resolve(&store); r != nil || j.binding == "" {
					t.Fatal(r)
				}
				if g != nil {
					g.expect(src.Root, 1, "commit\n", "cat-file", "-t", local)
					g.tip(src.Root, "main", local, 2)
					g.expect(src.Root, 1, "", "merge-base", "--is-ancestor", local, local)
				}
				check(j.primaryReceipt(t.Context(), "host", j.binding))
			}
			if dispatches != 1 {
				t.Fatal("unexpected dispatch count", dispatches)
			}
			if g != nil {
				return
			}
			if memoryGit(t, src.Root, "rev-list", "--count", "main") != "2" || memoryGit(t, remote, "rev-list", "--count", "main") != remoteCount {
				t.Fatal("unexpected publication or transfer", dispatches)
			}
			b, err := os.ReadFile(filepath.Join(remote, "attempts"))
			if err != nil || strings.TrimSpace(string(b)) != "received" {
				t.Fatal("unexpected receiver count", err)
			}
		})
	}
}

func TestFeedbackDisconnectedReceipt(t *testing.T) {
	g := newGitRequests(t)
	base, local := strings.Repeat("a", 40), strings.Repeat("b", 40)
	reg := g.primary(base)
	root := reg.Sources[0].Root
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	done := make(chan struct{})
	p := &voiceAttachment{attachment: &attachment{}, connectionDone: done, feedback: &feedbackSession{revoked: make(chan struct{})}}
	j := feedbackJob{registry: reg, peer: p, intent: feedbackIntent{id: newConversationID()}}
	m := reg.lookup("").changeJob("feedback-text", memoryDigest("host", j.intent.id))
	m.textDigest = memoryDigest("observation")
	g.publication(m, memoryEdit{Action: "add", Text: "Blue boat"}, gitDocument{}, gitDocument{"memories/" + m.id + ".md", strings.Repeat("1", 40), "Blue boat\n"}, local, "")
	g.receipt(root, local)
	if got := m.executeChange(t.Context(), addNote); got["status"] != changeCommitted {
		t.Fatal(got)
	}
	binding := m.textDigest + memoryDigest(m.repository, m.source.Branch)
	if got := j.primaryReceipt(t.Context(), "host", binding); got["result"] != changeCommitted {
		t.Fatal(got)
	}
	ctx, cancel := j.primaryContext(t.Context())
	defer cancel()
	if _, ok := ctx.Deadline(); !ok {
		t.Fatal("receipt has no deadline")
	}
	close(done)
	select {
	case <-ctx.Done():
	case <-time.After(2 * time.Second):
		t.Fatal("receipt survived its connection")
	}
	if got := j.primaryReceipt(t.Context(), "host", binding); got["reason"] != "unavailable" {
		t.Fatal("disconnected receipt continued", got)
	}
}

func TestFeedbackPrimaryRejected(t *testing.T) {
	for _, mode := range []string{"dirty", "busy"} {
		t.Run(mode, func(t *testing.T) { checkRejectedPrimary(t, mode) })
	}
}

func feedbackPeerForRegistry(t *testing.T, r *memoryRegistry) peer {
	t.Helper()
	f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) {
		c.fixtureMemory = r
		c.feedbackDir = t.TempDir()
		c.textModel = func(context.Context, textRequest) (object, error) { return textTerminal(feedbackChangeCall()), nil }
	})
	return feedbackClient(t, f.ln)
}

func checkRejectedPrimary(t *testing.T, mode string) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	reg := g.primary(base)
	primary := reg.Sources[0]
	p, key := feedbackPeerForRegistry(t, reg), newConversationID()
	root := primary.Root
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	func() {
		if mode == "dirty" {
			memoryWrite(t, filepath.Join(root, "guide.md"), "operator edit")
			defer memoryWrite(t, filepath.Join(root, "guide.md"), initialGuide)
			host := [32]byte{1}
			id := memoryDigest("explicit-memory", "feedback-text", memoryDigest(hex.EncodeToString(host[:]), key))
			g.tip(root, "main", base, 1)
			g.expect(root, 1, "", "ls-tree", "-z", base, "--", "memories/"+id+".md")
			g.expect(root, 1, "refs/heads/main\n", "symbolic-ref", "--quiet", "HEAD")
			g.expect(root, 1, " M guide.md\n", "status", "--porcelain=v1", "--untracked-files=normal", "--ignore-submodules=none")
		} else {
			db, err := primary.lockRecovery()
			if err != nil {
				t.Fatal(err)
			}
			defer db.Close()
		}
		if got := primaryTextSubmit(p, key, 2); got["reason"] != "not_found" {
			t.Error(got)
		}
	}()
	p.send(object{"type": "feedback_status", "request_id": 3, "intent_id": key})
	if got := readBaseFixture(p, "feedback_status_reply"); got["reason"] != "not_found" {
		t.Error(got)
	}
	if got := primaryTextSubmit(p, key, 4); got["reason"] != "not_found" {
		t.Error(got)
	}
	g.check()
	fresh := newConversationID()
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	g.expectFeedback(reg, fresh, base, next, "Blank page.", false)
	if got := primaryTextSubmit(p, fresh, 5); got["result"] != changeCommitted || primary.baseline.Load().commit != next {
		t.Fatal(got)
	}
}

func TestFeedbackPrimaryHistory(t *testing.T) {
	g := newGitRequests(t)
	base, local, tip := strings.Repeat("a", 40), strings.Repeat("b", 40), strings.Repeat("c", 40)
	r := g.primary(base)
	root := r.Sources[0].Root
	p, key := feedbackPeerForRegistry(t, r), newConversationID()
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	g.expectFeedback(r, key, base, local, "Blank page.", false)
	if got := primaryTextSubmit(p, key, 2); got["result"] != changeCommitted {
		t.Fatal(got)
	}
	check := func(id int, confirmed bool) {
		t.Helper()
		g.check()
		g.expect(root, 2, "commit\n", "cat-file", "-t", local)
		if confirmed {
			g.tip(root, "main", tip, 4)
			g.expect(root, 2, "", "merge-base", "--is-ancestor", local, tip)
		} else {
			g.tip(root, "main", base, 2)
			g.expect(root, 2, "", "merge-base", "--is-ancestor", local, base).result.exitCode = 1
		}
		p.send(object{"type": "feedback_status", "request_id": id, "intent_id": key})
		for _, got := range []object{readBaseFixture(p, "feedback_status_reply"), primaryTextSubmit(p, key, id+1)} {
			if confirmed && got["result"] != changeCommitted || !confirmed && got["reason"] != "unavailable" {
				t.Error(got)
			}
		}
	}
	check(3, true)
	check(5, false)
	check(7, true)
	if r.Sources[0].baseline.Load().commit != local {
		t.Fatal("replayed save or sync")
	}
}

func TestFeedbackPrimaryPartialReplay(t *testing.T) {
	base, local := strings.Repeat("a", 40), strings.Repeat("b", 40)
	primary := stationFiles(t, "personal", "red bench")
	primary.Kind, primary.Permission = "primary", "read_write"
	gitDirectory(t, primary)
	path := memoryConfig(t, primary)
	root := primary.Root
	dir, key := t.TempDir(), newConversationID()
	for _, phase := range []string{"save", "restart", "replacement"} {
		t.Run(phase, func(t *testing.T) {
			g := newGitRequests(t)
			var reg *memoryRegistry
			switch phase {
			case "save":
				reg = g.openSources(path, map[string]string{primary.ID: base})
				g.expect(root, 1, "commit\n", "cat-file", "-t", base)
				g.expectFeedback(reg, key, base, local, "Blank page.", true)
				g.tip(root, "main", local, 2)
				g.clean(root, 1)
				g.expect(root, 1, "", "remote", "get-url", "--all", "origin").result.exitCode = 2
				g.receipt(root, local)
			case "restart":
				reg = g.openSources(path, map[string]string{primary.ID: local})
				g.receipt(root, local)
				g.receipt(root, local)
			case "replacement":
				reg = g.primary(base)
				g.expect(reg.Sources[0].Root, 2, "commit\n", "cat-file", "-t", base)
			}
			var calls atomic.Int32
			f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) {
				c.fixtureMemory = reg
				c.feedbackDir = dir
				if phase != "restart" {
					c.textModel = func(context.Context, textRequest) (object, error) {
						calls.Add(1)
						item := feedbackChangeCall()
						item["arguments"] = `{"action":"add","category":"feedback","text":"Blank page.","sync_after_save":true}`
						return textTerminal(item), nil
					}
				}
			})
			p := feedbackClient(t, f.ln)
			p.send(object{"type": "feedback_submit", "request_id": 2, "intent_id": key, "text": "Record the blank page and sync it."})
			check := func(kind string) {
				t.Helper()
				r := readBaseFixture(p, kind)
				if phase == "replacement" {
					if r["reason"] != "unavailable" || calls.Load() != 0 {
						t.Fatal(r, calls.Load())
					}
					return
				}
				if r["result"] != changeCommitted || r["sync_status"] != "origin_unavailable" || r["record_id"] != nil {
					t.Fatal(r)
				}
			}
			check("feedback_submit_reply")
			p.send(object{"type": "feedback_status", "request_id": 3, "intent_id": key})
			check("feedback_status_reply")
			p.send(object{"type": "feedback_submit", "request_id": 4, "intent_id": key, "title": "Problem", "observation": "Blank page."})
			if r := readBaseFixture(p, "feedback_submit_reply"); r["reason"] != "conflict" {
				t.Fatal(r)
			}
			p.send(object{"type": "feedback_list", "request_id": 5, "limit": 10})
			if len(readBaseFixture(p, "feedback_list_reply")["items"].([]any)) != 0 {
				t.Fatal("Outbox write")
			}
		})
	}
}

func TestFeedbackOpenAITextWithoutVoice(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	reg := g.primary(base)
	root := reg.Sources[0].Root
	provider := newSetupFixture(t, setupFixtureOptions{})
	dir := t.TempDir()
	f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) {
		c.feedbackDir = dir
		c.fixtureMemory = reg
		c.clientPolicy = true
		c.textModel = func(ctx context.Context, r textRequest) (object, error) {
			if len(r.messages) == 1 && r.messages[0].Text == "Report a problem." {
				item := feedbackChangeCall()
				item["arguments"] = "{}"
				return textTerminal(item), nil
			}
			return provider.setup.openAIText(ctx, r)
		}
	})
	observer := feedbackClient(t, f.ln)
	key := newConversationID()
	g.expect(root, 2, "commit\n", "cat-file", "-t", base)
	g.expectFeedback(reg, key, base, next, "Blank page.", false)
	g.receipt(root, next)
	observer.send(object{"type": "feedback_submit", "request_id": 2, "intent_id": key, "text": "Report a problem."})
	if reply := readBaseFixture(observer, "feedback_submit_reply"); reply["result"] != "needs_observation" {
		t.Fatal(reply)
	}
	observer.send(object{"type": "feedback_submit", "request_id": 3, "intent_id": key, "text": "Blank page."})
	provider.watch(provider.peers)
	session := provider.wsCommand("session.update")["session"]
	provider.provider(object{"type": "session.updated", "session": session})
	req := provider.wsCommand("response.create")["response"].(object)
	if req["conversation"] != "none" || req["tools"].([]any)[0].(object)["name"] != "memory_change" || req["instructions"] != feedbackInstructions {
		t.Fatal("wrong text exchange")
	}
	messages := req["input"].([]any)
	want := []textMessage{{"user", "Report a problem."}, {"assistant", "What did you observe for your pending problem report?"}, {"user", "Blank page."}}
	if len(messages) != len(want) {
		t.Fatal(messages)
	}
	for i, msg := range want {
		got := messages[i].(object)
		if got["role"] != msg.Role || got["content"].([]any)[0].(object)["text"] != msg.Text {
			t.Fatal(got)
		}
	}
	provider.provider(object{"type": "response.created", "response": object{"id": "response", "metadata": req["metadata"]}})
	item := feedbackChangeCall()
	item["arguments"] = `{"action":"add","category":"feedback","text":"Blank page."}`
	response := textTerminal(item)
	response["metadata"] = req["metadata"]
	provider.provider(object{"type": "response.done", "response": response})
	r := readBaseFixture(observer, "feedback_submit_reply")
	if r["result"] != changeCommitted {
		t.Fatal(r)
	}
	observer.send(object{"type": "feedback_submit", "request_id": 4, "intent_id": key, "text": "Blank page."})
	if retry := readBaseFixture(observer, "feedback_submit_reply"); retry["result"] != changeCommitted {
		t.Fatal(retry)
	}
	provider.expectCounts(1, 1, 1)
}

func TestFeedbackGrokTextWithoutVoice(t *testing.T) {
	g := newGitRequests(t)
	base, next := strings.Repeat("a", 40), strings.Repeat("b", 40)
	reg := g.primary(base)
	root := reg.Sources[0].Root
	dir := t.TempDir()
	var calls atomic.Int32
	model := grokTextFixture(func(r *http.Request) (*http.Response, error) {
		calls.Add(1)
		var body object
		if json.NewDecoder(r.Body).Decode(&body) != nil || body["input"].([]any)[1].(object)["content"] != "Report the blank page." || body["tools"].([]any)[0].(object)["name"] != "memory_change" {
			t.Error("wrong text exchange")
		}
		item := feedbackChangeCall()
		item["arguments"] = `{"action":"add","category":"feedback","text":"Blank page."}`
		b, _ := json.Marshal(textTerminal(item))
		return peerResponse(200, string(b)), nil
	}).config.textModel
	f := newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) {
		c.feedbackDir = dir
		c.fixtureMemory = reg
		c.clientPolicy = true
		c.textModel = model
		c.respondsOnCommit = true
	})
	observer := feedbackClient(t, f.ln)
	key := newConversationID()
	g.expect(root, 1, "commit\n", "cat-file", "-t", base)
	g.expectFeedback(reg, key, base, next, "Blank page.", false)
	g.receipt(root, next)
	for n := 2; n <= 3; n++ {
		observer.send(object{"type": "feedback_submit", "request_id": n, "intent_id": key, "text": "Report the blank page."})
		if r := readBaseFixture(observer, "feedback_submit_reply"); r["result"] != changeCommitted {
			t.Fatal(r)
		}
	}
	if calls.Load() != 1 {
		t.Fatal("duplicate inference")
	}
}

func TestFeedbackHostDirectoryReplacement(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "host")
	if err := os.Mkdir(dir, 0700); err != nil {
		t.Fatal(err)
	}
	store := feedbackStore{dir: dir}
	if err := store.checkDirectory(); err != nil {
		t.Fatal(err)
	}
	if err := os.Rename(dir, dir+"-previous"); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(dir, 0700); err != nil {
		t.Fatal(err)
	}
	if store.checkDirectory() == nil {
		t.Fatal("replaced directory accepted")
	}
}

func TestFeedbackRetiredTextResult(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	var reply object
	p := &voiceAttachment{attachment: &attachment{send: func(m object) error { reply = m; return nil }}, feedback: &feedbackSession{revoked: make(chan struct{}), retired: make(chan struct{})}}
	s := &voiceService{ctx: ctx, events: make(chan any, 1), peers: map[*voiceAttachment]struct{}{p: {}}, feedbackJobs: make(chan feedbackJob, 1), config: serviceConfig{feedbackDir: t.TempDir()}}
	defer func() { cancel(); s.workers.Wait() }()
	id := feedbackIntent{id: newConversationID()}
	s.feedbackJobs <- feedbackJob{peer: p, retired: p.feedback.retired, intent: id, request: object{"type": "feedback_submit", "request_id": 1, "text": "Report the blank page."}}
	s.activitySelectionChanged()
	s.launch(s.runFeedback)
	select {
	case event := <-s.events:
		s.finishFeedbackResult(event.(feedbackResult))
	case <-ctx.Done():
		t.Fatal("missing private failure")
	}
	s.feedbackJobs <- feedbackJob{peer: p, request: object{"type": "feedback_status", "request_id": 2}, intent: id}
	select {
	case event := <-s.events:
		if result := event.(feedbackResult).message; result["result"] != "unknown" {
			t.Fatal(result)
		}
	case <-ctx.Done():
		t.Fatal("missing status")
	}
	if reply["reason"] != "unavailable" || reply["type"] != "feedback_submit_reply" || reply["request_id"] != 1 {
		t.Fatal(reply)
	}
}

func TestFeedbackRetiredDuringReplayLookup(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	var result object
	key := newConversationID()
	p := &voiceAttachment{attachment: &attachment{shared: true, send: func(m object) error { result = m; return nil }}, feedback: &feedbackSession{pendingText: key, revoked: make(chan struct{}), retired: make(chan struct{})}}
	p.hello = true
	s := &voiceService{ctx: ctx, events: make(chan any, 1), peers: map[*voiceAttachment]struct{}{p: {}}, feedbackJobs: make(chan feedbackJob, 2)}
	s.shared.Open()
	var calls atomic.Int32
	s.config.textModel = func(context.Context, textRequest) (object, error) {
		calls.Add(1)
		item := feedbackChangeCall()
		return textTerminal(item), nil
	}
	store := openFeedbackTest(t, t.TempDir())
	s.handleFeedback(p, object{"type": "feedback_submit", "intent_id": key, "request_id": 2, "text": "Blank page."})
	lookup := <-s.feedbackJobs
	s.handleFeedback(p, object{"type": "feedback_submit", "intent_id": newConversationID(), "request_id": 3, "title": "Another report", "observation": "No audio."})
	form := <-s.feedbackJobs
	s.finishFeedbackResult(lookup.reply(store.replayText(key, lookup.fields.TextDigest)))
	s.workers.Wait()
	if calls.Load() != 0 || result["reason"] != "unavailable" || result["request_id"] != 2 || len(s.feedbackCandidates) != 0 || len(s.feedbackJobs) != 0 {
		t.Fatal("retired answer reached inference", result)
	}
	if form.execute(store)["result"] != "saved" || store.lookup(key, false)["result"] != "unknown" {
		t.Fatal("wrong reservation")
	}
}

type feedbackOnlyConn struct {
	sharedFixtureConn
	revoked <-chan struct{}
}

func (p feedbackOnlyConn) PairingFeedbackEnrollment() ([32]byte, <-chan struct{}) {
	return [32]byte{9}, p.revoked
}

type feedbackOnlyListener struct {
	net.Listener
	revoked <-chan struct{}
}

func (l feedbackOnlyListener) Accept() (net.Conn, error) {
	c, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	return feedbackOnlyConn{sharedFixtureConn{Conn: c}, l.revoked}, nil
}

func TestFeedbackPairedWithoutDeviceID(t *testing.T) {
	dir := t.TempDir()
	revoked := make(chan struct{})
	f := newRealtimeFixtureWithConfig(t, func(l net.Listener) net.Listener { return feedbackOnlyListener{l, revoked} }, nil, func(c *serviceConfig) { c.feedbackDir = dir })
	first := feedbackClient(t, f.ln)
	observer := feedbackClient(t, f.ln)
	id := newConversationID()
	observer.send(object{"type": "feedback_submit", "request_id": 2, "intent_id": id, "title": "제목", "observation": "패널이 비어 있음."})
	r := readBaseFixture(observer, "feedback_submit_reply")
	if r["result"] != "saved" {
		t.Fatal(r)
	}
	first.send(object{"type": "feedback_status", "request_id": 2, "intent_id": id})
	if status := readBaseFixture(first, "feedback_status_reply"); status["result"] != "saved" || status["record_id"] != r["record_id"] {
		t.Fatal(status)
	}
	close(revoked)
	first.send(object{"type": "feedback_read", "request_id": 3, "record_id": r["record_id"]})
	if line, err := readLine(first.r); err == nil {
		t.Fatalf("revoked client received %s", line)
	}
}
