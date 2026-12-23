package voice

import (
	"context"
	"crypto/tls"
	"crypto/x509"
	"encoding/json"
	"log"
	"net/http"
	"net/url"
	"os"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	"github.com/coder/websocket"
)

const (
	characterFeature       = "character-av/1"
	persistentCharacter    = "character-av/2"
	characterPublisherPath = "/character-av/3"
)

// Native General definitions also use a dcsTurn for shared orchestration.
// The admission token identifies General speech independently of the adapter.
func (g *generation) characterEligible() bool {
	return g.generalExchange != 0 && g.clientTurn == nil && g.activityOutput == nil &&
		(g.base == nil || g.base.general) && (g.dcs == nil || g.dcs.commonOnly) && !g.program.readingBack()
}

type characterEndpoint struct {
	address string
	token   string
	client  *http.Client
}

// Configuration is local to Rio. A subscribing client cannot choose where PCM goes.
func configuredCharacter() *characterEndpoint {
	address, token := os.Getenv("KIKI_CHARACTER_URL"), os.Getenv("KIKI_CHARACTER_TOKEN")
	u, err := url.Parse(address)
	if err != nil || u.Scheme != "wss" || u.Hostname() == "" || u.User != nil ||
		u.EscapedPath() != characterPublisherPath || strings.ContainsAny(address, "?#") ||
		len(token) < 32 || strings.ContainsAny(token, " \t\r\n") {
		return nil
	}
	transport := &http.Transport{TLSClientConfig: &tls.Config{MinVersion: tls.VersionTLS12}}
	if file := os.Getenv("KIKI_CHARACTER_CA"); file != "" {
		pem, err := os.ReadFile(file)
		pool := x509.NewCertPool()
		if err != nil || !pool.AppendCertsFromPEM(pem) {
			return nil
		}
		transport.TLSClientConfig.RootCAs = pool
	}
	return &characterEndpoint{address, token, &http.Client{Transport: transport, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}}
}

func (p *voiceAttachment) characterState(state string) {
	if p == nil || p.epoch == nil {
		return
	}
	if c := p.epoch.character; c != nil && c.persistent && c.phase != "opening" && c.phase != "offered" && c.phase != "answered" {
		c.submit(object{"type": "state", "state": state})
	}
}

// The persistent Frontend feature spans multiple outputs. Only the voice loop
// changes the phase. The attachment writer only submits immutable packets.
type characterSession struct {
	persistent bool
	retired    atomic.Int64
	id         string
	ctx        context.Context
	cancel     context.CancelFunc
	out        chan characterPacket
	failed     chan struct{}
	ready      chan struct{}
	phase      string
	output     int
}

func (c *characterSession) startPlayback(output int) {
	c.phase, c.output = "busy", output
}

func (c *characterSession) finishPlayback() bool {
	if !c.persistent || c.phase != "drained" {
		return false
	}
	c.retired.Store(int64(c.output))
	c.phase, c.output = "ready", 0
	return true
}

func (c *characterSession) interruptPlayback(output int) {
	// Fence queued media but keep the ID for cancelled and character_resumed.
	c.retired.Store(int64(output))
	c.phase = "cancelling"
}

func (c *characterSession) resumePlayback(output int) {
	if c.phase == "muted" && output == c.output {
		c.phase, c.output = "ready", 0
	}
}

func (c *characterSession) matchesCancellation(m object) bool {
	return m["type"] == "cancelled" && c.phase == "cancelling" && m["output_id"] == float64(c.output)
}

func (c *characterSession) updatePlayback(m object, samples int, next object) bool {
	switch {
	case c.persistent && c.matchesCancellation(m):
		next["type"], next["output_id"] = "character_cancelled", c.output
		c.phase = "muted"
	case m["type"] == "playing" && c.phase == "busy" && m["output_id"] == float64(c.output):
		next["type"], next["output_id"] = "character_playing", c.output
		c.phase = "playing"
	case m["type"] == "drained" && c.phase == "playing" && m["output_id"] == float64(c.output) && m["final_samples"] == float64(samples):
		next["type"], next["output_id"], next["final_samples"] = "character_drained", c.output, samples
		c.phase = "drained"
	default:
		return false
	}
	return true
}

// Keep control and media ordered and fence both by the same output ID.
type characterPacket struct {
	control object
	pcm     []byte
	output  int
}

func (packet characterPacket) stale(retired int64) bool {
	return packet.output > 0 && int64(packet.output) <= retired && packet.control["type"] != "cancel"
}

type characterEvent struct {
	peer    *voiceAttachment
	session *characterSession
	message object
}

func (c *characterSession) sendPCM(audio *deliveryPCM, start int, frame []byte) {
	raw, err := encodeOutputPCM(audio, start, frame)
	if err != nil {
		c.fail()
		return
	}
	if start == 0 {
		c.submit(object{"type": "context", "state": "speaking", "operation_id": audio.operation, "output_id": audio.output})
	}
	c.enqueue(characterPacket{pcm: raw, output: audio.output})
}

