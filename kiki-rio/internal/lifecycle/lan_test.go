package lifecycle

import (
	"errors"
	"io"
	"net"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
)

// Accept has already acquired the peer when Close runs, but has not returned
// it to the protected listener for registration.
type acceptedLANFixture struct {
	net.Listener
	conn      net.Conn
	accepting chan struct{}
	release   chan struct{}
	closed    chan struct{}
}

func (l *acceptedLANFixture) Accept() (net.Conn, error) {
	select {
	case <-l.closed:
		return nil, net.ErrClosed
	default:
	}
	close(l.accepting)
	<-l.release
	return l.conn, nil
}

func (l *acceptedLANFixture) Close() error {
	close(l.closed)
	return nil
}

func TestLANRetirementWaitsForUnregisteredAccept(t *testing.T) {
	const address = "192.168.77.2:17323"
	host, remote := net.Pipe()
	defer host.Close()
	defer remote.Close()
	lan := &lanAccess{done: make(chan struct{}), accepted: make(chan net.Conn)}
	svc := &service{host: &pairing.Host{}, lan: lan, state: "ready", instance: "fixture"}
	raw := &acceptedLANFixture{conn: host, accepting: make(chan struct{}), release: make(chan struct{}), closed: make(chan struct{})}
	released := false
	defer func() {
		if !released {
			close(raw.release)
		}
	}()

	svc.startIngress(raw, address)
	select {
	case <-raw.accepting:
	case <-time.After(time.Second):
		t.Fatal("LAN worker did not acquire the fixture transport")
	}

	svc.mu.Lock()
	lan.stopIngress()
	pending := lan.pendingRetirements()
	svc.mu.Unlock()
	if len(pending) != 1 {
		t.Fatalf("want one pending worker retirement, got %d", len(pending))
	}
	if reply, _ := svc.changeLAN(request{Type: "lanstatus", Instance: "fixture"}); reply.Result != "unavailable" {
		t.Fatalf("status during cutoff: %q", reply.Result)
	}
	if err := remote.SetReadDeadline(time.Now().Add(time.Second)); err != nil {
		t.Fatal(err)
	}
	close(raw.release)
	released = true

	select {
	case <-pending[0]:
	case <-time.After(time.Second):
		t.Fatal("LAN worker did not acknowledge retirement")
	}
	if _, err := remote.Read(make([]byte, 1)); !errors.Is(err, net.ErrClosed) && !errors.Is(err, io.EOF) {
		t.Fatalf("retired worker left its transport open: %v", err)
	}
}
