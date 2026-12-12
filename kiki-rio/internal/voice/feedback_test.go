package voice

import (
	"bufio"
	"bytes"
	"encoding/json"
	"net"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"
)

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
		Cases []struct {
			ID      string
			Message object
		} `json:"wire_cases"`
	}
	if err = json.Unmarshal(cases, &fixture); err != nil {
		t.Fatal(err)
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

func TestFeedbackSharedRestart(t *testing.T) {
	dir := t.TempDir()
	var op, id, original any
	run := func(t *testing.T) *realtimeFixture {
		return newRealtimeFixtureWithConfig(t, privateTaskFixtureListener, nil, func(c *serviceConfig) { c.feedbackDir = dir })
	}
	read := func(p peer) any {
		p.send(object{"type": "feedback_read", "request_id": 11, "record_id": id})
		return readBaseFixture(p, "feedback_read_reply")["markdown"]
	}
	t.Run("ordinary voice", func(t *testing.T) {
		f := run(t)
		p := feedbackClient(t, f.ln)
		p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
		p.reply(2)
		p.status(nil, false, false)
		p.send(object{"type": "start", "request_id": 3})
		op = p.reply(3)["operation_id"]
		p.status(op, false, false)
		p.read("conversation_event")
		f.watch(f.peers)
		pcm := testPCM(17, 41)
		sendTurn(p, op, 4, 1, pcm)
		f.commit(pcm)
		f.provider(f.committed("pilot-1"))
		f.provider(responseCreated("r1", f.responseCreate()))
		p.reply(5)
		f.provider(pilotFinal("pilot-1", "Report that the panel went blank."))
		f.provider(pilotFinal("pilot-1", "Report that the panel went blank."))
		reply := readBaseFixture(p, "feedback_voice_result")
		if reply["result"] != "saved" || reply["operation_id"] != op || reply["utterance_id"] != float64(1) {
			t.Fatal(reply)
		}
		id = reply["record_id"]
		other := feedbackClient(t, f.ln)
		original = read(other)
		if !strings.HasSuffix(original.(string), "the panel went blank.\n") {
			t.Fatal(original)
		}
		p.c.Close()
		other.send(object{"type": "feedback_list", "request_id": 12, "limit": 50})
		if len(readBaseFixture(other, "feedback_list_reply")["items"].([]any)) != 1 {
			t.Fatal("duplicate")
		}
	})
	if id == nil {
		t.FailNow()
	}
	t.Run("recover lost reply", func(t *testing.T) {
		p := feedbackClient(t, run(t).ln)
		p.send(object{"type": "feedback_status", "request_id": 2, "operation_id": op, "utterance_id": 1})
		if readBaseFixture(p, "feedback_status_reply")["record_id"] != id || read(p) != original {
			t.Fatal("restart changed original")
		}
	})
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
	submit("The settings panel went blank.", "ignored")
	submit("Rio suggested that I report a problem.", "ignored")
	submit("Report a problem.", "needs_observation")
	if _, err := os.Stat(filepath.Join(dir, "outbox.db")); !os.IsNotExist(err) {
		t.Fatal("reserved without facts")
	}
	p.send(restartRequest(10, ready))
	if readBaseFixture(p, "conversation_restart_reply")["result"] != "ok" {
		t.Fatal("restart")
	}
	submit("What happened was the screen went blank.", "ignored")
	submit("Report a problem", "needs_observation")
	id := submit("Observation: the screen went blank.", "saved")["record_id"]
	if submit("Report that the screen went blank.", "saved")["record_id"] != id {
		t.Fatal("duplicated report")
	}
	if submit("Report that something changed.", "error")["reason"] != "conflict" {
		t.Fatal("changed retry")
	}
	key = newConversationID()
	p.send(object{"type": "feedback_submit", "request_id": 20, "intent_id": key, "title": "Title", "observation": "A\r\nB\rC "})
	form := readBaseFixture(p, "feedback_submit_reply")
	p.send(object{"type": "feedback_read", "request_id": 21, "record_id": form["record_id"]})
	if !strings.HasSuffix(readBaseFixture(p, "feedback_read_reply")["markdown"].(string), "A\nB\nC \n") {
		t.Fatal("form bytes")
	}
	other := openFeedbackTest(t, t.TempDir())
	if other.lookup(key, false)["result"] != "unknown" || other.lookup(id.(string), true)["reason"] != "not_found" {
		t.Fatal("cross-host lookup")
	}
}

func TestFeedbackVoiceAuthorization(t *testing.T) {
	p := &feedbackSession{}
	first := feedbackIntent{operation: newConversationID(), utterance: 1}
	next := feedbackIntent{operation: first.operation, utterance: 2}
	if _, _, result := p.recognizeReport(first, "The panel went blank."); result != "ignored" {
		t.Fatal(result)
	}
	if _, _, result := p.recognizeReport(first, "Report a problem."); result != "needs_observation" {
		t.Fatal(result)
	}
	if i, obs, result := p.recognizeReport(next, "What happened was it froze."); i != first || obs != "it froze." || result != "" {
		t.Fatal(i, obs, result)
	}
	if _, _, result := p.recognizeReport(next, "What happened was it froze."); result != "ignored" {
		t.Fatal("consumed twice")
	}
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
