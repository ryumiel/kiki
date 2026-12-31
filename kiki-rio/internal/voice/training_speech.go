package voice

import (
	"strings"
	"unicode/utf8"
)

// A final teaching line uses tower for all radio agencies.
type trainingLine struct {
	SpeakerRole string `json:"speaker_role"`
	Line        string `json:"line"`
}

func (s *voiceService) speakTrainingLine(reply *activityReply, line trainingLine) {
	if (line.SpeakerRole != "instructor" && line.SpeakerRole != "tower") ||
		strings.ContainsRune(line.Line, 0) || !utf8.ValidString(line.Line) || strings.TrimSpace(line.Line) == "" || utf8.RuneCountInString(line.Line) > 1600 {
		s.failActivityReply(reply)
		return
	}
	s.speakActivityReply(reply, line.Line, line.SpeakerRole)
}
