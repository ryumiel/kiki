package lifecycle

import (
	"context"
	"encoding/json"
	"errors"
	"log"
	"net"
	"net/netip"
	"sync"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/landiscovery"
	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
)

const discoveryWithdrawalTimeout = 2 * time.Second

type LANStatus struct {
	Type     string `json:"type"`
	Version  int    `json:"version"`
	Instance string `json:"instance"`
	Result   string `json:"result"`
	Address  string `json:"address,omitempty"`
}

type lanIngress struct {
	listener interface {
		net.Listener
		Retire() []<-chan struct{}
	}
	address  string
	done     chan struct{}
	finished chan struct{}
}

type lanAccess struct {
	net.Listener
	listen     func(string, string) (net.Listener, error)
	service    *service
	accepted   chan net.Conn
	localError chan error
	done       chan struct{}
	closeOnce  sync.Once
	closeErr   error
	forwarders sync.WaitGroup
	discovery  *lanDiscovery
	withdraw   func(context.Context) error

	// The service lock owns the active and retiring ingress state.
	active   *lanIngress
	retiring []<-chan struct{}
}

func validLANAddress(value string) bool {
	address, err := netip.ParseAddrPort(value)
	return err == nil && address.Port() != 0 && address.Addr().IsPrivate() && address.Addr().Zone() == "" &&
		address == netip.AddrPortFrom(address.Addr().Unmap(), address.Port()) && address.String() == value
}

func (s *service) startLAN(local net.Listener, listen func(string, string) (net.Listener, error), set func(netip.AddrPort)) (*lanAccess, error) {
	address, err := s.host.LANAddress()
	if err != nil || (address != "" && !validLANAddress(address)) {
		return nil, pairing.ErrUnavailable
	}
	var withdraw func(context.Context) error
	if set == nil {
		publisher := landiscovery.NewPublisher(func(err error) {
			log.Printf("Rio LAN discovery: %v", err)
		})
		set, withdraw = publisher.Set, publisher.Withdraw
	}
	lan := &lanAccess{Listener: local, listen: listen, service: s, accepted: make(chan net.Conn),
		localError: make(chan error, 1), done: make(chan struct{}),
		discovery: newLANDiscovery(set), withdraw: withdraw}
	s.mu.Lock()
	s.lan = lan
	if address != "" {
		// A previously selected interface can be absent at startup. Keep the
		// local service available and report that LAN is unavailable.
		if raw, err := listen("tcp", address); err == nil {
			s.startIngress(raw, address)
		}
	}
	lan.startLocal()
	lan.forwarders.Go(func() {
		lan.discovery.watch(lan, s.host.EnrollmentAvailability)
	})
	s.mu.Unlock()
	return lan, nil
}

func (l *lanAccess) startLocal() {
	l.forwarders.Go(func() {
		l.forward(l.Listener, l.done, func(err error) { l.localError <- err })
	})
}

func (l *lanAccess) forward(listener net.Listener, stopped <-chan struct{}, ended func(error)) {
	for {
		conn, err := listener.Accept()
		if err != nil {
			ended(err)
			return
		}
		select {
		case l.accepted <- conn:
		case <-stopped:
			_ = conn.Close()
			return
		case <-l.done:
			_ = conn.Close()
			return
		}
	}
}

func (l *lanAccess) Accept() (net.Conn, error) {
	select {
	case conn := <-l.accepted:
		return conn, nil
	case err := <-l.localError:
		return nil, err
	case <-l.done:
		return nil, net.ErrClosed
	}
}

func (l *lanAccess) Close() error {
	l.closeOnce.Do(func() {
		l.service.mu.Lock()
		close(l.done)
		l.stopIngress()
		l.service.lan = nil
		if l.discovery != nil {
			l.discovery.set(netip.AddrPort{})
		}
		l.service.mu.Unlock()
		l.closeErr = l.Listener.Close()
		// Join the intent watcher before waiting on its last registration.
		// The voice owner retires the current attachment after Close returns.
		l.forwarders.Wait()
		if l.withdraw != nil {
			ctx, cancel := context.WithTimeout(context.Background(), discoveryWithdrawalTimeout)
			defer cancel()
			if err := l.withdraw(ctx); err != nil {
				log.Printf("Rio LAN discovery withdrawal unconfirmed: %v", err)
			}
		}
	})
	return l.closeErr
}

