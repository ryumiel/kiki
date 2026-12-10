package voice

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"strings"
	"unicode/utf8"

	"github.com/coder/websocket"
)

const trainingAssessmentTool = "private_assessment"

var errTrainingAssessment = errors.New("training assessment unavailable")

type trainingAssessmentJob struct {
	input trainingInput
	id    trainingTurnID
}
type trainingAssessmentResult struct {
	job             trainingAssessmentJob
	summary, result string
}

type trainingAssessmentVerdict struct {
	summary, result string
}

func (p *trainingProvider) installAssessor(open func(context.Context) (*websocket.Conn, error)) {
	p.assessor.install(open)
}

func (p *trainingProvider) enqueueAssessment(ctx context.Context, job trainingAssessmentJob) bool {
	return p.assessor.enqueue(ctx, job)
}

func (p *trainingProvider) startAssessor(ctx context.Context, emit func(providerFact) bool) {
	go p.assessor.run(ctx, func(ctx context.Context, conn *websocket.Conn, job trainingAssessmentJob) (trainingAssessmentVerdict, error) {
		summary, result, err := p.exchangeAssessor(ctx, conn, job.input, fmt.Sprintf("assessment-%d", job.input.Turn))
		return trainingAssessmentVerdict{summary: summary, result: result}, err
	}, func(job trainingAssessmentJob, verdict trainingAssessmentVerdict, err error) bool {
		if err != nil {
			verdict = trainingAssessmentVerdict{result: "unavailable"}
		}
		return emit(providerFact{kind: factTrainingAssessment, assessment: &trainingAssessmentResult{
			job: job, summary: verdict.summary, result: verdict.result,
		}})
	})
}

func (p *trainingProvider) exchangeAssessor(ctx context.Context, conn *websocket.Conn, input trainingInput, request string) (string, string, error) {
	raw, err := p.assessorRequest(input, request)
	if err != nil {
		return "", "", errTrainingAssessment
	}
	arguments, err := exchangePrivateTextTask(ctx, conn, raw, request, trainingAssessmentTool)
	if err != nil {
		return "", "", errTrainingAssessment
	}
	return decodeTrainingAssessment(arguments)
}

func (p *trainingProvider) assessorRequest(input trainingInput, request string) ([]byte, error) {
	if !validRealtimeID(request) || input.Turn == 0 || !utf8.ValidString(input.Text) || strings.TrimSpace(input.Text) == "" {
		return nil, errTrainingAssessment
	}
	var pending any
	if input.Scene.Pending != "" {
		pending = input.Scene.Pending
	}
	context := object{"phase": "released", "scene": object{"stage": input.Scene.Stage, "pending": pending}, "finalTranscript": object{"text": input.Text, "unclear": false}, "lesson": object{"initial": trainingLessonInitial, "readback": trainingLessonReadback}, "policy": trainingLessonPolicy, "reference": p.trainingReference(input)}
	encoded, err := marshalTrainingContext(context)
	if err != nil {
		return nil, errTrainingAssessment
	}
	return privateTextTaskRequest(request, trainingAssessmentTool, string(encoded))
}

func decodeTrainingAssessment(arguments string) (string, string, error) {
	decoder := json.NewDecoder(strings.NewReader(arguments))
	token, err := decoder.Token()
	if err != nil || token != json.Delim('{') {
		return "", "", errTrainingAssessment
	}
	seen := map[string]bool{}
	summary, result := "", ""
	for decoder.More() {
		keyToken, e := decoder.Token()
		if e != nil {
			return "", "", errTrainingAssessment
		}
		key, ok := keyToken.(string)
		if !ok || seen[key] {
			return "", "", errTrainingAssessment
		}
		seen[key] = true
		var value realtimeTranscript
		if decoder.Decode(&value) != nil {
			return "", "", errTrainingAssessment
		}
		text, valid := value.decodedText()
		if !valid {
			return "", "", errTrainingAssessment
		}
		switch key {
		case "summary":
			summary = text
		case "result":
			result = text
		default:
			return "", "", errTrainingAssessment
		}
	}
	if _, err = decoder.Token(); err != nil || len(seen) != 2 || utf8.RuneCountInString(summary) > 600 {
		return "", "", errTrainingAssessment
	}
	var extra any
	if decoder.Decode(&extra) != io.EOF {
		return "", "", errTrainingAssessment
	}
	switch result {
	case "correct", "needs_practice", "unclear", "conversation":
	default:
		return "", "", errTrainingAssessment
	}
	return summary, result, nil
}
