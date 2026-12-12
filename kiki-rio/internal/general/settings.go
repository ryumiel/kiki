// Package general defines the value shared by the pairing store and turn owner.
package general

import (
	"encoding/hex"
	"strings"
	"unicode/utf8"
)

type Settings struct {
	Profile string `json:"user_profile"`
	Persona string `json:"ai_persona"`
	Detail  string `json:"response_detail"`
}

type Snapshot struct {
	Revision string   `json:"revision"`
	Settings Settings `json:"settings"`
}

func (s Settings) Valid() bool {
	valid := func(v string) bool { return len(v) <= 2048 && utf8.ValidString(v) && !strings.ContainsRune(v, 0) }
	return valid(s.Profile) && valid(s.Persona) && (s.Detail == "brief" || s.Detail == "detailed")
}

func (s Snapshot) Valid() bool {
	_, err := hex.DecodeString(s.Revision)
	return err == nil && len(s.Revision) == 32 && strings.ToLower(s.Revision) == s.Revision && s.Settings.Valid()
}
