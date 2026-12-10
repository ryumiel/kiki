package voice

import (
	"bytes"
	"encoding/json"
	"net"
)

const fixtureTrainingInitial = "Navy Fallon Tower, Gunfighter One One, holding short of Runway Three One Left, ready for departure."
const fixtureTrainingClearance = "Gunfighter One One, Navy Fallon Tower. Wind three zero zero at eight knots. Runway Three One Left, cleared for takeoff. After departure, fly heading zero four zero. Contact Departure on three six zero point two after departure."

func fixtureReadUntil(p peer, kind string, accept func(object) bool) object {
	p.t.Helper()
	for {
		line, err := readLine(p.r)
		var message object
		if err != nil || json.Unmarshal(line, &message) != nil {
			p.t.Fatalf("waiting for %s: %v (%s)", kind, err, line)
		}
		if message["type"] == kind && (accept == nil || accept(message)) {
			return message
		}
	}
}

func fixturePlayback(p peer, operationID any) {
	p.t.Helper()
	fixtureCompletePlayback(p, operationID, fixtureReadPlayback(p, operationID))
	fixtureReadUntil(p, "status", func(m object) bool { return m["operation_id"] == operationID && m["output_active"] == false })
}

func fixtureReadPlayback(p peer, operationID any) any {
	p.t.Helper()
	audio := fixtureReadUntil(p, "output_audio", nil)
	done := fixtureReadUntil(p, "output_done", nil)
	if audio["operation_id"] != operationID || audio["output_id"] != done["output_id"] {
		p.t.Fatal(audio, done)
	}
	return done["output_id"]
}

func fixtureCompletePlayback(p peer, operationID, outputID any) {
	p.t.Helper()
	p.send(object{"type": "playback", "operation_id": operationID, "output_id": outputID,
		"played_samples": 1, "state": "complete"})
}

type reproClaimedPCMListener struct {
	net.Listener
	claimed, send, written, settle chan struct{}
}

func (l *reproClaimedPCMListener) Accept() (net.Conn, error) {
	conn, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	return &reproClaimedPCMConn{Conn: conn, gate: l}, nil
}

type reproClaimedPCMConn struct {
	net.Conn
	gate  *reproClaimedPCMListener
	gated bool
}

func (c *reproClaimedPCMConn) Write(b []byte) (int, error) {
	if c.gated || !bytes.Contains(b, []byte(`"type":"output_audio"`)) {
		return c.Conn.Write(b)
	}
	c.gated = true
	close(c.gate.claimed)
	<-c.gate.send
	n, err := c.Conn.Write(b)
	close(c.gate.written)
	<-c.gate.settle
	return n, err
}
