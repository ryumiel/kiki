package voice

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"regexp"
	"strings"
	"sync"
	"sync/atomic"
	"time"
	"unicode"
	"unicode/utf8"

	"github.com/coder/websocket"

	"github.com/ryumiel/kiki/kiki-rio/internal/voiceruntime"
)

var errTrainingDirector = errors.New("training director unavailable")

var streamedTowerHeader = regexp.MustCompile(`^\s*\{\s*"action"\s*:\s*"(clearance|clarify|complete)"\s*,\s*"speaker"\s*:\s*"tower"\s*,\s*"slow"\s*:\s*(true|false)\s*,\s*"context"\s*:\s*""\s*,\s*"dialogue"\s*:\s*"`)

// streamedTowerPhrase returns only a complete phrase after a validated header.
// The result is provisional and grants neither playback nor scene authority.
func (*trainingProvider) streamedTowerPhrase(arguments string) (trainingDirection, string, bool) {
	var empty trainingDirection
	if len(arguments) > 16000 || !utf8.ValidString(arguments) {
		return empty, "", false
	}
	header := streamedTowerHeader.FindStringSubmatchIndex(arguments)
	if header == nil {
		return empty, "", false
	}
	raw := arguments[header[1]:]
	end := 0
	for i := 0; i < len(raw); {
		c := raw[i]
		if c == '"' {
			break
		}
		if c < 32 {
			return empty, "", false
		}
		if c == '\\' {
			if i+1 >= len(raw) {
				break
			}
			next := raw[i+1]
			if next == 'u' {
				if i+6 > len(raw) {
					break
				}
				for _, h := range raw[i+2 : i+6] {
					if !strings.ContainsRune("0123456789abcdefABCDEF", h) {
						return empty, "", false
					}
				}
				i += 6
			} else {
				if !strings.ContainsRune(`"\\/bfnrt`, rune(next)) {
					return empty, "", false
				}
				i += 2
			}
		} else {
			_, size := utf8.DecodeRuneInString(raw[i:])
			i += size
		}
		end = i
	}
	encoded := realtimeTranscript([]byte(`"` + raw[:end] + `"`))
	text, ok := encoded.decodedText()
	if !ok || utf8.RuneCountInString(text) > 1600 {
		return empty, "", false
	}
	runes := []rune(text)
	boundary := 0
	for i := 11; i < len(runes); i++ {
		c := runes[i]
		punct := strings.ContainsRune(".!?", c) || strings.ContainsRune(",;:", c)
		previousDigit := i > 0 && unicode.IsDigit(runes[i-1])
		nextDigit := i+1 < len(runes) && unicode.IsDigit(runes[i+1])
		if punct && !previousDigit && !nextDigit {
			boundary = i + 1
			break
		}
		if i >= 140 && unicode.IsSpace(c) {
			boundary = i
			break
		}
	}
	if boundary == 0 {
		return empty, "", false
	}
	phrase := strings.TrimSpace(string(runes[:boundary]))
	if phrase == "" {
		return empty, "", false
	}
	d := trainingDirection{Action: trainingAction(arguments[header[2]:header[3]]), Speaker: trainingTower, Slow: arguments[header[4]:header[5]] == "true", Dialogue: text}
	return d, phrase, true
}

// exchangeDirector is the sole reader and writer for a single isolated request.
// Cancellation retires this socket; a later request requires fresh transport.
func (p *trainingProvider) exchangeDirector(ctx context.Context, input trainingInput, request string) (trainingDirection, error) {
	return p.exchangeDirectorStream(ctx, input, request, nil)
}

func (p *trainingProvider) exchangeDirectorStream(ctx context.Context, input trainingInput, request string, onPhrase func(trainingDirection, string) bool) (trainingDirection, error) {
	p.directorMu.Lock()
	conn := p.director
	p.directorMu.Unlock()
	return p.exchangeDirectorRead(ctx, conn, nil, nil, input, request, onPhrase)
}

type directorReadResult struct {
	kind  websocket.MessageType
	frame []byte
	err   error
}

type directorEventHeader struct {
	Type       string `json:"type"`
	ResponseID string `json:"response_id"`
	Response   struct {
		ID       string            `json:"id"`
		Metadata map[string]string `json:"metadata"`
	} `json:"response"`
}