func (s *service) startIngress(raw net.Listener, address string) {
	lan := s.lan
	ingress := &lanIngress{address: address, done: make(chan struct{}), finished: make(chan struct{})}
	ingress.listener = s.host.Protect(raw, func(run func() string) string {
		return s.withPairing(func() string {
			if lan.active != ingress {
				return "unavailable"
			}
			return run()
		})
	})
	lan.active = ingress
	lan.discovery.notify()
	lan.forwarders.Go(func() {
		defer close(ingress.finished)
		lan.forward(ingress.listener, ingress.done, func(error) {
			s.mu.Lock()
			defer s.mu.Unlock()
			if lan.active == ingress {
				lan.stopIngress()
			}
		})
	})
}

func (l *lanAccess) stopIngress() {
	if l.active != nil {
		ingress := l.active
		l.active = nil
		l.discovery.notify()
		close(ingress.done)
		// Accept can own a raw socket that is not yet in the protected
		// listener's pending slot. Join the forwarding worker as well.
		l.retiring = append(l.retiring, ingress.finished)
		l.retiring = append(l.retiring, ingress.listener.Retire()...)
	}
}

func (l *lanAccess) pendingRetirements() []<-chan struct{} {
	pending := l.retiring[:0]
	for _, ack := range l.retiring {
		select {
		case <-ack:
		default:
			pending = append(pending, ack)
		}
	}
	l.retiring = pending
	return append([]<-chan struct{}(nil), pending...)
}

func (s *service) manageLAN(c stream, req request, fields map[string]json.RawMessage) {
	expected := 3
	if req.Type == "lanenable" {
		expected++
		if !validLANAddress(req.Address) {
			return
		}
	}
	if len(fields) != expected {
		return
	}
	deadline := time.Now().Add(messageTimeout)
	if c.SetDeadline(deadline) != nil {
		return
	}
	reply, retirements := s.changeLAN(req)
	if len(retirements) > 0 {
		timer := time.NewTimer(time.Until(deadline))
		defer timer.Stop()
		for _, retired := range retirements {
			select {
			case <-retired:
			case <-timer.C:
				return
			}
		}
	}
	_ = writeFrame(c, reply)
}

func (s *service) changeLAN(req request) (LANStatus, []<-chan struct{}) {
	s.mu.Lock()
	defer s.mu.Unlock()
	reply := LANStatus{Type: req.Type, Version: wireVersion, Instance: req.Instance, Result: "unavailable"}
	lan := s.lan
	if lan == nil || s.state != "ready" || s.instance != req.Instance {
		return reply, nil
	}
	switch req.Type {
	case "lanenable":
		if len(lan.pendingRetirements()) != 0 {
			return reply, nil
		}
		if lan.active != nil {
			if req.Address != lan.active.address {
				return reply, nil
			}
			break
		}
		raw, err := lan.listen("tcp", req.Address)
		if err != nil {
			return reply, nil
		}
		if s.host.SetLANAddress(req.Address) != nil {
			_ = raw.Close()
			return reply, nil
		}
		s.startIngress(raw, req.Address)
	case "landisable":
		// Fence immediately even if persistence cannot be confirmed.
		lan.stopIngress()
		retirements := lan.pendingRetirements()
		if s.host.SetLANAddress("") == nil {
			reply.Result = "disabled"
		}
		return reply, retirements
	}
	if len(lan.pendingRetirements()) != 0 {
		return reply, nil
	}
	if lan.active != nil {
		reply.Result, reply.Address = "enabled", lan.active.address
	} else if address, err := s.host.LANAddress(); err == nil && address == "" {
		reply.Result = "disabled"
	}
	return reply, nil
}

func ManageLAN(ctx context.Context, command, address string) (LANStatus, error) {
	if command == "lanenable" && !validLANAddress(address) {
		return LANStatus{}, errors.New("LAN address must be an explicit private IP and port")
	}
	var reply LANStatus
	status, fields, err := protectedControlRequest(ctx, request{Type: command, Address: address}, &reply)
	if err != nil {
		return LANStatus{}, err
	}
	if reply.Type != command || reply.Version != wireVersion || reply.Instance != status.Instance {
		return LANStatus{}, pairing.ErrUnavailable
	}
	switch {
	case reply.Result == "enabled" && command != "landisable" && len(fields) == 5 &&
		validLANAddress(reply.Address) && (command != "lanenable" || reply.Address == address):
		return reply, nil
	case reply.Result == "disabled" && command != "lanenable" && len(fields) == 4 && reply.Address == "":
		return reply, nil
	default:
		return LANStatus{}, pairing.ErrUnavailable
	}
}
