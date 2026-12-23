package voice

import (
	"bufio"
	"context"
	"encoding/binary"
	"encoding/json"
	"io"
	"net"
	"net/http"
	"net/netip"
	"slices"
	"time"
	"unicode/utf8"

	"github.com/coder/websocket"
	"github.com/ryumiel/kiki/kiki-rio/voicepcm"
)

const socketVersion = 4

// The reader upgrades the already admitted socket. Publishing hello through
// the service loop makes the upgraded writer available before any delivery.
type voiceSocket struct {
	net.Conn
	ws *websocket.Conn
}

// Adapt one HTTP request to websocket.Accept without starting an HTTP
// listener or losing bytes read ahead beyond the request headers.
type voiceUpgrade struct {
	conn   net.Conn
	reader *bufio.Reader
	header http.Header
	status int
}

func (u *voiceUpgrade) Header() http.Header       { return u.header }
func (u *voiceUpgrade) WriteHeader(status int)    { u.status = status }
func (u *voiceUpgrade) Write([]byte) (int, error) { return 0, errWire }
func (u *voiceUpgrade) Hijack() (net.Conn, *bufio.ReadWriter, error) {
	if u.status != http.StatusSwitchingProtocols {
		return nil, nil, errWire
	}
	response := http.Response{StatusCode: u.status, ProtoMajor: 1, ProtoMinor: 1, Header: u.header}
	if err := response.Write(u.conn); err != nil {
		return nil, nil, err
	}
	return u.conn, bufio.NewReadWriter(u.reader, bufio.NewWriter(u.conn)), nil
}

func (s *voiceSocket) upgrade() error {
	limited := &io.LimitedReader{R: s.Conn, N: maxLine}
	reader := bufio.NewReader(limited)
	req, err := http.ReadRequest(reader)
	if err != nil {
		return err
	}
	addr, err := netip.ParseAddrPort(req.Host)
	if err != nil || addr.Port() == 0 || addr.Addr().Zone() != "" || addr.Addr().IsUnspecified() || addr.Addr().IsMulticast() ||
		req.RequestURI != "/voice" || req.Proto != "HTTP/1.1" || req.Body != http.NoBody ||
		req.Header.Values("Origin") != nil || req.Header.Values("Sec-WebSocket-Extensions") != nil ||
		req.Header.Values("Sec-WebSocket-Protocol") != nil || len(req.Header.Values("Sec-WebSocket-Version")) != 1 {
		return errWire
	}
	if err := s.SetWriteDeadline(time.Now().Add(voiceWriteTimeout)); err != nil {
		return err
	}
	u := &voiceUpgrade{conn: s.Conn, reader: reader, header: make(http.Header)}
	s.ws, err = websocket.Accept(u, req, nil)
	if err != nil {
		return err
	}
	s.ws.SetReadLimit(maxLine)
	return s.SetWriteDeadline(time.Time{})
}

func (s *voiceSocket) reject(code websocket.StatusCode) error {
	_ = s.ws.Close(code, "")
	return errWire
}

func (s *voiceSocket) readCommands(d relayPayloadPolicy, shared, requireShared bool, forward func(command) bool) error {
	if err := s.upgrade(); err != nil {
		return err
	}
	defer s.ws.CloseNow()
	for first := true; ; first = false {
		kind, reader, err := s.ws.Reader(context.Background())
		if err != nil {
			return err
		}
		if kind == websocket.MessageBinary {
			reader = io.LimitReader(reader, 25+2*voicepcm.MaxSamples+1)
		}
		raw, err := io.ReadAll(reader)
		if err != nil {
			return err
		}
		var c command
		if kind == websocket.MessageBinary {
			if len(raw) > 25+2*voicepcm.MaxSamples {
				return s.reject(websocket.StatusMessageTooBig)
			}
			c, err = inputPCMCommand(raw)
		} else {
			if !utf8.Valid(raw) {
				return s.reject(websocket.StatusInvalidFramePayloadData)
			}
			if !uniqueCapabilityFields(raw) || !realtimeTranscript(raw).hasPairedSurrogates() {
				return s.reject(websocket.StatusProtocolError)
			}
			c, err = d.decodeControl(raw, shared, socketVersion)
			if err == nil && !exactVoiceNumbers(c.kind, raw) {
				return s.reject(websocket.StatusProtocolError)
			}
		}
		if err != nil || first != (c.kind == "hello") {
			return s.reject(websocket.StatusProtocolError)
		}
		if first {
			if err := s.admitHello(c, shared, requireShared); err != nil {
				return err
			}
			if err := s.SetReadDeadline(time.Time{}); err != nil {
				return err
			}
		}
		if !forward(c) {
			return nil
		}
	}
}

