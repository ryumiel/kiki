package voice

import (
	"bytes"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
)

const feedbackFeature = "feedback-outbox/1"

func feedbackRequest(kind string) bool {
	switch kind {
	case "feedback_submit", "feedback_list", "feedback_read", "feedback_status":
		return true
	}
	return false
}

func feedbackText(m object, k string) string { v, _ := m[k].(string); return v }

func feedbackValidText(v string) bool {
	return strings.TrimSpace(v) != "" && !strings.ContainsFunc(v, func(c rune) bool { return c < 32 && c != '\r' && c != '\n' && c != '\t' })
}

// Preserve a trustworthy correlation ID for malformed payloads. Ambiguous
// framing or duplicate keys still terminate the stream.
func invalidFeedbackRequest(line []byte) (command, bool) {
	var m object
	if json.Unmarshal(line, &m) != nil || !feedbackRequest(feedbackText(m, "type")) || !integer(m["request_id"], 1, maxID) || !uniqueVoiceFields(line) {
		return command{}, false
	}
	reason := "invalid"
	if len(feedbackText(m, "title")) > 256 || len(feedbackText(m, "text")) > feedbackLimit {
		reason = "too_large"
	}
	return command{kind: feedbackText(m, "type"), data: m, feedbackFailure: reason}, true
}

func validFeedback(m object) bool {
	if !integer(m["request_id"], 1, maxID) {
		return false
	}
	const base = "type request_id "
	switch m["type"] {
	case "feedback_submit":
		if !operation(m["intent_id"]) {
			return false
		}
		if text, ok := m["text"]; ok {
			v, _ := text.(string)
			return fields(m, base+"intent_id text", "") && feedbackValidText(v) && len(v) <= feedbackLimit
		}
		if !fields(m, base+"intent_id title observation", "expected steps corrects") {
			return false
		}
		for _, k := range []string{"title", "observation", "expected", "steps"} {
			if _, ok := m[k]; ok && !feedbackValidText(feedbackText(m, k)) {
				return false
			}
		}
		title := feedbackText(m, "title")
		_, corrects := m["corrects"]
		return len(title) <= 256 && !strings.ContainsAny(title, "\r\n") && (!corrects || operation(m["corrects"]))
	case "feedback_status":
		return fields(m, base+"intent_id", "") && operation(m["intent_id"]) ||
			fields(m, base+"operation_id utterance_id", "") && operation(m["operation_id"]) && integer(m["utterance_id"], 1, maxID)
	case "feedback_read":
		return fields(m, base+"record_id", "") && operation(m["record_id"])
	case "feedback_list":
		if !fields(m, base+"limit", "cursor") || !integer(m["limit"], 1, 50) {
			return false
		}
		if _, ok := m["cursor"]; !ok {
			return true
		}
		v := feedbackText(m, "cursor")
		return len(v) > 0 && len(v) <= 256 && !strings.ContainsFunc(v, func(c rune) bool { return c < 32 || c > 126 })
	}
	return false
}

func feedbackLine(m object) ([]byte, error) {
	var b bytes.Buffer
	enc := json.NewEncoder(&b)
	enc.SetEscapeHTML(false)
	if err := enc.Encode(m); err != nil {
		return nil, err
	}
	if b.Len() > maxLine {
		return nil, errWire
	}
	return b.Bytes(), nil
}

func feedbackFits(r feedbackRecord) bool {
	_, err := feedbackLine(object{"type": "feedback_read_reply", "request_id": maxID, "result": "ok", "record_id": r.ID, "markdown": r.Markdown})
	return err == nil
}

type feedbackEnrollment interface {
	PairingFeedbackEnrollment() ([32]byte, <-chan struct{})
}

type feedbackSession struct {
	revoked <-chan struct{}

	// Only the service loop owns clarification state. Only the worker owns pagination.
	clarification *feedbackIntent
	page          feedbackPage
}
type feedbackIntent struct {
	operation string
	utterance int
	id        string
}