func retiredDirectorEvent(h directorEventHeader, raw []byte, retired map[string]struct{}) bool {
	var id string
	switch h.Type {
	case "response.created", "response.done":
		id = h.Response.ID
	case "response.output_item.added", "response.output_item.done", "response.function_call_arguments.delta", "response.function_call_arguments.done":
		id = h.ResponseID
	default:
		return false
	}
	if !validRealtimeID(id) {
		return false
	}
	if _, ok := retired[id]; !ok {
		return false
	}
	var event struct {
		Response struct {
			Status string            `json:"status"`
			Output []json.RawMessage `json:"output"`
		} `json:"response"`
		Item struct {
			ID string `json:"id"`
		} `json:"item"`
		ItemID    string             `json:"item_id"`
		Delta     realtimeTranscript `json:"delta"`
		Arguments realtimeTranscript `json:"arguments"`
	}
	if json.Unmarshal(raw, &event) != nil {
		return false
	}
	switch h.Type {
	case "response.created":
		return h.Response.Metadata != nil
	case "response.done":
		_, err := (&trainingProvider{}).directorTerminal(raw, h.Response.Metadata["request"], id)
		return err == nil
	case "response.output_item.added", "response.output_item.done":
		return validRealtimeID(event.Item.ID)
	case "response.function_call_arguments.delta":
		_, valid := event.Delta.decodedText()
		return validRealtimeID(event.ItemID) && valid
	case "response.function_call_arguments.done":
		_, valid := event.Arguments.decodedText()
		return validRealtimeID(event.ItemID) && valid
	}
	return false
}

func directorReadPump(ctx context.Context, conn *websocket.Conn) (<-chan directorReadResult, context.CancelFunc) {
	ctx, cancel := context.WithCancel(ctx)
	out := make(chan directorReadResult, 16)
	conn.SetReadLimit(maxLine)
	go func() {
		for {
			kind, frame, err := conn.Read(ctx)
			select {
			case out <- directorReadResult{kind: kind, frame: frame, err: err}:
			case <-ctx.Done():
				return
			}
			if err != nil {
				return
			}
		}
	}()
	return out, cancel
}

