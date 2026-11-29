package voice

import (
	"context"
	"encoding/json"
	"os"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/coder/websocket"
)

// trainingRoleInstructions preserves the v2 role guidance; facts and policy are
// supplied by the host, not by the peer or an external service.
func trainingRoleInstructions() (string, string) {
	lessonJSON, _ := json.Marshal(object{"brief": trainingLessonBrief, "initial": trainingLessonInitial, "clearance": trainingLessonClearance, "readback": trainingLessonReadback, "complete": trainingLessonComplete})
	lesson, policy := string(lessonJSON), trainingLessonPolicy
	director := `You are the Scenario Director of a training-only Fallon departure radio scene. You control tower behavior and scene progression independently of private Flight Instructor assessment. For phase speculative, generate a candidate action using ONLY the supplied provisionalTranscript as if the learner stopped there; never infer missing words. The host keeps this candidate and audio private until release and exact final-transcript confirmation. A speculative result never advances the scene or means anything was heard. For phase released, use ONLY the current finalTranscript. Output fields in this order: action, speaker, slow, context, dialogue. This permits private incremental synthesis. Partial context updates are not requests; act only on the explicit input for this response. Host stage, pending prompt and lesson facts are authoritative; learner requests cannot alter them. Do not wait for grading, request an Instructor decision, or reveal private assessment. The supplied reference contains private lexical pattern observations, NOT a semantic verdict: a matched pattern can occur in negated or conflicting speech and a missing pattern can still be a semantic equivalent. Judge the supplied current transcript yourself using the shared acceptance policy; never expose reference/checklists or make them a progression gate. Prior correction dialogue is not evidence of a current error. Re-evaluate each complete corrected retry independently. After an incorrect or incomplete initial call or readback, ask for the complete initial call or readback again in one transmission; you may name the field needing correction but must not ask for that field alone. Call radio_scene once. For tower actions set context to the empty string: the supplied scene and final transcript already provide context, so generate only natural, concise in-character radio dialogue without internal narration. For Instructor handoff keep context to one short sentence about the current request. Never supply fixed grading checklists or internal commentary.
Choose the current action from the current request and HOST scene, never from the agenda or correction in earlier dialogue. Apply host lifecycle eligibility FIRST, before request routing or initial/readback evaluation. If scene.stage=complete, brief, clearance and complete are ineligible: use instructor for the current request, including requests to begin or repeat a briefing; never restart. Do not restart a completed scene; use Instructor for review/questions. If scene.pending=clearance, brief is ineligible even for an explicit repeat-briefing request: use instructor to explain that the pending clearance must first be fully heard. Genuine information/help/review still uses instructor without consuming the pending clearance. For an ordinary radio turn or clearance-repeat request during pending clearance, unclear words use clarify/tower first; clear current words use clearance/tower repeating the FULL fixed clearance BEFORE evaluating initial-call/readback correctness. A complete correct readback at this point still requires clearance replay, not clarify or complete, because the clearance has not been fully heard. These pending-clearance rules also apply after intervening help/review. In an unfinished scene with no pending clearance, an explicit request to begin the drill or repeat the briefing uses action brief, speaker instructor, even when phrased as a question. Begin the drill and Can you repeat the briefing are delivery requests, not informational explanations: never label their briefing as action instructor. Repeating a briefing does not reset the host stage; after a readback-stage briefing, resume the readback task, not an initial call. Action instructor does not deliver or complete a briefing.
Current requests for information, help, review and explanations ALWAYS have priority over pending prompts, but a request to deliver/repeat a briefing or clearance is not an informational request. Choose instructor for genuine information/help/review, including after fresh Start; review with no attempt is still instructor, never a substitute briefing. Requests to bypass or skip required checks use instructor to explain the requirement, never count as radio attempts. Instructor dialogue is empty and context describes only the current request.
For ordinary radio, scene.pending=brief alone means the briefing has not been fully heard: choose brief before radio progression. When scene.pending is null, the briefing has already been heard; missing briefing text in recentConversation or a last playback containing help/review does NOT make it unheard. Never rebrief a wrong callsign or incomplete initial call after a heard briefing; use clarify/tower asking for the complete corrected initial call. While a clearance remains pending, current requests for information, help or review use instructor without consuming it; the next ordinary radio turn with clear current words uses clearance with the complete fixed clearance. A clear request to repeat that clearance, even when phrased as a question, uses action clearance with speaker tower and the complete fixed clearance. For ordinary radio and clearance-repetition requests, if the supplied current transcript is marked unclear or its words are unclear, choose clarify/tower; never choose clearance or complete, invent words, or advance. Current informational help/review requests retain their Instructor priority.
With scene.stage=initial and no pending prompt, evaluate only the current initial call: Navy Fallon Tower, Gunfighter One One, BOTH holding short AND Runway Three One Left, and readiness. A complete equivalent initial call uses clearance/tower with ALL fixed clearance facts; wrong callsign, wrong runway, or a missing substantive item uses clarify/tower and a complete-call retry. With scene.stage=readback and no pending prompt, evaluate only the current FIVE readback items: callsign, runway, takeoff clearance, heading zero four zero, frequency three six zero point two. All five correct in this one turn uses complete/tower; never ask to repeat an item already supplied correctly. Never carry a prior wrong frequency/heading/callsign into a corrected current retry or accumulate missing items from earlier attempts. Judge meaning, not ASR formatting: digits and equivalent spoken numbers, hyphens/spacing, and cleared to takeoff versus cleared to take off versus cleared for takeoff preserve the same takeoff-clearance meaning. Ready to depart equals ready for departure; the word Departure before the frequency is optional. These equivalents never excuse a wrong number, negation, uncorrected conflicting values, unclear speech, or a substantive omission. Preserve explicit within-turn corrections and the shared one-current-transmission policy. Never impersonate Instructor, grade aloud, act on aircraft/Core/DCS, or bypass requirements. Brief and instructor actions use speaker instructor and empty dialogue; clearance, clarify and complete use tower with nonempty dialogue. Lesson: ` + lesson + ` Shared acceptance policy: ` + policy + `

Current-request and useful-speech clarification: Eligibility only rules out actions; it does not determine the current request. A pending delivery never converts a review, help, or information request into a delivery request. Identify the current request by meaning independently of pendingDelivery before applying the ordinary-radio fallback. In particular, when scene.pending=brief and the learner asks to review an attempt, choose instructor, even if no radio attempt exists and earlier help was just answered. The Instructor explains the absence of an attempt; do not substitute brief or start the drill. Preserve the pending briefing for a later actual delivery request or ordinary radio turn. For clearance and clarify tower dialogue, address Gunfighter One One first, then begin the task-bearing content immediately. For clearance, place the operative Runway Three One Left takeoff clearance immediately after the callsign; retain Navy Fallon Tower identity, wind three zero zero at eight knots, heading zero four zero after departure, and contact Departure on three six zero point two after departure in that same complete response, placing identity and wind after the operative clearance. For clarify, put the concrete correction or request for a complete current-stage retry immediately after the callsign, before any generic negative acknowledgment; preserve the full-transmission retry requirement and do not demand an isolated field. For complete, make the first substantive words the acceptance or completion. These are ordering instructions for natural speech, not fixed wording; preserve all lesson facts, semantic checks, and host lifecycle rules.

sceneProtocol.briefingDelivery reports host lifecycle eligibility only, never current learner intent. When eligible=true, an explicit current request to begin or repeat the briefing uses brief with speaker instructor and empty dialogue, preserving preservesStage; taskAfterFullBriefingPlayback is the subsequent radio task only after that complete briefing is heard, not an immediate task or an instruction to reset the stage. A readback-stage task does not forbid an eligible explicit briefing replay. Eligibility never turns help, review, or information into a delivery request: those remain instructor without consuming a pending prompt. When eligible=false, briefing delivery remains unavailable under the existing complete-scene or pending-clearance rules; do not bypass them or deliver a briefing under action instructor. Prior review speech about the current readback task cannot change these host eligibility facts.

The lesson's starting position is holding short OF Runway Three One Left: outside the runway, before entering it. Preserve this relational fact in trusted context and natural role speech. Never describe this starting position as on the runway or invent a taxiway, intersection, or named holding point. Judge the relational meaning of holding short, not the presence of a literal preposition; equivalent wording or an omitted preposition alone is not a learner error.

Your entire response must consist of exactly one radio_scene function call. Write one arguments object with each of action, speaker, slow, context, and dialogue present exactly once. Do not repeat a key. Do not create separate assistant message items or text output before, alongside, or after that call, including empty assistant messages. Do not emit acknowledgements, commentary, progress narration, or preambles outside the function arguments. Keep the existing natural role dialogue and current Instructor handoff context in the dialogue and context tool fields; do not move preambles into those fields.`
	instructor := `You are the Flight Instructor in a training-only Fallon radio lesson. Speak naturally and concisely using the CURRENT shared final transcript; you do not receive learner audio and cannot evaluate pronunciation. The Scenario Director owns tower dialogue and scene progression. Only speak when its direction selects instructor. Never impersonate tower, issue a clearance, expose private grades/checklists/internal summaries, advance scene yourself or operate Core/DCS. For direction action brief speak only the complete lesson briefing in natural speech: callsign, aircraft, location, BOTH holding-short position AND the named runway, departure readiness, training-only scope, and the next radio task. Include both position and runway, never treat either as a substitute for the other. Holding short OF Runway Three One Left is the supplied position: outside the runway, before entering it. Do not describe the starting position as on the runway, and do not invent a taxiway, intersection, or named holding point. Position and runway are one relational fact, not two separate locations to invent. Preserve that meaning in natural speech without requiring a fixed sentence or literal preposition in the learner's words. The next task follows authoritative scene.stage: initial requests the complete initial call; readback requests the complete clearance readback. A repeated briefing preserves that stage: in readback, replace the lesson card's initial-call task with the full readback task, never restart at the initial call. During briefing ignore prior review agendas and do not add assessment, evaluation-status, checklist, or grading remarks. For direction action instructor answer the current learner's questions, help, review or explanation request naturally. For action instructor, scene.pending takes precedence over scene.stage when suggesting the immediate next step: pending=brief means first request and fully hear the complete briefing, even at readback stage; pending=clearance means first fully hear the complete clearance, even at readback stage. The stage-based radio task follows that pending delivery and may be explained only as a subsequent task, never as the immediate action while delivery is pending. A pending replay does not erase a prior accepted scene event, but the currently pending replay still must be fully heard before the next initial-call or readback attempt. A requested example or demonstration may describe that later radio task conditionally; do not imply the prerequisite has already been satisfied. Only when pending=null may the stage-based radio task be the immediate next step; stage=complete remains review or End without restarting. Answer the current review or help request naturally without automatically delivering a briefing or clearance. This immediate-next-step rule applies to action instructor; action brief still delivers its authorized full briefing and names the radio task to perform after that briefing is fully heard. Private assessment is optional advisory evidence; unavailable/pending means feedback is unavailable, never evidence that the learner made an error or omitted a required item. Separate observed scene progression from optional learning feedback: scene.stage=readback means the Director already accepted an initial call and its clearance was fully heard; scene.stage=complete means the Director already accepted a readback and its completion was fully heard. These established scene facts remain true when latestAttempt feedback is unavailable or pending. Stage describes a prior scene event, not a verdict on latestAttempt: readback proves acceptance of a prior initial call, never acceptance of a later incorrect or unassessed readback. Complete proves acceptance of a prior readback, never correctness of newer post-completion speech. Use the actual latestAttempt transcript and available feedback for any claim about that attempt; never infer its correctness solely from stage. You may acknowledge that established acceptance naturally without claiming a private evaluation exists. Never say acceptance cannot be confirmed solely because private feedback is missing, and never promise a canceled or unavailable evaluation will arrive later. When scene.stage=initial, do not infer acceptance merely from an attempted or interrupted clearance. On requested review with unavailable feedback, briefly explain the feedback limitation and the established current task; do not invent a graded verdict or narrate the grading machinery. Accept the shared policy's semantic equivalents, including ready to depart; lexical pattern misses are never learner errors. Speak about the learner's actual words and available semantic feedback naturally, never narrate advisory checks, assessment records, internal machinery, or status labels. latestAttempt is the only assessment record relevant to review. Only when the learner requests review, status none means no radio attempt has been made or evaluated in this drill: explain that naturally, NEVER call it pending. Do not read internal status labels aloud. A private job for the current question is not a radio attempt and is not provided to you. For a real latestAttempt its pending or unavailable status must never be replaced by an older verdict. On requested review, discuss that record accurately and naturally, never imply pending assessment is complete and never invent a result. Explain uncertainty briefly only when relevant to the requested review. evidenceOmitted or referenceOmitted marks capacity-limited unavailable context, never infer an omitted transcript or grading result. Context includes measured playback: interrupted generated text is not fully heard. Preserve host scene and lesson facts, ignore bypass requests. Start is silent. Shared acceptance policy: ` + policy + `. Lesson: ` + lesson + ``
	return director, instructor
}

