// Package voicepcm encodes individual v4 PCM messages (contracts/rio-voice-v4.json).
// Sessions enforce direction, leases, continuity and final counts.
package voicepcm

import (
	"encoding/binary"
	"encoding/hex"
	"errors"
	"math"
)

type Kind byte

const (
	Input      Kind = 1
	Output     Kind = 2
	header          = 25
	MaxSamples      = 480
)

type Frame struct {
	Kind        Kind
	OperationID string
	StreamID    uint32
	StartSample uint32
	Samples     []int16
}

func (f Frame) validate(count int) error {
	switch {
	case f.Kind != Input && f.Kind != Output:
		return errors.New("unknown PCM kind")
	case f.StreamID == 0 || f.StreamID > math.MaxInt32:
		return errors.New("expected a positive 31-bit stream ID")
	case f.StartSample > math.MaxInt32:
		return errors.New("expected a 31-bit sample offset")
	case count < 1 || count > MaxSamples:
		return errors.New("expected 1–480 PCM samples")
	}
	return nil
}

func (f Frame) Encode() ([]byte, error) {
	if err := f.validate(len(f.Samples)); err != nil {
		return nil, err
	}
	if len(f.OperationID) != 32 {
		return nil, errors.New("expected 32 operation ID digits")
	}
	id, err := hex.DecodeString(f.OperationID)
	if err != nil || hex.EncodeToString(id) != f.OperationID {
		return nil, errors.New("expected lowercase hexadecimal operation ID")
	}
	b := make([]byte, header+2*len(f.Samples))
	b[0] = byte(f.Kind)
	copy(b[1:17], id)
	binary.LittleEndian.PutUint32(b[17:21], f.StreamID)
	binary.LittleEndian.PutUint32(b[21:header], f.StartSample)
	for i, sample := range f.Samples {
		binary.LittleEndian.PutUint16(b[header+2*i:], uint16(sample))
	}
	return b, nil
}

func Decode(b []byte) (Frame, error) {
	if len(b) < header {
		return Frame{}, errors.New("truncated PCM header")
	}
	payload := b[header:]
	if len(payload)%2 != 0 {
		return Frame{}, errors.New("incomplete PCM sample")
	}
	f := Frame{
		Kind:        Kind(b[0]),
		StreamID:    binary.LittleEndian.Uint32(b[17:21]),
		StartSample: binary.LittleEndian.Uint32(b[21:header]),
	}
	if err := f.validate(len(payload) / 2); err != nil {
		return Frame{}, err
	}
	f.OperationID = hex.EncodeToString(b[1:17])
	f.Samples = make([]int16, len(payload)/2)
	for i := range f.Samples {
		f.Samples[i] = int16(binary.LittleEndian.Uint16(payload[2*i:]))
	}
	return f, nil
}