func (p *trainingProvider) exchangeDirectorRead(ctx context.Context, conn *websocket.Conn, events <-chan directorReadResult, retired map[string]struct{}, input trainingInput, request string, onPhrase func(trainingDirection, string) bool) (trainingDirection, error) {
	var zero trainingDirection
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	raw, err := p.directorRequest(input, request)
	if err != nil || conn == nil || ctx.Err() != nil {
		return zero, errTrainingDirector
	}
	if events == nil {
		conn.SetReadLimit(maxLine)
	}
	if conn.Write(ctx, websocket.MessageText, raw) != nil {
		return zero, errTrainingDirector
	}
	response := ""
	item, arguments, emittedText := "", "", ""
	announced := false
	var emitted trainingDirection
	for ctx.Err() == nil {
		var kind websocket.MessageType
		var frame []byte
		var e error
		if events == nil {
			kind, frame, e = conn.Read(ctx)
		} else {
			select {
			case received := <-events:
				kind, frame, e = received.kind, received.frame, received.err
			case <-ctx.Done():
				return zero, errTrainingDirector
			}
		}
		if e != nil || kind != websocket.MessageText || !utf8.Valid(frame) {
			return zero, errTrainingDirector
		}
		var header directorEventHeader
		if json.Unmarshal(frame, &header) != nil {
			return zero, errTrainingDirector
		}
		if header.Type == "response.created" && header.Response.Metadata["request"] == request {
			if _, reused := retired[header.Response.ID]; reused {
				return zero, errTrainingDirector
			}
		}
		if retiredDirectorEvent(header, frame, retired) {
			continue
		}
		switch header.Type {
		case "response.created":
			if response != "" || !validRealtimeID(header.Response.ID) || header.Response.Metadata["request"] != request {
				return zero, errTrainingDirector
			}
			response = header.Response.ID
		case "response.done":
			if response == "" {
				return zero, errTrainingDirector
			}
			terminal, e := p.directorTerminal(frame, request, response)
			if e != nil {
				return zero, e
			}
			if item != "" {
				var result struct {
					Response struct {
						Output []struct {
							ID        string `json:"id"`
							Arguments string `json:"arguments"`
						} `json:"output"`
					} `json:"response"`
				}
				if json.Unmarshal(frame, &result) != nil || len(result.Response.Output) != 1 || result.Response.Output[0].ID != item || !strings.HasPrefix(result.Response.Output[0].Arguments, arguments) {
					return zero, errTrainingDirector
				}
			}
			if emittedText != "" && (terminal.Action != emitted.Action || terminal.Speaker != emitted.Speaker || terminal.Slow != emitted.Slow || !strings.HasPrefix(terminal.Dialogue, emittedText)) {
				return zero, errTrainingDirector
			}
			if retired != nil {
				if len(retired) >= maxRealtimeResponses {
					return zero, errTrainingDirector
				}
				retired[response] = struct{}{}
			}
			return terminal, nil
		case "response.function_call_arguments.delta":
			if response == "" || header.ResponseID != response {
				return zero, errTrainingDirector
			}
			var delta struct {
				Item  string             `json:"item_id"`
				Delta realtimeTranscript `json:"delta"`
			}
			if json.Unmarshal(frame, &delta) != nil || !validRealtimeID(delta.Item) || (item != "" && item != delta.Item) {
				return zero, errTrainingDirector
			}
			text, ok := delta.Delta.decodedText()
			if !ok || len(arguments)+len(text) > 16000 {
				return zero, errTrainingDirector
			}
			item = delta.Item
			arguments += text
			if !announced || onPhrase == nil {
				continue
			}
			if direction, phrase, ok := p.streamedTowerPhrase(arguments); ok {
				if emittedText != "" && (direction.Action != emitted.Action || direction.Slow != emitted.Slow || !strings.HasPrefix(direction.Dialogue, emittedText)) {
					return zero, errTrainingDirector
				}
				if direction.Dialogue != emittedText {
					if !onPhrase(direction, phrase) {
						return zero, errTrainingDirector
					}
					emitted, emittedText = direction, direction.Dialogue
				}
			}
		case "response.output_item.added", "response.output_item.done":
			id := realtimeToolItemID(frame, "radio_scene")
			if response == "" || header.ResponseID != response || id == "" || (item != "" && item != id) {
				return zero, errTrainingDirector
			}
			item = id
			if header.Type == "response.output_item.added" {
				announced = true
			}
		case "response.function_call_arguments.done":
			if response == "" || header.ResponseID != response {
				return zero, errTrainingDirector
			}
		case "conversation.item.done":
			id := realtimeToolItemID(frame, "radio_scene")
			if response == "" || id == "" || (item != "" && item != id) {
				return zero, errTrainingDirector
			}
			item = id
		case "rate_limits.updated", "session.created":
			if !benignRealtimeEvent(header.Type, frame) {
				return zero, errTrainingDirector
			}
			continue
		default:
			return zero, errTrainingDirector
		}
	}
	return zero, errTrainingDirector
}

// directorRequest creates an out-of-conversation request from frozen input.
func (p *trainingProvider) directorRequest(input trainingInput, request string) ([]byte, error) {
	if !validRealtimeID(request) || !validRealtimeID(input.Item) || input.Turn == 0 || !utf8.ValidString(input.Text) || strings.TrimSpace(input.Text) == "" {
		return nil, errTrainingDirector
	}
	encoded, err := marshalTrainingContext(trainingDirectorContext(input))
	if err != nil {
		return nil, errTrainingDirector
	}
	return json.Marshal(object{"type": "response.create", "event_id": request, "response": object{"conversation": "none", "metadata": object{"request": request}, "output_modalities": []string{"text"}, "max_output_tokens": 1800, "tool_choice": object{"type": "function", "name": "radio_scene"}, "input": []object{{"type": "message", "role": "user", "content": []object{{"type": "input_text", "text": string(encoded)}}}}}})
}

