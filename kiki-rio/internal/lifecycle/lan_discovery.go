package lifecycle

import "net/netip"

type lanDiscovery struct {
	changed chan struct{}
	set     func(netip.AddrPort)
}

func newLANDiscovery(set func(netip.AddrPort)) *lanDiscovery {
	return &lanDiscovery{changed: make(chan struct{}, 1), set: set}
}

// notify is called with the service lock held. The watcher derives the latest
// state, so multiple listener or service transitions can share one wake.
func (d *lanDiscovery) notify() {
	if d == nil {
		return
	}
	select {
	case d.changed <- struct{}{}:
	default:
	}
}

func (d *lanDiscovery) watch(lan *lanAccess, enrollment func() (bool, <-chan struct{})) {
	defer d.set(netip.AddrPort{})
	for {
		select {
		case <-lan.done:
			return
		default:
		}
		enrollmentChanged := d.refresh(lan, enrollment)
		select {
		case <-lan.done:
			return
		case <-d.changed:
		case <-enrollmentChanged:
		}
	}
}

func (d *lanDiscovery) refresh(lan *lanAccess, enrollment func() (bool, <-chan struct{})) <-chan struct{} {
	service := lan.service
	service.mu.Lock()
	defer service.mu.Unlock()

	select {
	case <-lan.done:
		d.set(netip.AddrPort{})
		return nil
	default:
	}
	// Match the enrollment lock order. Setting the publisher's intent is
	// local state only. Register and withdraw run on its separate worker.
	open, enrollmentChanged := enrollment()
	var address netip.AddrPort
	if open && service.lan == lan && service.state == "ready" && lan.active != nil {
		address, _ = netip.ParseAddrPort(lan.active.address)
	}
	d.set(address)
	return enrollmentChanged
}