func (c *characterSession) submit(m object) {
	id, _ := m["output_id"].(int)
	c.enqueue(characterPacket{control: m, output: id})
}

func (c *characterSession) enqueue(packet characterPacket) {
	select {
	case <-c.ctx.Done():
	case c.out <- packet:
	default:
		c.fail()
	}
}

func (c *characterSession) fail() {
	select {
	case c.failed <- struct{}{}:
	default:
	}
}

// A single-publisher service may still be releasing the preceding output.
// Retry only a rejected upgrade, never a session that may have received PCM.
func (target *characterEndpoint) dial(ctx context.Context) (*websocket.Conn, error) {
	opts := &websocket.DialOptions{HTTPClient: target.client, HTTPHeader: http.Header{"Authorization": {"Bearer " + target.token}}}
	for attempt := 0; ; attempt++ {
		conn, response, err := websocket.Dial(ctx, target.address, opts)
		if err == nil || response == nil || response.StatusCode != http.StatusServiceUnavailable || attempt >= 3 {
			return conn, err
		}
		log.Printf("character publisher busy (503), retry %d", attempt+1)
		select {
		case <-ctx.Done():
			return nil, ctx.Err()
		case <-time.After(100 * time.Millisecond << attempt):
		}
	}
}

func (s *voiceService) connectCharacter(p *voiceAttachment, c *characterSession) {
	defer s.post(c.ctx, characterEvent{p, c, nil})
	target := s.config.character
	dial, stop := context.WithTimeout(c.ctx, 15*time.Second)
	conn, err := target.dial(dial)
	stop()
	if err != nil {
		return
	}
	defer conn.CloseNow()
	conn.SetReadLimit(maxLine - 1)
	// Keep the reader alive for a close handshake on orderly retirement.
	// Writes and event forwarding remain fenced by the subscription.
	ctx, end := context.WithCancel(context.WithoutCancel(c.ctx))
	defer end()
	// Media must stop on both loss of authority and reader failure, even
	// if the publisher leaves the socket open after a protocol error.
	media, stopMedia := context.WithCancel(c.ctx)
	defer stopMedia()
	write := func(packet characterPacket) error {
		typ, data := websocket.MessageBinary, packet.pcm
		if packet.control != nil {
			typ = websocket.MessageText
			var err error
			data, err = json.Marshal(packet.control)
			if err != nil || len(data) >= maxLine {
				return errWire
			}
		}
		writeCtx := media
		// An idle update can race an immediate leave after playback completion.
		// Let only an in-flight state write finish before the close handshake.
		if packet.control["type"] == "state" {
			writeCtx = ctx
		}
		t, cancel := context.WithTimeout(writeCtx, 3*time.Second)
		defer cancel()
		return conn.Write(t, typ, data)
	}
	if write(characterPacket{control: object{"type": "open", "version": 3, "session_id": c.id}}) != nil {
		return
	}
	stopped := make(chan struct{})
	go func() {
		defer close(stopped)
		defer end()
		defer stopMedia()
		for {
			typ, data, err := conn.Read(ctx)
			var m object
			if err != nil || typ != websocket.MessageText || !uniqueVoiceFields(data) || json.Unmarshal(data, &m) != nil || !s.post(c.ctx, characterEvent{p, c, m}) {
				return
			}
		}
	}()
	defer func() {
		if c.ctx.Err() != nil {
			_ = conn.Close(websocket.StatusNormalClosure, "")
		}
		end()
		<-stopped
	}()
	waitingForAudio := true
	timer := time.NewTimer(45 * time.Second)
	defer timer.Stop()
	for {
		select {
		case <-c.ctx.Done():
			return
		case <-ctx.Done():
			return
		case <-timer.C:
			return
		case <-c.ready:
			// A prepared publisher may wait for the user for an arbitrary time.
			// An audio write may already have won the select after ready.
			if waitingForAudio {
				timer.Stop()
			}
		case <-c.failed:
			return
		case packet := <-c.out:
			if media.Err() != nil || ctx.Err() != nil {
				return
			}
			if packet.stale(c.retired.Load()) {
				continue
			}
			if write(packet) != nil {
				return
			}
			if !c.persistent && packet.control["type"] != "answer" {
				waitingForAudio = false
				timer.Reset(90 * time.Second)
			}
		}
	}
}

func (p *voiceAttachment) closeCharacter() {
	if c := p.epoch.character; c != nil {
		c.cancel()
		p.epoch.character = nil
	}
}