// Check original numeric tokens before forwarding a decoded command: float64
// can round a fractional identity or sample position to an allowed integer.
func exactVoiceNumbers(kind string, raw []byte) bool {
	var fields map[string]json.RawMessage
	if json.Unmarshal(raw, &fields) != nil {
		return false
	}
	valid := func(value json.RawMessage, min, max uint64) bool {
		if value == nil {
			return true // The command decoder checks required fields.
		}
		_, ok := exactVoiceInteger(value, min, max)
		return ok
	}
	for _, key := range []string{"request_id", "utterance_id", "output_id", "model_request_id", "preview_request_id"} {
		if !valid(fields[key], 1, maxID) {
			return false
		}
	}
	if kind == privateTaskRequest {
		return valid(fields["sequence"], 1, maxID) && valid(fields["deadline_ms"], 1, privateTaskMaxDeadlineMS)
	}
	if kind == worldSnapshot || kind == worldDelta {
		const maxWorld = 1<<53 - 1
		var rows [][]json.RawMessage
		if !valid(fields["version"], 1, maxWorld) || !valid(fields["base"], 1, maxWorld) || json.Unmarshal(fields["rows"], &rows) != nil {
			return false
		}
		for _, row := range rows {
			if len(row) != 6 || !valid(row[3], 0, maxWorld) {
				return false
			}
		}
		return true
	}
	if kind == "utterance_start" && fields["context"] != nil {
		var routing map[string]json.RawMessage
		if json.Unmarshal(fields["context"], &routing) != nil || !valid(routing["radio_index"], 0, 1<<53-2) {
			return false
		}
	}
	if report := fields["interruption"]; report != nil {
		var stop map[string]json.RawMessage
		if json.Unmarshal(report, &stop) != nil || !valid(stop["output_id"], 1, maxID) || !valid(stop["played_samples"], 0, maxID) {
			return false
		}
	}
	return valid(fields["version"], 1, maxID) &&
		valid(fields["played_samples"], 0, maxID) && valid(fields["final_samples"], 0, maxUtterance)
}

func (s *voiceSocket) admitHello(c command, shared, requireShared bool) error {
	offered, _ := c.data["optional_features"].([]any)
	reply := object{"type": "hello_reply", "request_id": c.data["request_id"], "version": socketVersion, "result": "invalid"}
	switch {
	case c.num("version") != socketVersion:
		if shared {
			reply["reason"] = "unsupported_version"
			if err := s.writeText(reply, voiceWriteTimeout); err != nil {
				return err
			}
		}
		return s.reject(websocket.StatusProtocolError)
	case shared && (slices.Contains(offered, "dcs-core-relay/2") || slices.Contains(offered, "activity-selection/1")):
		reply["reason"] = "upgrade_required"
	case requireShared && !shared:
		reply["reason"] = "protected_shared_required"
	default:
		return nil
	}
	reply["mode"] = "general"
	if err := s.writeText(reply, voiceWriteTimeout); err != nil {
		return err
	}
	return errWire
}

func inputPCMCommand(raw []byte) (command, error) {
	frame, err := voicepcm.Decode(raw)
	if err != nil || frame.Kind != voicepcm.Input {
		return command{}, errWire
	}
	return command{kind: "input_audio", data: object{
		"type": "input_audio", "operation_id": frame.OperationID, "utterance_id": float64(frame.StreamID), "start_sample": float64(frame.StartSample),
	}, pcm: raw[len(raw)-2*len(frame.Samples):]}, nil
}

func (s *voiceSocket) writeText(message object, timeout time.Duration) error {
	raw, err := json.Marshal(message)
	if err != nil || len(raw) > maxLine {
		return errWire
	}
	ctx, cancel := context.WithTimeout(context.Background(), timeout)
	defer cancel()
	return s.ws.Write(ctx, websocket.MessageText, raw)
}

func encodeOutputPCM(audio *deliveryPCM, start int, pcm []byte) ([]byte, error) {
	if len(pcm)%2 != 0 {
		return nil, errWire
	}
	op, _ := audio.operation.(string)
	frame := voicepcm.Frame{Kind: voicepcm.Output, OperationID: op, StreamID: uint32(audio.output), StartSample: uint32(start), Samples: make([]int16, len(pcm)/2)}
	for i := range frame.Samples {
		frame.Samples[i] = int16(binary.LittleEndian.Uint16(pcm[2*i:]))
	}
	return frame.Encode()
}

func (s *voiceSocket) writePCM(audio *deliveryPCM, start int, pcm []byte) error {
	raw, err := encodeOutputPCM(audio, start, pcm)
	if err != nil {
		return err
	}
	ctx, cancel := context.WithTimeout(context.Background(), voiceWriteTimeout)
	defer cancel()
	return s.ws.Write(ctx, websocket.MessageBinary, raw)
}
