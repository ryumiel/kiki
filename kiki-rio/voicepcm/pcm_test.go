package voicepcm

import (
	"bytes"
	"encoding/hex"
	"encoding/json"
	"math"
	"os"
	"reflect"
	"strings"
	"testing"
)

type wire struct {
	Hex   string
	Zeros int `json:"append_zero_samples"`
}

func (w wire) bytes(t *testing.T) []byte {
	t.Helper()
	b, err := hex.DecodeString(w.Hex + strings.Repeat("0000", w.Zeros))
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func TestVectors(t *testing.T) {
	data, err := os.ReadFile("../../contracts/fixtures/rio-voice-v4.json")
	if err != nil {
		t.Fatal(err)
	}
	var v struct {
		PCM []struct {
			wire
			Kind        string
			OperationID string `json:"operation_id"`
			StreamID    uint32 `json:"stream_id"`
			StartSample uint32 `json:"start_sample"`
			Samples     []int16
		}
		Invalid    []wire   `json:"invalid_pcm"`
		InvalidIDs []string `json:"invalid_operation_ids"`
		Session    []wire
	}
	if err := json.Unmarshal(data, &v); err != nil {
		t.Fatal(err)
	}
	if len(v.PCM) != 3 || len(v.Invalid) != 8 || len(v.InvalidIDs) != 3 || len(v.Session) != 7 {
		t.Fatal("unexpected v4 fixture counts")
	}
	for _, c := range v.PCM {
		t.Run(c.Kind, func(t *testing.T) {
			b := c.bytes(t)
			want := Frame{
				Kind:        map[string]Kind{"input": Input, "output": Output}[c.Kind],
				OperationID: c.OperationID,
				StreamID:    c.StreamID,
				StartSample: c.StartSample,
				Samples:     append(c.Samples, make([]int16, c.Zeros)...),
			}
			if got, err := want.Encode(); err != nil || !bytes.Equal(got, b) {
				t.Fatalf("encode: %x, %v; want %x", got, err, b)
			}
			if got, err := Decode(b); err != nil || !reflect.DeepEqual(got, want) {
				t.Fatalf("decode: %+v, %v; want %+v", got, err, want)
			}
		})
	}
	for _, c := range v.Invalid {
		if _, err := Decode(c.bytes(t)); err == nil {
			t.Errorf("accepted invalid message %s", c.Hex)
		}
	}
	for _, id := range v.InvalidIDs {
		f := Frame{Kind: Input, OperationID: id, StreamID: 1, Samples: []int16{0}}
		if _, err := f.Encode(); err == nil {
			t.Errorf("accepted invalid operation ID %q", id)
		}
	}
	for _, c := range v.Session {
		b := c.bytes(t)
		f, err := Decode(b)
		if err != nil {
			t.Fatal(err)
		}
		if got, err := f.Encode(); err != nil || !bytes.Equal(got, b) {
			t.Errorf("session case failed round trip: %s, %v", c.Hex, err)
		}
	}
}

func TestEncodingLimits(t *testing.T) {
	valid := Frame{Input, strings.Repeat("0", 32), 1, math.MaxInt32, []int16{0}}
	b, err := valid.Encode()
	if err != nil {
		t.Fatal(err)
	}
	if got, err := Decode(b); err != nil || !reflect.DeepEqual(got, valid) {
		t.Fatalf("maximum offset: %+v, %v", got, err)
	}
	for name, mutate := range map[string]func(*Frame){
		"kind":     func(f *Frame) { f.Kind = 3 },
		"zero ID":  func(f *Frame) { f.StreamID = 0 },
		"large ID": func(f *Frame) { f.StreamID = 1 << 31 },
		"offset":   func(f *Frame) { f.StartSample++ },
		"empty":    func(f *Frame) { f.Samples = nil },
		"oversize": func(f *Frame) { f.Samples = make([]int16, 481) },
	} {
		f := valid
		mutate(&f)
		if _, err := f.Encode(); err == nil {
			t.Errorf("accepted invalid %s", name)
		}
	}
}
