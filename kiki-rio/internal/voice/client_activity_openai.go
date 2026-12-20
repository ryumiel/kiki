package voice

import (
	"context"
	"encoding/json"
	"errors"
)

func (s personalSetup) runClientActivityModel(ctx context.Context, instructions, input string, schema object, preview func(string) bool) (object, error) {
	arguments, err := s.runPrivateTextModel(ctx, "activity_result", instructions, input, schema, activityTextArgumentLimit, preview)
	if err != nil {
		return nil, err
	}
	var result object
	if json.Unmarshal(arguments, &result) != nil || result == nil {
		return nil, errPrivateTextTask
	}
	return result, nil
}

func (s personalSetup) runPrivateTextModel(ctx context.Context, toolName, instructions, input string, schema object, argumentLimit int, preview func(string) bool) ([]byte, error) {
	access, err := s.source.load(ctx, s.authPath)
	if err != nil {
		return nil, err
	}
	session := personalTextSession(instructions, []object{{"type": "function", "name": toolName, "parameters": schema}})
	conn, err := s.openActivityText(ctx, access, session)
	if err != nil {
		return nil, err
	}
	defer conn.CloseNow()
	request := newConversationID()
	raw, err := privateTextTaskRequest(request, toolName, input)
	if err != nil {
		return nil, err
	}
	arguments, err := exchangeTextTask(ctx, conn, raw, request, toolName, argumentLimit, preview)
	if err != nil {
		return nil, err
	}
	rawArguments := []byte(arguments)
	if !uniqueCapabilityFields(rawArguments) {
		return nil, errPrivateTextTask
	}
	return rawArguments, nil
}

func (s personalSetup) runSessionPrivateModel(ctx context.Context, instructions, input string) (string, error) {
	// The function only carries the result. The isolated exchange exposes no external tools.
	schema := object{
		"type": "object", "additionalProperties": false, "required": []string{"text"},
		"properties": object{"text": object{"type": "string", "minLength": 1, "maxLength": privateTaskMaxText}},
	}
	arguments, err := s.runPrivateTextModel(ctx, "private_task_result", instructions, input, schema, maxLine, nil)
	var result map[string]json.RawMessage
	var text string
	if err != nil || json.Unmarshal(arguments, &result) != nil || len(result) != 1 ||
		!validScalarJSONString(result["text"]) || json.Unmarshal(result["text"], &text) != nil ||
		!privateTaskText(text, privateTaskMaxText) {
		return "", errPrivateTextTask
	}
	return text, nil
}

// Expiry while acquiring a voice interrupts dispatch. A backend's own
// timeout or an error after Synthesize starts is still an output failure.
func activityVoiceSetupError(ctx context.Context, err error) error {
	if ctx.Err() == context.DeadlineExceeded && errors.Is(err, context.DeadlineExceeded) {
		return context.Canceled
	}
	return err
}

func synthesizeClientActivity(ctx context.Context, text string, slow bool) ([]byte, error) {
	if wait := trainingRoleDrainWait(); wait != nil {
		release, err := wait(ctx)
		if err != nil {
			return nil, activityVoiceSetupError(ctx, err)
		}
		if release == nil {
			return nil, errTrainingVoice
		}
		defer release()
		ctx = context.WithValue(ctx, reservedRoleLease{}, true)
	}
	return synthesizeOpenedActivity(ctx, text, slow, openTrainingRoleVoice)
}

func synthesizeOpenedActivity(ctx context.Context, text string, slow bool, open func(context.Context) (trainingRoleVoice, error)) ([]byte, error) {
	voice, err := open(ctx)
	if err != nil {
		return nil, activityVoiceSetupError(ctx, err)
	}
	defer voice.Close()
	// Opening the voice can outlive the dispatch admission. No synthesis
	// has failed here: keep interruption handling for a later valid replay.
	if ctx.Err() != nil || !activitySourcesValid(ctx) {
		return nil, context.Canceled
	}
	return voice.Synthesize(ctx, text, slow)
}

func personalTextSession(instructions string, tools []object) object {
	format := object{"type": "audio/pcm", "rate": personalRate}
	return object{
		"type": "realtime", "model": personalModel, "instructions": instructions,
		"tools":     tools,
		"reasoning": object{"effort": "minimal"}, "output_modalities": []string{"text"},
		"audio": object{
			"input":  object{"format": format, "transcription": nil, "turn_detection": nil},
			"output": object{"format": format, "voice": personalVoice},
		},
	}
}