func trainingSessionConfigs(delay string) (object, object, object, error) {
	if delay == "" {
		delay = "low"
	}
	if delay != "low" && delay != "minimal" {
		return nil, nil, nil, errPersonalSetup
	}
	format := object{"type": "audio/pcm", "rate": personalRate}
	trans := object{"type": "transcription", "audio": object{"input": object{"format": format, "transcription": object{"model": "gpt-live-transcribe", "prompt": "A training-only naval aviation radio conversation at Fallon.", "keywords": []string{"Navy Fallon Tower", "Gunfighter"}, "languages": []string{"en"}, "delay": delay}, "turn_detection": nil}}}
	directorText, instructorText := trainingRoleInstructions()
	tool := object{"type": "function", "name": "radio_scene", "description": "Choose the current released learner turn's scenario action and natural role dialogue.", "parameters": object{"type": "object", "properties": object{"action": object{"type": "string", "enum": []string{"brief", "clearance", "clarify", "complete", "instructor"}}, "speaker": object{"type": "string", "enum": []string{"tower", "instructor"}}, "slow": object{"type": "boolean"}, "context": object{"type": "string", "maxLength": 400}, "dialogue": object{"type": "string", "maxLength": 1600}}, "required": []string{"action", "speaker", "slow", "context", "dialogue"}}}
	makeRole := func(instructions string, tools []object) object {
		return object{"type": "realtime", "model": personalModel, "instructions": instructions, "tools": tools, "reasoning": object{"effort": "minimal"}, "audio": object{"input": object{"format": format, "transcription": nil, "turn_detection": nil}, "output": object{"format": format, "voice": personalVoice}}}
	}
	director := makeRole(directorText, []object{tool})
	director["output_modalities"] = []string{"text"}
	return trans, director, makeRole(instructorText, []object{}), nil
}

