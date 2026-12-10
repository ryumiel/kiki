package voice

import (
	"context"
	"encoding/json"
)

func (s personalSetup) runClientActivityModel(ctx context.Context, instructions, input string, schema object, preview func(string) bool) (object, error) {
	const toolName = "activity_result"
	access, err := s.source.load(ctx, s.authPath)
	if err != nil {
		return nil, err
	}
	format := object{"type": "audio/pcm", "rate": personalRate}
	session := object{
		"type": "realtime", "model": personalModel, "instructions": instructions,
		"tools":     []object{{"type": "function", "name": toolName, "parameters": schema}},
		"reasoning": object{"effort": "minimal"}, "output_modalities": []string{"text"},
		"audio": object{
			"input":  object{"format": format, "transcription": nil, "turn_detection": nil},
			"output": object{"format": format, "voice": personalVoice},
		},
	}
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
	arguments, err := exchangeTextTask(ctx, conn, raw, request, toolName, preview)
	if err != nil {
		return nil, err
	}
	var result object
	if !uniqueCapabilityFields([]byte(arguments)) || json.Unmarshal([]byte(arguments), &result) != nil || result == nil {
		return nil, errPrivateTextTask
	}
	return result, nil
}

func synthesizeClientActivity(ctx context.Context, text string, slow bool) ([]byte, error) {
	if wait := trainingRoleDrainWait(); wait != nil {
		release, err := wait(ctx)
		if err != nil {
			return nil, err
		}
		if release == nil {
			return nil, errTrainingVoice
		}
		defer release()
		ctx = context.WithValue(ctx, reservedRoleLease{}, true)
	}
	voice, err := openTrainingRoleVoice(ctx)
	if err != nil {
		return nil, err
	}
	defer voice.Close()
	return voice.Synthesize(ctx, text, slow)
}