func marshalTrainingContext(context object) ([]byte, error) {
	encode := func() ([]byte, bool) { b, err := json.Marshal(context); return b, err == nil && len(b) <= 16000 }
	if b, ok := encode(); ok {
		return b, nil
	}
	if scene, ok := context["scene"].(object); ok {
		delete(scene, "recentConversation")
		scene["historyOmitted"] = "context_capacity"
	}
	if b, ok := encode(); ok {
		return b, nil
	}
	if _, ok := context["reference"]; ok {
		delete(context, "reference")
		context["referenceOmitted"] = "context_capacity"
	}
	if b, ok := encode(); ok {
		return b, nil
	}
	if scene, ok := context["scene"].(object); ok {
		if latest, ok := scene["latestAttempt"].(object); ok {
			delete(latest, "reference")
			delete(latest, "advisory")
			latest["referenceOmitted"] = "context_capacity"
		}
	}
	if b, ok := encode(); ok {
		return b, nil
	}
	if scene, ok := context["scene"].(object); ok {
		if latest, ok := scene["latestAttempt"].(object); ok {
			scene["latestAttempt"] = object{"status": "unavailable", "stage": latest["stage"], "evidenceOmitted": "context_capacity"}
		}
	}
	if b, ok := encode(); ok {
		return b, nil
	}
	return nil, errTrainingDirector
}

// directorTerminal accepts one complete function call for the claimed response.
func (*trainingProvider) directorTerminal(raw []byte, request, response string) (trainingDirection, error) {
	var zero trainingDirection
	if len(raw) > maxLine || !utf8.Valid(raw) || !validRealtimeID(request) || !validRealtimeID(response) {
		return zero, errTrainingDirector
	}
	var event struct {
		Type     string `json:"type"`
		Response struct {
			ID       string            `json:"id"`
			Status   string            `json:"status"`
			Metadata map[string]string `json:"metadata"`
			Output   []struct {
				Type      string `json:"type"`
				ID        string `json:"id"`
				Name      string `json:"name"`
				Arguments string `json:"arguments"`
			} `json:"output"`
		} `json:"response"`
	}
	if json.Unmarshal(raw, &event) != nil || event.Type != "response.done" || event.Response.ID != response || event.Response.Status != "completed" || event.Response.Metadata["request"] != request || len(event.Response.Output) != 1 {
		return zero, errTrainingDirector
	}
	call := event.Response.Output[0]
	if call.Type != "function_call" || !validRealtimeID(call.ID) || call.Name != "radio_scene" || len(call.Arguments) > 16000 || !utf8.ValidString(call.Arguments) {
		return zero, errTrainingDirector
	}
	decoder := json.NewDecoder(strings.NewReader(call.Arguments))
	token, err := decoder.Token()
	if err != nil || token != json.Delim('{') {
		return zero, errTrainingDirector
	}
	seen := map[string]bool{}
	var d trainingDirection
	for decoder.More() {
		keyToken, e := decoder.Token()
		if e != nil {
			return zero, errTrainingDirector
		}
		key, ok := keyToken.(string)
		if !ok || seen[key] {
			return zero, errTrainingDirector
		}
		seen[key] = true
		var value json.RawMessage
		if decoder.Decode(&value) != nil || string(value) == "null" {
			return zero, errTrainingDirector
		}
		if key != "slow" {
			var text realtimeTranscript
			if json.Unmarshal(value, &text) != nil {
				return zero, errTrainingDirector
			}
			if _, valid := text.decodedText(); !valid {
				return zero, errTrainingDirector
			}
		}
		switch key {
		case "action":
			err = json.Unmarshal(value, &d.Action)
		case "speaker":
			err = json.Unmarshal(value, &d.Speaker)
		case "slow":
			err = json.Unmarshal(value, &d.Slow)
		case "context":
			err = json.Unmarshal(value, &d.Context)
		case "dialogue":
			err = json.Unmarshal(value, &d.Dialogue)
		default:
			return zero, errTrainingDirector
		}
		if err != nil {
			return zero, errTrainingDirector
		}
	}
	if _, err = decoder.Token(); err != nil || len(seen) != 5 {
		return zero, errTrainingDirector
	}
	var extra any
	if decoder.Decode(&extra) != io.EOF {
		return zero, errTrainingDirector
	}
	if !utf8.ValidString(d.Context) || !utf8.ValidString(d.Dialogue) || utf8.RuneCountInString(d.Context) > 400 || utf8.RuneCountInString(d.Dialogue) > 1600 {
		return zero, errTrainingDirector
	}
	if !validTrainingDirection(d) {
		return zero, errTrainingDirector
	}
	return d, nil
}

// The service invokes this only after the matching commit and final join.
func usesTrainingInput(provider voiceProvider) bool {
	switch provider.(type) {
	case *trainingProvider, trainingFinalReceiver:
		return true
	default:
		return false
	}
}