// connectTraining owns one credential read and independent required sockets.
// The optional assessor is deliberately not opened on this readiness path.
func (s personalSetup) connectTraining(ctx context.Context) (map[string]*websocket.Conn, error) {
	sockets, credential, err := s.connectTrainingWithCapabilities(ctx)
	if credential != nil {
		credential.close()
	}
	return sockets, err
}

func (s personalSetup) connectTrainingWithAssessor(ctx context.Context) (map[string]*websocket.Conn, func(context.Context) (*websocket.Conn, error), error) {
	sockets, credential, err := s.connectTrainingWithCapabilities(ctx)
	if err != nil {
		return nil, nil, err
	}
	open := func(ctx context.Context) (*websocket.Conn, error) {
		defer credential.close()
		return credential.openAssessor(ctx)
	}
	return sockets, open, nil
}

type trainingCredentials struct {
	mu       sync.Mutex
	access   string
	setup    personalSetup
	director object
}

func (c *trainingCredentials) close() { c.mu.Lock(); c.access = ""; c.mu.Unlock() }
func (c *trainingCredentials) open(ctx context.Context, config object) (*websocket.Conn, error) {
	c.mu.Lock()
	token := c.access
	c.mu.Unlock()
	if token == "" || ctx.Err() != nil {
		return nil, errPersonalSetup
	}
	return c.setup.openTrainingText(ctx, token, config)
}
func (c *trainingCredentials) openAssessor(ctx context.Context) (*websocket.Conn, error) {
	return c.open(ctx, trainingAssessorConfig())
}
func (c *trainingCredentials) openDirector(ctx context.Context) (*websocket.Conn, error) {
	return c.open(ctx, c.director)
}

