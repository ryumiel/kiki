package lifecycle

import (
	"bufio"
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"strings"
	"unicode/utf8"
)

const wireVersion = 1
const maxFrame = 64 * 1024
const shutdownImpact = "Stopping Rio ends the conversation for everyone."

type request struct {
	Type     string `json:"type"`
	Version  int    `json:"version"`
	Instance string `json:"instance,omitempty"`
	Revision string `json:"revision,omitempty"`
}

type Client struct {
	ID    string `json:"id"`
	Label string `json:"label"`
}

type Status struct {
	Type     string    `json:"type"`
	Version  int       `json:"version"`
	Instance string    `json:"instance"`
	State    string    `json:"state"`
	Address  string    `json:"address,omitempty"`
	Listen   string    `json:"listen,omitempty"`
	Provider string    `json:"provider,omitempty"`
	Roster   string    `json:"roster"`
	Revision string    `json:"revision,omitempty"`
	Clients  *[]Client `json:"clients,omitempty"`
	Impact   string    `json:"impact"`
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
		if !ok || name != strings.ToLower(name) || fields[name] != nil {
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

func writeFrame(w io.Writer, value any) error {
	line, err := json.Marshal(value)
	if err != nil {
		return err
	}
	if len(line)+1 > maxFrame {
		return errors.New("control frame exceeds limit")
	}
	n, err := w.Write(append(line, '\n'))
	if err == nil && n != len(line)+1 {
		return io.ErrShortWrite
	}
	return err
}

func readStatus(r *bufio.Reader) (Status, error) {
	var s Status
	_, err := readFrame(r, &s)
	if err != nil {
		return Status{}, err
	}
	if s.Type != "status" || s.Version != wireVersion || s.Instance == "" || s.Impact != shutdownImpact {
		return Status{}, errors.New("incompatible Rio control status")
	}
	switch s.State {
	case "ready":
		if s.Address == "" || s.Listen == "" || s.Provider == "" {
			return Status{}, errors.New("Rio ready status has no verified configuration")
		}
	case "starting", "stopping":
		if s.Address != "" || s.Listen != "" || s.Provider != "" {
			return Status{}, errors.New("non-ready Rio reported a voice endpoint")
		}
	default:
		return Status{}, fmt.Errorf("unknown Rio state %q", s.State)
	}
	switch s.Roster {
	case "standalone":
		if s.Revision == "" || s.Clients == nil {
			return Status{}, errors.New("incomplete standalone roster")
		}
		for _, client := range *s.Clients {
			if client.ID == "" || client.Label == "" {
				return Status{}, errors.New("invalid standalone client")
			}
		}
	case "unavailable":
		if s.Revision != "" || s.Clients != nil {
			return Status{}, errors.New("unavailable roster has membership data")
		}
	default:
		return Status{}, errors.New("unknown roster scope")
	}
	return s, nil
}

func query(c stream, r *bufio.Reader) (Status, error) {
	if err := writeFrame(c, request{Type: "status", Version: wireVersion}); err != nil {
		return Status{}, err
	}
	return readStatus(r)
}