type trainingFinalReceiver interface {
	acceptTrainingFinal(op *voiceOperation, peer *voiceAttachment, epoch *deliveryEpoch, turn uint64, item, text string) bool
}

type trainingInput struct {
	Operation   *voiceOperation
	Peer        *voiceAttachment
	Epoch       *deliveryEpoch
	Turn        uint64
	Item, Text  string
	Scene       trainingSceneContext
	Interrupted object
	Draft       bool
	DraftFence  *atomic.Bool
}

type trainingDirectorResult struct {
	input     trainingInput
	direction trainingDirection
}

type trainingStreamEvent struct {
	input     trainingInput
	direction trainingDirection
	phrase    string
}

type trainingAssessmentRecord struct {
	ID              trainingTurnID
	Summary, Result string
}

// trainingProvider owns all required sockets. Its input channel is a bounded
// private handoff for the future Director; it cannot itself create a response.
type trainingProvider struct {
	transcription    *realtimeProvider
	director         *websocket.Conn
	directorMu       sync.Mutex
	directorOpen     func(context.Context) (*websocket.Conn, error)
	directorRecovery chan struct{}
	directorClosed   bool
	credentialsClose func()
	instructor       *realtimeProvider
	inputs           chan trainingInput
	assessor         voiceruntime.PrivateTaskWorker[trainingAssessmentJob, trainingAssessmentVerdict]
	closeOnce        sync.Once
}

func (p *trainingProvider) installDirectorRecovery(open func(context.Context) (*websocket.Conn, error)) {
	p.directorMu.Lock()
	p.directorOpen = open
	p.directorMu.Unlock()
}

func (p *trainingProvider) cancelDirector() bool {
	p.directorMu.Lock()
	defer p.directorMu.Unlock()
	if p.directorOpen == nil || p.director == nil {
		return false
	}
	select {
	case p.directorRecovery <- struct{}{}:
		p.director.CloseNow()
		return true
	default:
		return false
	}
}

func (p *trainingProvider) recoverDirector(ctx context.Context) error {
	p.directorMu.Lock()
	open := p.directorOpen
	p.directorMu.Unlock()
	if open == nil {
		return errTrainingDirector
	}
	conn, err := open(ctx)
	if err != nil || conn == nil {
		return errTrainingDirector
	}
	if ctx.Err() != nil {
		conn.CloseNow()
		return ctx.Err()
	}
	p.directorMu.Lock()
	if ctx.Err() != nil || p.directorClosed {
		p.directorMu.Unlock()
		conn.CloseNow()
		return errTrainingDirector
	}
	p.director = conn
	p.directorMu.Unlock()
	return nil
}

func newTrainingProvider(sockets map[string]*websocket.Conn) (*trainingProvider, error) {
	trans, director, instructor := sockets["transcription"], sockets["director"], sockets["instructor"]
	if trans == nil || director == nil || instructor == nil || trans == director || trans == instructor || director == instructor {
		for _, socket := range sockets {
			if socket != nil {
				socket.CloseNow()
			}
		}
		return nil, errPersonalSetup
	}
	transcription := newRealtimeProvider(trans)
	transcription.trainingInput = true
	return &trainingProvider{transcription: transcription, director: director, directorRecovery: make(chan struct{}, 1), instructor: newRealtimeProvider(instructor), inputs: make(chan trainingInput, 1)}, nil
}

func (p *trainingProvider) acceptTrainingInput(input trainingInput) bool {
	select {
	case p.inputs <- input:
		return true
	default:
		return false
	}
}

func (p *trainingProvider) writeAction(ctx context.Context, a providerAction) error {
	if a.kind == providerCreate || a.isInterruption() {
		return p.instructor.writeAction(ctx, a)
	}
	if a.kind != providerAppend && a.kind != providerCommit && a.kind != providerClear {
		return errors.New("invalid training transcription action")
	}
	return p.transcription.writeAction(ctx, a)
}

func (p *trainingProvider) retireHistoryEdit(edit historyEdit, id providerActionID) {
	p.instructor.retireHistoryEdit(edit, id)
}