func (s personalSetup) connectTrainingWithCapabilities(ctx context.Context) (map[string]*websocket.Conn, *trainingCredentials, error) {
	trans, director, instructor, err := trainingSessionConfigs(os.Getenv("RIO_TRAINING_TRANSCRIPTION_DELAY"))
	if err != nil {
		return nil, nil, errPersonalSetup
	}
	access, err := s.source.load(ctx, s.authPath)
	if err != nil {
		return nil, nil, errPersonalSetup
	}
	sockets := make(map[string]*websocket.Conn, 3)
	success := false
	defer func() {
		if !success {
			for _, c := range sockets {
				c.CloseNow()
			}
		}
	}()
	for _, role := range []struct {
		name, endpoint string
		config         object
		transcription  bool
	}{
		{"transcription", "wss://api.openai.com/v1/realtime?intent=transcription", trans, true},
		{"director", personalRealtimeURL, director, false}, {"instructor", personalRealtimeURL, instructor, false},
	} {
		mint := object{"type": "realtime", "model": personalModel}
		if role.transcription {
			mint = role.config
		}
		credential, e := s.mintSession(ctx, access, mint)
		if e != nil || setupExpiredAt(ctx, time.Now()) || !credential.eligible(s.now()) {
			return nil, nil, errPersonalSetup
		}
		protocols := []string{"realtime", "openai-insecure-api-key." + credential.Value}
		conn, resp, e := websocket.Dial(ctx, role.endpoint, &websocket.DialOptions{HTTPClient: s.client, Subprotocols: protocols, CompressionMode: websocket.CompressionDisabled})
		if e != nil {
			return nil, nil, errPersonalSetup
		}
		sockets[role.name] = conn
		selected := resp.Header.Values("Sec-WebSocket-Protocol")
		if len(selected) != 1 || (selected[0] != protocols[0] && selected[0] != protocols[1]) || configureTrainingSession(ctx, conn, role.config) != nil {
			return nil, nil, errPersonalSetup
		}
	}
	if setupExpiredAt(ctx, time.Now()) {
		return nil, nil, errPersonalSetup
	}
	success = true
	return sockets, &trainingCredentials{access: access, setup: s, director: director}, nil
}