func (i feedbackIntent) key() string {
	if i.id != "" {
		return i.id
	}
	return fmt.Sprintf("voice/%s/%d", i.operation, i.utterance)
}

type feedbackJob struct {
	peer    *voiceAttachment
	request object
	fields  feedbackFields
	intent  feedbackIntent
}
type feedbackResult struct {
	peer    *voiceAttachment
	message object
}

func (s *voiceService) negotiateFeedback(p *voiceAttachment, c command) {
	offered, _ := c.data["optional_features"].([]any)
	paired, ok := p.conn.(feedbackEnrollment)
	if !ok || !slices.Contains(offered, any(feedbackFeature)) {
		return
	}
	pin, revoked := paired.PairingFeedbackEnrollment()
	if pin == ([32]byte{}) || revoked == nil || pairingRevoked(p.conn) {
		return
	}
	select {
	case <-revoked:
		return
	default:
	}
	if s.feedbackJobs != nil && s.feedbackHost != pin {
		return
	}
	p.activityFeatures = append(p.activityFeatures, feedbackFeature)
	p.feedback = &feedbackSession{revoked: revoked}
	if s.feedbackJobs == nil {
		s.feedbackJobs = make(chan feedbackJob, 32)
		s.feedbackHost = pin
		s.launch(s.runFeedback)
	}
}

func (p *voiceAttachment) feedbackActive() bool {
	if p.feedback == nil || p.feedback.revoked == nil || pairingRevoked(p.conn) {
		return false
	}
	select {
	case <-p.feedback.revoked:
		return false
	default:
		return true
	}
}

func (s *voiceService) runFeedback() {
	dir := s.config.feedbackDir
	if dir == "" {
		root, err := os.UserConfigDir()
		if err == nil {
			dir = filepath.Join(root, "Kiki", "Rio", "Feedback")
		}
	}
	if dir != "" {
		dir = filepath.Join(dir, hex.EncodeToString(s.feedbackHost[:]))
	}
	store := feedbackStore{dir: dir}
	defer store.close()
	openErr := store.open()
	for {
		select {
		case <-s.ctx.Done():
			return
		case j := <-s.feedbackJobs:
			if !j.peer.feedbackActive() {
				continue
			}
			result := feedbackError("unavailable")
			if openErr == nil && j.peer.feedbackActive() {
				result = j.execute(&store)
			}
			s.post(s.ctx, j.reply(result))
		}
	}
}

func (j feedbackJob) execute(store *feedbackStore) object {
	switch j.request["type"] {
	case "feedback_list":
		return store.list(&j.peer.feedback.page, int(j.request["limit"].(float64)), feedbackText(j.request, "cursor"))
	case "feedback_read":
		return store.lookup(feedbackText(j.request, "record_id"), true)
	case "feedback_status":
		return store.lookup(j.intent.key(), false)
	default:
		return store.save(j.intent.key(), j.fields)
	}
}

func (j feedbackJob) reply(result object) feedbackResult {
	if j.request["type"] == "feedback_voice_result" {
		result["type"] = "feedback_voice_result"
		result["operation_id"] = j.intent.operation
		result["utterance_id"] = j.intent.utterance
	} else {
		result["type"] = feedbackText(j.request, "type") + "_reply"
		result["request_id"] = j.request["request_id"]
	}
	return feedbackResult{j.peer, result}
}

func (s *voiceService) deliverFeedback(r feedbackResult) {
	p := r.peer
	if _, ok := s.peers[p]; ok && p.feedbackActive() && p.send(r.message) != nil {
		s.detach(p)
	}
}

func normalizeFeedback(v string) string {
	return strings.ReplaceAll(strings.ReplaceAll(v, "\r\n", "\n"), "\r", "\n")
}

func feedbackIdentity(m object) feedbackIntent {
	i := feedbackIntent{id: feedbackText(m, "intent_id"), operation: feedbackText(m, "operation_id")}
	switch n := m["utterance_id"].(type) {
	case int:
		i.utterance = n
	case float64:
		i.utterance = int(n)
	}
	return i
}

