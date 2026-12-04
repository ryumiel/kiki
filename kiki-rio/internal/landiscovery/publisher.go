package landiscovery

import (
	"context"
	"net/netip"
	"sync"
)

// Publisher keeps at most one active platform registration. Set cancels a
// superseded registration without making enrollment wait on the DNS service.
type Publisher struct {
	publish func(context.Context, netip.AddrPort) error
	failed  func(error)

	mu      sync.Mutex
	address netip.AddrPort
	cancel  context.CancelFunc
	version uint64
	running bool
}

func NewPublisher(failed func(error)) *Publisher {
	return &Publisher{publish: Advertise, failed: failed}
}

// Set enables advertising at address, or withdraws it for a zero address.
// Wait for native withdrawal before starting a replacement registration.
func (p *Publisher) Set(address netip.AddrPort) {
	p.mu.Lock()
	defer p.mu.Unlock()
	if address == p.address {
		return
	}
	p.address = address
	p.version++
	if p.cancel != nil {
		p.cancel()
	}
	if !p.running && address.IsValid() {
		p.running = true
		go p.run()
	}
}

func (p *Publisher) run() {
	p.mu.Lock()
	for p.address.IsValid() {
		version, address := p.version, p.address
		ctx, cancel := context.WithCancel(context.Background())
		p.cancel = cancel
		p.mu.Unlock()

		err := p.publish(ctx, address)
		cancel()
		if err != nil && p.failed != nil {
			p.failed(err)
		}

		p.mu.Lock()
		p.cancel = nil
		if p.version == version {
			// Keep manual enrollment available if platform registration fails.
			// A subsequent enrollment state change can start a new registration.
			break
		}
	}
	p.running = false
	p.mu.Unlock()
}