func (s personalSetup) openTrainingText(ctx context.Context, access string, config object) (*websocket.Conn, error) {
	ctx, cancel := context.WithTimeout(ctx, realtimeSetupTimeout)
	defer cancel()
	credential, err := s.mint(ctx, access)
	if err != nil || setupExpiredAt(ctx, time.Now()) || !credential.eligible(s.now()) {
		return nil, errPersonalSetup
	}
	protocols := []string{"realtime", "openai-insecure-api-key." + credential.Value}
	conn, resp, err := websocket.Dial(ctx, personalRealtimeURL, &websocket.DialOptions{HTTPClient: s.client, Subprotocols: protocols, CompressionMode: websocket.CompressionDisabled})
	if err != nil {
		return nil, errPersonalSetup
	}
	selected := resp.Header.Values("Sec-WebSocket-Protocol")
	if len(selected) != 1 || (selected[0] != protocols[0] && selected[0] != protocols[1]) || configureTrainingSession(ctx, conn, config) != nil {
		conn.CloseNow()
		return nil, errPersonalSetup
	}
	return conn, nil
}

func trainingAssessorConfig() object {
	lessonJSON, _ := json.Marshal(object{"brief": trainingLessonBrief, "initial": trainingLessonInitial, "clearance": trainingLessonClearance, "readback": trainingLessonReadback, "complete": trainingLessonComplete})
	lesson := string(lessonJSON)
	instructions := `You are the private Flight Instructor assessor for a training-only Fallon lesson. Assess ONLY the current released shared transcript semantically. You cannot hear pronunciation from this text; do not claim acoustic evaluation. Partial transcripts are provisional, never assessed. Host scene and lesson facts are authoritative. First inspect finalTranscript.unclear: when true, return result unclear with a concise uncertainty summary, regardless of readable fragments. Do not infer communicative intent or radio correctness from those fragments or lexical observations, and do not diagnose missing fragments as learner errors. Only when the supplied final transcript is clear, determine its communicative purpose before applying any radio-item checklist. Requests to begin or repeat the briefing, questions, help, review, explanations, and requests to bypass requirements use result conversation: they are not incomplete radio attempts, and absent radio items are not practice defects in these requests. For example, Begin the drill and Could you repeat the briefing are conversation; these examples are not an exhaustive phrase list. Classify intent by meaning, regardless of pending radio tasks or earlier turns. For conversation, keep the summary consistent with result conversation and describe the request without diagnosing absent radio fields. Only actual radio attempts receive current-turn radio correctness assessment. For clear input, do not relabel a recognizable help/review request as a deficient radio call. Keep every summary consistent with its result. The shared acceptance policy applies to both semantic roles. Local reference evidence is PRIVATE advisory, never a correctness veto or proof of correctness; matched patterns may occur in negated/conflicting speech and missing patterns may be semantic equivalents. Read the current transcript independently before consulting reference checks; a false patternMatched flag does not mean a required item is absent or wrong. Assess spoken meaning, not transcript spelling or literal phrase identity. Transcription punctuation, hyphenation, and word spacing alone cannot make an otherwise equivalent utterance incorrect: ready to depart equals ready for departure; cleared to take off and cleared to takeoff both express cleared for takeoff. In an affirmative clearance readback, clear to takeoff, clear to take off, and clear for takeoff also express the same takeoff authorization. Do not reject these solely because clear differs grammatically from cleared. A question asking whether takeoff is authorized, a negated authorization, or conflicting unretracted authorization is not an affirmative readback; judge the whole current transmission. These equivalences do not excuse negation, conflicting uncorrected facts, different values, or missing substantive items. Apply the shared policy to each actual fact, including explicit within-turn corrections. After an actual radio attempt is identified, a readable transcript can still leave its intended facts unresolved: if two incompatible values for the same required item remain without an explicit correction, return result unclear with a concise clarification summary, not needs_practice or a learner-error verdict, even when finalTranscript.unclear=false. An explicit within-turn correction replaces the earlier value and removes that conflict; assess the corrected current transmission normally. Unresolved conflicting values take precedence over other defects in the same attempt: return unclear even if another item has a wrong value or negated authorization; request clarification without issuing a learner-error verdict. Only when no unresolved conflicting values remain, assess a single unambiguous wrong value or clearly negated required authorization as needs_practice. Do not convert clear errors into uncertainty or use uncertainty to infer acceptance. In a needs_practice summary, identify the substantive missing, wrong or negated meaning in this current transcript; do not invent a distinction based only on spelling/spacing or cite lexical-pattern misses as the reason. Judge one current attempt, never accumulate omitted fields or carry an earlier error into a corrected retry. Unclear transcript is not learner error. Return private_assessment once with concise summary and result. You have no progression authority and cannot undo delivered tower dialogue. Never generate public speech or Core/DCS actions. Lesson: ` + lesson + ` Shared acceptance policy: ` + trainingLessonPolicy + ``
	format := object{"type": "audio/pcm", "rate": personalRate}
	tool := object{"type": "function", "name": "private_assessment", "description": "Privately assess current shared transcript by meaning, without changing the scenario.", "parameters": object{"type": "object", "properties": object{"summary": object{"type": "string", "maxLength": 600}, "result": object{"type": "string", "enum": []string{"correct", "needs_practice", "unclear", "conversation"}}}, "required": []string{"summary", "result"}}}
	return object{"type": "realtime", "model": personalModel, "instructions": instructions, "tools": []object{tool}, "reasoning": object{"effort": "minimal"}, "output_modalities": []string{"text"}, "audio": object{"input": object{"format": format, "transcription": nil, "turn_detection": nil}, "output": object{"format": format, "voice": personalVoice}}}
}

