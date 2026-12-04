package lifecycle

import (
	"net/netip"
	"testing"
	"time"
)

func TestLANDiscoveryRequiresBothInvitationAndListener(t *testing.T) {
	updates := make(chan netip.AddrPort, 8)
	discovery := newLANDiscovery(func(address netip.AddrPort) { updates <- address })
	svc := &service{state: "ready"}
	lan := &lanAccess{service: svc, done: make(chan struct{})}
	svc.lan = lan
	watched := make(chan struct{})
	hostChanged := make(chan struct{})
	invitationOpen := false
	go func() {
		defer close(watched)
		discovery.watch(lan, func() (bool, <-chan struct{}) {
			// The fixture uses the existing service lock for both inputs.
			return invitationOpen, hostChanged
		})
	}()
	stop := func() {
		select {
		case <-lan.done:
		default:
			close(lan.done)
		}
	}
	t.Cleanup(func() {
		stop()
		select {
		case <-watched:
		case <-time.After(time.Second):
			t.Error("LAN discovery watcher did not exit")
		}
	})
	expect := func(want netip.AddrPort) {
		t.Helper()
		select {
		case got := <-updates:
			if got != want {
				t.Fatalf("desired endpoint = %v, want %v", got, want)
			}
		case <-time.After(time.Second):
			t.Fatalf("missing desired endpoint update for %v", want)
		}
	}

	var withdrawn netip.AddrPort
	bind := netip.MustParseAddrPort("192.168.42.10:7202")
	expect(withdrawn)

	svc.mu.Lock()
	lan.active = &lanIngress{address: bind.String()}
	discovery.notify()
	svc.mu.Unlock()
	expect(withdrawn)

	svc.mu.Lock()
	invitationOpen = true
	close(hostChanged)
	hostChanged = make(chan struct{})
	svc.mu.Unlock()
	expect(bind)

	svc.mu.Lock()
	invitationOpen = false
	close(hostChanged)
	hostChanged = make(chan struct{})
	svc.mu.Unlock()
	expect(withdrawn)

	svc.mu.Lock()
	invitationOpen = true
	close(hostChanged)
	hostChanged = make(chan struct{})
	svc.mu.Unlock()
	expect(bind)

	svc.mu.Lock()
	lan.active = nil
	discovery.notify()
	svc.mu.Unlock()
	expect(withdrawn)

	svc.mu.Lock()
	lan.active = &lanIngress{address: bind.String()}
	discovery.notify()
	svc.mu.Unlock()
	expect(bind)

	svc.mu.Lock()
	svc.state = "stopping"
	discovery.notify()
	svc.mu.Unlock()
	expect(withdrawn)

	svc.mu.Lock()
	svc.state = "ready"
	discovery.notify()
	svc.mu.Unlock()
	expect(bind)

	// A closed Host returns a disabled snapshot without another invalidation.
	svc.mu.Lock()
	invitationOpen = false
	close(hostChanged)
	hostChanged = nil
	svc.mu.Unlock()
	expect(withdrawn)

	stop()
	expect(withdrawn)
}
