package voice

import (
	"maps"
	"slices"
	"strings"
	"unicode/utf8"
)

const maxSpokenLine = 1600

type trainingLine struct {
	SpeakerRole string `json:"speaker_role"`
	Line        string `json:"line"`
}

func (out conversationOutput) lineSchema() object {
	properties := object{"line": object{"type": "string", "maxLength": maxSpokenLine}}
	required := []string{"line"}
	if out.Voices != nil {
		properties["speaker_role"] = object{"type": "string", "enum": slices.Sorted(maps.Keys(out.Voices))}
		required = []string{"speaker_role", "line"}
	}
	return object{"type": "object", "additionalProperties": false, "required": required, "properties": properties}
}

func (out conversationOutput) line(result object) (trainingLine, bool) {
	text, ok := result["line"].(string)
	role, hasRole := result["speaker_role"].(string)
	if !ok || out.Voices == nil && len(result) != 1 || out.Voices != nil && (!hasRole || len(result) != 2) {
		return trainingLine{}, false
	}
	line := trainingLine{role, text}
	_, valid := out.voice(line)
	return line, valid
}

func (out conversationOutput) voice(line trainingLine) (string, bool) {
	if !out.valid() || strings.ContainsRune(line.Line, 0) || !utf8.ValidString(line.Line) ||
		strings.TrimSpace(line.Line) == "" || utf8.RuneCountInString(line.Line) > maxSpokenLine {
		return "", false
	}
	if out.Voices == nil {
		return "", line.SpeakerRole == ""
	}
	voice, ok := out.Voices[line.SpeakerRole]
	return voice, ok
}

func (s *voiceService) speakTrainingLine(reply *activityReply, line trainingLine) {
	l := reply.request.exercise
	if !s.currentExercise(l) || s.config.activitySpeech == nil {
		s.failActivityReply(reply)
		return
	}
	voice, ok := l.output.voice(line)
	if !ok {
		s.failActivityReply(reply)
		return
	}
	s.speakActivityReply(reply, line.Line, line.SpeakerRole, voice)
}
