// Package voicetest upgrades an already admitted connection in integration tests.
package voicetest

import (
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"net"
	"net/http"
	"testing"

	"github.com/coder/websocket"
	"github.com/ryumiel/kiki/kiki-rio/voicepcm"
)

type Peer struct {
	net.Conn
	ws  *websocket.Conn
	ctx context.Context
}

func Upgrade(t *testing.T, conn net.Conn) *Peer {
	t.Helper()
	client := &http.Client{Transport: &http.Transport{DialContext: func(context.Context, string, string) (net.Conn, error) { return conn, nil }}}
	ws, _, err := websocket.Dial(t.Context(), "ws://"+conn.RemoteAddr().String()+"/voice", &websocket.DialOptions{HTTPClient: client})
	if err != nil {
		t.Fatal(err)
	}
	ws.SetReadLimit(65536)
	t.Cleanup(func() { ws.CloseNow() })
	return &Peer{conn, ws, t.Context()}
}

func (p *Peer) Encode(m any) error {
	b, err := json.Marshal(m)
	if err != nil {
		return err
	}
	return p.ws.Write(p.ctx, websocket.MessageText, b)
}

func (p *Peer) Input(op string, id, start int, pcm []byte) error {
	f := voicepcm.Frame{Kind: voicepcm.Input, OperationID: op, StreamID: uint32(id), StartSample: uint32(start), Samples: make([]int16, len(pcm)/2)}
	for i := range f.Samples {
		f.Samples[i] = int16(binary.LittleEndian.Uint16(pcm[2*i:]))
	}
	b, err := f.Encode()
	if err != nil {
		return err
	}
	return p.ws.Write(p.ctx, websocket.MessageBinary, b)
}

func (p *Peer) Message() ([]byte, error) {
	kind, b, err := p.ws.Read(p.ctx)
	if err != nil {
		return nil, err
	}
	if kind == websocket.MessageText {
		return b, nil
	}
	frame, err := voicepcm.Decode(b)
	if err != nil || frame.Kind != voicepcm.Output {
		return nil, errors.New("invalid output PCM")
	}
	return json.Marshal(map[string]any{"type": "output_audio", "operation_id": frame.OperationID, "output_id": frame.StreamID, "start_sample": frame.StartSample, "sample_count": len(frame.Samples)})
}

func (p *Peer) Decode(m any) error {
	b, err := p.Message()
	if err != nil {
		return err
	}
	return json.Unmarshal(b, m)
}
