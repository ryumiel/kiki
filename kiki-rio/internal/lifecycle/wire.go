package lifecycle

import (
	"bufio"
	"bytes"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"strconv"
	"strings"
	"unicode"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

const wireVersion = 1
const maxFrame = 64 * 1024
const maxAddressLength = 255
const shutdownImpact = "Stopping Rio ends the conversation for everyone."

var errFrameTooLarge = errors.New("control frame exceeds limit")

type request struct {
	Type     string `json:"type"`
	Version  int    `json:"version"`
	Instance string `json:"instance,omitempty"`
	Revision string `json:"revision,omitempty"`
	ID       string `json:"id,omitempty"`
	Address  string `json:"address,omitempty"`
	Value    *bool  `json:"value,omitempty"`
}

type Client struct {
	ID    string `json:"id"`
	Label string `json:"label"`
}

type Status struct {
	Type           string    `json:"type"`
	Version        int       `json:"version"`
	Instance       string    `json:"instance"`
	State          string    `json:"state"`
	Address        string    `json:"address,omitempty"`
	Listen         string    `json:"listen,omitempty"`
	Provider       string    `json:"provider,omitempty"`
	PairingProfile string    `json:"profile,omitempty"`
	ActivityOwner  string    `json:"owner,omitempty"`
	Roster         string    `json:"roster"`
	Revision       string    `json:"revision,omitempty"`
	Clients        *[]Client `json:"clients,omitempty"`
	Impact         string    `json:"impact"`
}

type receipt struct {
	Type     string `json:"type"`
	Version  int    `json:"version"`
	Instance string `json:"instance"`
}

func readFrame(r *bufio.Reader, value any) (map[string]json.RawMessage, error) {
	line, err := r.ReadSlice('\n')
	if err != nil {
		return nil, err
	}
	if len(line) > maxFrame || !utf8.Valid(line) {
		return nil, errors.New("invalid control frame")
	}
	return decodeFields(line, value)
}

func decodeFields(line []byte, value any) (map[string]json.RawMessage, error) {
	// Reject duplicate and noncanonical keys before interpreting a request.
	decoder := json.NewDecoder(bytes.NewReader(line))
	if start, err := decoder.Token(); err != nil || start != json.Delim('{') {
		return nil, errors.New("control frame must be an object")
	}
	fields := make(map[string]json.RawMessage)
	for decoder.More() {
		key, err := decoder.Token()
		if err != nil {
			return nil, err
		}
		name, ok := key.(string)
		if !ok || !canonicalField(name) || fields[name] != nil {
			return nil, errors.New("invalid or repeated control field")
		}
		var raw json.RawMessage
		if err := decoder.Decode(&raw); err != nil {
			return nil, err
		}
		if bytes.Equal(raw, []byte("null")) {
			return nil, errors.New("null control field")
		}
		fields[name] = raw
	}
	decoder = json.NewDecoder(bytes.NewReader(line))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(value); err != nil {
		return nil, err
	}
	if err := decoder.Decode(new(any)); !errors.Is(err, io.EOF) {
		return nil, errors.New("trailing control data")
	}
	return fields, nil
}

func canonicalField(name string) bool {
	if name == "" {
		return false
	}
	for i := range len(name) {
		if name[i] < 'a' || name[i] > 'z' {
			return false
		}
	}
	return true
}

func writeFrame(w io.Writer, value any) error {
	line, err := json.Marshal(value)
	if err != nil {
		return err
	}
	if len(line)+1 > maxFrame {
		return errFrameTooLarge
	}
	n, err := w.Write(append(line, '\n'))
	if err == nil && n != len(line)+1 {
		return io.ErrShortWrite
	}
	return err
}

func validManagedProvider(provider, profile string) bool {
	return provider == "deterministic" || provider == "openai" || (provider == "grok" && profile != "")
}

func readStatus(r *bufio.Reader) (Status, error) {
	var s Status
	fields, err := readFrame(r, &s)
	if err != nil {
		return Status{}, err
	}
	_, invalidInstance := hex.DecodeString(s.Instance)
	if s.Type != "status" || s.Version != wireVersion || len(s.Instance) != 32 ||
		invalidInstance != nil || s.Instance != strings.ToLower(s.Instance) || s.Impact != shutdownImpact {
		return Status{}, errors.New("incompatible Rio control status")
	}
	switch s.State {
	case "ready":
		count := 11
		if _, present := fields["profile"]; present {
			count++
			if !pairing.ValidProfile(s.PairingProfile) {
				return Status{}, errors.New("invalid protected Rio profile")
			}
		}
		if _, present := fields["owner"]; present {
			count++
			if s.ActivityOwner != "required" || s.PairingProfile == "" || s.Provider != "openai" {
				return Status{}, errors.New("invalid activity owner requirement")
			}
		}
		if len(fields) != count || !validTextLength(s.Address, maxAddressLength) ||
			!validTextLength(s.Listen, maxAddressLength) || !validManagedProvider(s.Provider, s.PairingProfile) {
			return Status{}, errors.New("Rio ready status has no verified configuration")
		}
		if err := validateRoster(s, fields["clients"]); err != nil {
			return Status{}, err
		}
	case "starting", "stopping":
		if len(fields) != 6 || s.Roster != "unavailable" {
			return Status{}, errors.New("non-ready Rio reported actionable status")
		}
	default:
		return Status{}, fmt.Errorf("unknown Rio state %q", s.State)
	}
	return s, nil
}

func validateRoster(s Status, raw json.RawMessage) error {
	revision, err := strconv.ParseUint(s.Revision, 10, 64)
	if err != nil || strconv.FormatUint(revision, 10) != s.Revision ||
		s.Roster != "standalone" || s.Clients == nil || len(*s.Clients) > voice.MaxVoiceAttachments {
		return errors.New("invalid standalone roster")
	}
	var clients []json.RawMessage
	if err := json.Unmarshal(raw, &clients); err != nil {
		return err
	}
	seen := make(map[string]bool, len(clients))
	for _, raw := range clients {
		var client Client
		fields, err := decodeFields(raw, &client)
		if err != nil || len(fields) != 2 || !validTextLength(client.ID, 20) ||
			!validTextLength(client.Label, 128) || strings.ContainsFunc(client.Label, func(r rune) bool {
			return unicode.IsControl(r) || r == '\u2028' || r == '\u2029'
		}) || seen[client.ID] {
			return errors.New("invalid standalone client")
		}
		seen[client.ID] = true
	}
	return nil
}

// JSON Schema counts Unicode code points. The frame itself is bounded in bytes.
func validTextLength(value string, limit int) bool {
	return value != "" && utf8.RuneCountInString(value) <= limit
}

func query(c stream, r *bufio.Reader) (Status, error) {
	if err := writeFrame(c, request{Type: "status", Version: wireVersion}); err != nil {
		return Status{}, err
	}
	return readStatus(r)
}
