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
	active  *publication
	version uint64
	running bool
}

type publication struct {
	cancel  context.CancelFunc
	retired chan struct{}
}

func NewPublisher(failed func(error)) *Publisher {
	return &Publisher{publish: Advertise, failed: failed}
}

// Set enables advertising at address, or withdraws it for a zero address.
// Wait for native withdrawal before starting a replacement registration.
func (p *Publisher) Set(address netip.AddrPort) {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.setLocked(address)
}

// Withdraw clears the current intent and waits for the registration owned at
// that instant to retire. A caller timeout never releases native ownership.
func (p *Publisher) Withdraw(ctx context.Context) error {
	p.mu.Lock()
	p.setLocked(netip.AddrPort{})
	active := p.active
	p.mu.Unlock()
	if active == nil {
		return nil
	}
	select {
	case <-active.retired:
		return nil
	case <-ctx.Done():
		select {
		case <-active.retired:
			return nil
		default:
			return ctx.Err()
		}
	}
}

func (p *Publisher) setLocked(address netip.AddrPort) {
	if address == p.address {
		return
	}
	p.address = address
	p.version++
	if p.active != nil {
		p.active.cancel()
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
		active := &publication{cancel: cancel, retired: make(chan struct{})}
		p.active = active
		p.mu.Unlock()

		err := p.publish(ctx, address)
		cancel()
		if err != nil && p.failed != nil {
			p.failed(err)
		}

		p.mu.Lock()
		p.active = nil
		close(active.retired)
		if p.version == version {
			// Keep manual enrollment available if platform registration fails.
			// A subsequent enrollment state change can start a new registration.
			break
		}
	}
	p.running = false
	p.mu.Unlock()
}