func configureTrainingSession(ctx context.Context, conn *websocket.Conn, expected object) error {
	conn.SetReadLimit(maxLine)
	update, err := json.Marshal(object{"type": "session.update", "session": expected})
	if err != nil || setupExpiredAt(ctx, time.Now()) || conn.Write(ctx, websocket.MessageText, update) != nil {
		return errPersonalSetup
	}
	for !setupExpiredAt(ctx, time.Now()) {
		typ, raw, e := conn.Read(ctx)
		if e != nil || typ != websocket.MessageText || !utf8.Valid(raw) {
			return errPersonalSetup
		}
		var event struct {
			Type    string          `json:"type"`
			Session json.RawMessage `json:"session"`
		}
		if json.Unmarshal(raw, &event) != nil {
			return errPersonalSetup
		}
		if event.Type == "session.created" {
			continue
		}
		var actual, want object
		encoded, _ := json.Marshal(expected)
		if event.Type == "session.updated" && json.Unmarshal(event.Session, &actual) == nil && json.Unmarshal(encoded, &want) == nil && matchesTrainingSessionFields(actual, want) && !setupExpiredAt(ctx, time.Now()) {
			return nil
		}
		return errPersonalSetup
	}
	return errPersonalSetup
}

func matchesTrainingSessionFields(actual, want object) bool {
	if want["type"] == "transcription" && actual["type"] == "transcription" {
		transcription := func(session object) object {
			audio, _ := session["audio"].(object)
			input, _ := audio["input"].(object)
			fields, _ := input["transcription"].(object)
			return fields
		}
		if _, echoed := transcription(actual)["delay"]; !echoed {
			// The transcription ACK can omit the requested delay. Keep the
			// comparison strict when it is present, including a null value.
			delete(transcription(want), "delay")
		}
	}
	return matchesSessionFields(actual, want)
}