func (p *trainingProvider) run(ctx context.Context, emit func(providerFact) bool) error {
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	p.startAssessor(ctx, emit)
	errs := make(chan error, 3)
	go func() {
		errs <- p.transcription.run(ctx, func(f providerFact) bool {
			switch f.kind {
			case factCommitted, factCleared, factInputError, factPilotFinal, factPilotPartial:
				return emit(f)
			default:
				return true
			}
		})
	}()
	go func() {
		p.directorMu.Lock()
		conn := p.director
		p.directorMu.Unlock()
		if conn == nil {
			errs <- errTrainingDirector
			return
		}
		events, stopPump := directorReadPump(ctx, conn)
		defer func() { stopPump() }()
		retired := make(map[string]struct{})
		recoverConnection := func() error {
			stopPump()
			if err := p.recoverDirector(ctx); err != nil {
				return err
			}
			p.directorMu.Lock()
			conn = p.director
			p.directorMu.Unlock()
			if conn == nil {
				return errTrainingDirector
			}
			events, stopPump = directorReadPump(ctx, conn)
			retired = make(map[string]struct{})
			if !emit(providerFact{kind: factTrainingRecovered}) {
				return ctx.Err()
			}
			return nil
		}
		for {
			select {
			case <-ctx.Done():
				errs <- ctx.Err()
				return
			case received := <-events:
				if received.err != nil {
					select {
					case <-p.directorRecovery:
						if err := recoverConnection(); err != nil {
							errs <- err
							return
						}
						continue
					default:
						errs <- received.err
						return
					}
				}
				var event directorEventHeader
				if received.kind != websocket.MessageText || !utf8.Valid(received.frame) || json.Unmarshal(received.frame, &event) != nil || (!benignRealtimeEvent(event.Type, received.frame) && !retiredDirectorEvent(event, received.frame, retired)) {
					errs <- errTrainingDirector
					return
				}
			case <-p.directorRecovery:
				if err := recoverConnection(); err != nil {
					errs <- err
					return
				}
			case input := <-p.inputs:
				if input.Epoch.revoked.Load() || input.Operation.ctx.Err() != nil || (input.DraftFence != nil && input.DraftFence.Load()) {
					continue
				}
				direction, err := p.exchangeDirectorRead(ctx, conn, events, retired, input, fmt.Sprintf("training-%d", input.Turn), func(direction trainingDirection, phrase string) bool {
					if input.Epoch.revoked.Load() || input.Operation.ctx.Err() != nil || (input.DraftFence != nil && input.DraftFence.Load()) {
						return true
					}
					return emit(providerFact{kind: factTrainingStream, stream: &trainingStreamEvent{input: input, direction: direction, phrase: phrase}})
				})
				if err != nil {
					if ctx.Err() == nil {
						select {
						case <-p.directorRecovery:
							if e := recoverConnection(); e != nil {
								errs <- e
								return
							}
							continue
						default:
						}
					}
					errs <- err
					return
				}
				if input.Epoch.revoked.Load() || input.Operation.ctx.Err() != nil || (input.DraftFence != nil && input.DraftFence.Load()) {
					continue
				}
				kind := factTrainingDirection
				if input.Draft {
					kind = factTrainingDraft
				}
				if !emit(providerFact{kind: kind, direction: &trainingDirectorResult{input: input, direction: direction}}) {
					errs <- ctx.Err()
					return
				}
			}
		}
	}()
	go func() {
		errs <- p.instructor.run(ctx, func(f providerFact) bool { f.instructor = true; return emit(f) })
	}()
	select {
	case err := <-errs:
		return err
	case <-ctx.Done():
		return ctx.Err()
	}
}

func (p *trainingProvider) close() {
	p.closeOnce.Do(func() {
		p.assessor.Close()
		p.transcription.close()
		p.directorMu.Lock()
		director := p.director
		p.director = nil
		p.directorOpen = nil
		p.directorClosed = true
		closeCredentials := p.credentialsClose
		p.credentialsClose = nil
		p.directorMu.Unlock()
		if closeCredentials != nil {
			closeCredentials()
		}
		if director != nil {
			director.CloseNow()
		}
		p.instructor.close()
	})
}

func (s personalSetup) connectTrainingProvider(ctx context.Context, _ object) (streamingProvider, error) {
	sockets, credential, err := s.connectTrainingWithCapabilities(ctx)
	if err != nil {
		return nil, err
	}
	p, err := newTrainingProvider(sockets)
	if err != nil {
		credential.close()
		return nil, err
	}
	p.installAssessor(credential.openAssessor)
	p.installDirectorRecovery(credential.openDirector)
	p.credentialsClose = credential.close
	return p, nil
}