// Only a final user input can authorize report_problem. Do not register it
// in the provider's callable catalog or take observations from model output.
func (p *feedbackSession) recognizeReport(intent feedbackIntent, text string) (feedbackIntent, string, string) {
	text = strings.TrimSpace(normalizeFeedback(text))
	pending := p.clarification
	p.clarification = nil
	if !feedbackValidText(text) {
		return intent, "", "invalid"
	}
	lower := strings.ToLower(strings.ReplaceAll(text, "’", "'"))
	// A withdrawal anywhere in the turn overrides the initial imperative.
	for _, withdrawal := range []string{"don't file", "do not file", "don't report", "do not report", "don't submit", "do not submit", "don't save", "do not save", "cancel that", "cancel the report", "cancel this", "never mind", "nevermind", "scratch that", "forget that", "withdraw the report", "actually no", "actually, no"} {
		if strings.Contains(lower, withdrawal) {
			return intent, "", "ignored"
		}
	}
	switch strings.TrimRight(lower, ".!:") {
	case "report a problem", "report an issue", "file a bug report", "report this problem", "please report a problem", "report that":
		p.clarification = &intent
		return intent, "", "needs_observation"
	}
	if strings.HasSuffix(text, "?") {
		return intent, "", "ignored"
	}
	for _, prefix := range []string{"please report that ", "report that ", "report a problem: ", "report an issue: ", "file a bug report: ", "report a problem, ", "i want to report that ", "i'd like to report that "} {
		if strings.HasPrefix(lower, prefix) {
			return intent, strings.TrimSpace(text[len(prefix):]), ""
		}
	}
	if pending != nil && (intent == *pending || intent.operation != "" && pending.operation == intent.operation) {
		for _, prefix := range []string{"observation: ", "the observation is ", "what happened was "} {
			if strings.HasPrefix(lower, prefix) {
				return *pending, strings.TrimSpace(text[len(prefix):]), ""
			}
		}
	}
	return intent, "", "ignored"
}

// reportProblem implements the Rio-internal report_problem tool. A retry
// reaches the same durable reservation even if playback has moved.
func (s *voiceService) reportProblem(j feedbackJob, observation string) {
	j.fields = feedbackFields{Title: "Problem report", Observation: observation}
	s.queueFeedback(j)
}

func (s *voiceService) feedbackFinal(pilot *pilotTurn, operationID any, text string) {
	if _, ok := s.peers[pilot.origin]; ok && pilot.origin.feedbackActive() && pilot.utterance > 0 {
		s.handleFeedback(pilot.origin, object{"type": "feedback_voice_result", "operation_id": operationID, "utterance_id": pilot.utterance, "text": text})
	}
}

func (s *voiceService) handleFeedback(p *voiceAttachment, m object) {
	if !p.shared || !p.hello || !p.feedbackActive() {
		s.detach(p)
		return
	}
	j := feedbackJob{peer: p, request: m, intent: feedbackIdentity(m)}
	voice := m["type"] == "feedback_voice_result"
	if m["type"] == "feedback_submit" || voice {
		if text, ok := m["text"].(string); ok {
			intent, observation, result := p.feedback.recognizeReport(j.intent, text)
			if result == "" {
				j.intent = intent
				s.reportProblem(j, observation)
				return
			}
			if voice && result == "ignored" {
				return
			}
			reply := object{"result": result}
			if result == "invalid" {
				reply = feedbackError(result)
			}
			s.deliverFeedback(j.reply(reply))
			return
		}
		p.feedback.clarification = nil
		j.fields = feedbackFields{
			Title: feedbackText(m, "title"), Observation: normalizeFeedback(feedbackText(m, "observation")),
			Expected: normalizeFeedback(feedbackText(m, "expected")), Steps: normalizeFeedback(feedbackText(m, "steps")),
			Corrects: feedbackText(m, "corrects"),
		}
	}
	s.queueFeedback(j)
}

func (s *voiceService) queueFeedback(j feedbackJob) {
	select {
	case s.feedbackJobs <- j:
	default:
		s.deliverFeedback(j.reply(feedbackError("unavailable")))
	}
}