// A lost publisher cannot provide the rest of this output. Fence its writer
// and correct provider history using only the last owner observation.
func (s *voiceService) stopCharacter(p *voiceAttachment) error {
	c := p.epoch.character
	p.closeCharacter()
	if c == nil || p.output == 0 || p.delivery == nil || p.delivery.character != c {
		return nil
	}
	stop := object{"kind": "position_unavailable", "output_id": float64(p.output)}
	if p.played > 0 {
		stop["kind"] = "position_estimated"
		stop["played_samples"] = float64(p.played)
	}
	_, err := s.handleInterruption(p, command{kind: "playback", data: object{"state": "aborted", "interruption": stop}})
	if err != nil || p.output != 0 {
		return errWire
	}
	return nil
}

func (s *voiceService) characterCommand(p *voiceAttachment, cmd command) error {
	if !p.hello || !p.shared || p.characterFeature == "" || s.config.character == nil {
		return errWire
	}
	id := cmd.data["session_id"].(string)
	closed := func() error { return p.send(object{"type": "character_closed", "session_id": id}) }
	if cmd.kind == "character_subscribe" {
		if p != s.current || !p.mediaOwner || p.epoch.character != nil || p.output != 0 ||
			cmd.data["conversation_id"] != s.shared.ID() || cmd.data["voice_revision"] != strconv.FormatUint(s.voiceRevision, 10) {
			return closed()
		}
		ctx, cancel := context.WithCancel(s.ctx)
		c := &characterSession{persistent: p.characterFeature == persistentCharacter, id: id, ctx: ctx, cancel: cancel, out: make(chan characterPacket, 2048), failed: make(chan struct{}, 1), ready: make(chan struct{}, 1), phase: "opening"}
		p.epoch.character = c
		s.launch(func() { s.connectCharacter(p, c) })
		return nil
	}
	c := p.epoch.character
	if c == nil || c.id != id || s.current != p {
		return nil
	}
	if cmd.kind == "character_leave" {
		if err := s.stopCharacter(p); err != nil {
			return err
		}
		return closed()
	}
	if cmd.kind == "character_resumed" && c.persistent {
		c.resumePlayback(cmd.num("output_id"))
		return nil
	}
	if cmd.kind != "character_answer" || c.phase != "offered" {
		return errWire
	}
	c.phase = "answered"
	c.submit(object{"type": "answer", "sdp": cmd.data["sdp"]})
	return nil
}

func validCharacterSDP(v any) bool {
	text, ok := v.(string)
	return ok && len(text) <= 48000 && strings.HasPrefix(text, "v=0") && strings.Contains(text, "a=candidate:")
}

func (s *voiceService) characterUpdate(e characterEvent) {
	p, c, m := e.peer, e.session, e.message
	if _, ok := s.peers[p]; !ok || p != s.current || p.epoch.character != c {
		return
	}
	if pairingRevoked(p.conn) {
		s.detach(p)
		return
	}
	next := object{"session_id": c.id}
	if m["type"] == "playing" || m["type"] == "drained" || m["type"] == "cancelled" {
		if m["operation_id"] != p.id() || !integer(m["output_id"], 1, maxID) {
			m = nil
		} else if m["output_id"].(float64) <= float64(c.retired.Load()) && !c.matchesCancellation(m) {
			return
		}
	}
	switch {
	case m["type"] == "offer" && c.phase == "opening" && validCharacterSDP(m["sdp"]):
		next["type"], next["sdp"] = "character_offer", m["sdp"]
		c.phase = "offered"
	case m["type"] == "ready" && c.phase == "answered":
		next["type"] = "character_ready"
		c.phase = "ready"
		c.ready <- struct{}{}
		p.characterState("idle")
	default:
		if !c.updatePlayback(m, p.outputSamples, next) {
			next["type"] = "character_closed"
			if s.stopCharacter(p) != nil {
				s.detach(p)
				return
			}
		}
	}
	if !s.shared.fitsFrame(next) {
		p.closeCharacter()
		next = object{"type": "character_closed", "session_id": c.id}
	}
	if p.send(next) != nil {
		s.detach(p)
	}
}

func characterFrame(line []byte, m object, kind string, shared bool) (command, error) {
	if !shared || !operation(m["session_id"]) || !uniqueVoiceFields(line) {
		return command{}, errWire
	}
	valid := false
	switch kind {
	case "character_subscribe":
		valid = fields(m, "type session_id conversation_id voice_revision", "") && operation(m["conversation_id"]) && validVoiceRevision(m["voice_revision"])
	case "character_answer":
		valid = fields(m, "type session_id sdp", "") && validCharacterSDP(m["sdp"])
	case "character_resumed":
		valid = fields(m, "type session_id output_id", "") && integer(m["output_id"], 1, maxID)
	case "character_leave":
		valid = fields(m, "type session_id", "")
	}
	if !valid {
		return command{}, errWire
	}
	return command{kind: kind, data: m}, nil
}
