package lifecycle

import (
	"bufio"
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"strconv"
	"sync"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

const maxControlConnections = 8
const messageTimeout = 5 * time.Second
const confirmationTimeout = 60 * time.Second
const exitTimeout = 10 * time.Second
const startTimeout = 12 * time.Second

var (
	errAbsent   = errors.New("no local Rio endpoint")
	errBusy     = errors.New("Rio ownership is held")
	errNotReady = errors.New("local Rio has not published readiness")
)

type stream interface {
	io.ReadWriteCloser
	SetDeadline(time.Time) error
}

type localListener interface {
	Accept() (stream, error)
	Close() error
}

type retirement interface {
	io.Closer
	Wait(context.Context) error
}

type native struct {
	name string
	sid  string
}

type Config struct {
	Listen         string
	Provider       string
	ListenExplicit bool
}

type service struct {
	mu        sync.Mutex
	cancel    context.CancelFunc
	instance  string
	address   string
	config    Config
	state     string
	revision  uint64
	client    *Client
	requester stream
}

func (s *service) snapshot() Status {
	s.mu.Lock()
	defer s.mu.Unlock()
	status := Status{Type: "status", Version: wireVersion, Instance: s.instance,
		State: s.state, Roster: "unavailable", Impact: shutdownImpact}
	if s.state == "ready" {
		clients := []Client{}
		if s.client != nil {
			clients = append(clients, *s.client)
		}
		status.Roster = "standalone"
		status.Revision = strconv.FormatUint(s.revision, 10)
		status.Clients = &clients
		status.Address, status.Listen, status.Provider = s.address, s.config.Listen, s.config.Provider
	}
	return status
}

func (s *service) publishReady(address string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.state != "starting" {
		return false
	}
	s.address = address
	s.state = "ready"
	return true
}

func (s *service) withdraw() {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.state = "stopping"
}

func (s *service) join(reply func() error) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.state != "ready" {
		return errNotReady
	}
	s.revision++
	s.client = &Client{ID: strconv.FormatUint(s.revision, 10), Label: "Unpaired voice attachment"}
	if err := reply(); err != nil {
		s.client = nil
		s.revision++
		return err
	}
	return nil
}

func (s *service) leave() {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.client = nil
	s.revision++
}

func (s *service) acceptStop(c stream, preview Status, req request) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.state != "ready" || preview.State != "ready" || preview.Roster != "standalone" ||
		req.Instance != s.instance || req.Instance != preview.Instance ||
		req.Revision != preview.Revision || req.Revision != strconv.FormatUint(s.revision, 10) {
		return false
	}
	s.state = "stopping"
	s.requester = c
	s.cancel()
	return true
}

// Keeps ownership of the accepted Stop connection with the service teardown.
func (s *service) handle(c stream) bool {
	r := bufio.NewReaderSize(c, maxFrame)
	var preview Status
	for {
		timeout := messageTimeout
		if preview.Instance != "" {
			timeout = confirmationTimeout
		}
		if c.SetDeadline(time.Now().Add(timeout)) != nil {
			return false
		}
		var req request
		fields, err := readFrame(r, &req)
		if err != nil || req.Version != wireVersion {
			return false
		}
		switch req.Type {
		case "status":
			if len(fields) != 2 {
				return false
			}
			preview = s.snapshot()
			if c.SetDeadline(time.Now().Add(messageTimeout)) != nil || writeFrame(c, preview) != nil {
				return false
			}
		case "stop":
			return len(fields) == 4 && s.acceptStop(c, preview, req)
		default:
			return false
		}
	}
}

type management struct {
	listener localListener
	mu       sync.Mutex
	clients  map[stream]struct{}
	workers  sync.WaitGroup
	done     chan error
}

func startManagement(listener localListener, s *service) *management {
	m := &management{listener: listener, clients: make(map[stream]struct{}), done: make(chan error, 1)}
	go func() {
		for {
			c, err := listener.Accept()
			if err != nil {
				m.done <- err
				return
			}
			m.mu.Lock()
			if len(m.clients) == maxControlConnections {
				m.mu.Unlock()
				c.Close()
				continue
			}
			m.clients[c] = struct{}{}
			m.mu.Unlock()
			m.workers.Add(1)
			go func() {
				defer m.workers.Done()
				keep := s.handle(c)
				m.mu.Lock()
				delete(m.clients, c)
				m.mu.Unlock()
				if !keep {
					c.Close()
				}
			}()
		}
	}()
	return m
}

func (m *management) close(acceptEnded bool, keep stream) error {
	err := m.listener.Close()
	if !acceptEnded {
		<-m.done
	}
	m.mu.Lock()
	for c := range m.clients {
		if c != keep {
			if e := c.Close(); !errors.Is(e, os.ErrClosed) && !errors.Is(e, net.ErrClosed) {
				err = errors.Join(err, e)
			}
		}
	}
	m.mu.Unlock()
	m.workers.Wait()
	return err
}

func serve(signal context.Context, n native, config Config, onReady func(string)) error {
	if err := signal.Err(); err != nil {
		return err
	}
	lease, err := n.lock("lease")
	if err != nil {
		return err
	}
	defer lease.Close()

	control, err := n.listen()
	if err != nil {
		return err
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	random := make([]byte, 16)
	if _, err := rand.Read(random); err != nil {
		return errors.Join(err, control.Close())
	}
	s := &service{instance: hex.EncodeToString(random), state: "starting", config: config, cancel: cancel}
	m := startManagement(control, s)
	watchDone := make(chan struct{})
	stopWatch := make(chan struct{})
	go func() {
		defer close(watchDone)
		select {
		case <-signal.Done():
			s.withdraw()
			cancel()
		case <-stopWatch:
		}
	}()
	defer func() { close(stopWatch); <-watchDone }()

	listener, err := net.Listen("tcp", config.Listen)
	if err != nil {
		s.withdraw()
		return errors.Join(err, m.close(false, nil))
	}
	if !s.publishReady(listener.Addr().String()) {
		return errors.Join(listener.Close(), m.close(false, nil))
	}
	onReady(listener.Addr().String())
	voiceDone := make(chan error, 1)
	go func() {
		voiceDone <- voice.ServeManaged(ctx, listener, voice.DeterministicReply, voice.Lifecycle{
			Admit: s.join, Detach: s.leave, Failed: s.withdraw,
		})
	}()

	acceptEnded := false
	select {
	case err = <-voiceDone:
		s.withdraw()
	case err = <-m.done:
		acceptEnded = true
		s.withdraw()
		cancel()
		err = errors.Join(err, <-voiceDone)
	}
	// Read the accepted requester under the same lock as the stop fence.
	s.mu.Lock()
	requester := s.requester
	s.mu.Unlock()
	err = errors.Join(err, m.close(acceptEnded, requester))
	if requester != nil {
		if err == nil {
			err = requester.SetDeadline(time.Now().Add(messageTimeout))
			if err == nil {
				err = writeFrame(requester, receipt{Type: "retired", Version: wireVersion, Instance: s.instance})
			}
		}
		err = errors.Join(err, requester.Close())
	}
	return err
}

func Inspect(ctx context.Context) (Status, error) {
	n, err := newNative()
	if err != nil {
		return Status{}, err
	}
	return inspect(ctx, n)
}

func inspect(ctx context.Context, n native) (Status, error) {
	c, _, err := n.dial(ctx, false)
	if err != nil {
		return Status{}, err
	}
	defer c.Close()
	if err := c.SetDeadline(controlDeadline(ctx, messageTimeout)); err != nil {
		return Status{}, err
	}
	return query(c, bufio.NewReaderSize(c, maxFrame))
}

func controlDeadline(ctx context.Context, duration time.Duration) time.Time {
	deadline := time.Now().Add(duration)
	if bound, ok := ctx.Deadline(); ok && bound.Before(deadline) {
		return bound
	}
	return deadline
}

func Stop(ctx context.Context, confirm func(Status) (bool, error)) error {
	n, err := newNative()
	if err != nil {
		return err
	}
	return stop(ctx, n, confirm)
}

func stop(ctx context.Context, n native, confirm func(Status) (bool, error)) error {
	c, observer, err := n.dial(ctx, true)
	if err != nil {
		return err
	}
	defer c.Close()
	defer observer.Close()
	if err := c.SetDeadline(controlDeadline(ctx, messageTimeout)); err != nil {
		return err
	}
	r := bufio.NewReaderSize(c, maxFrame)
	s, err := query(c, r)
	if err != nil {
		return err
	}
	if s.State != "ready" || s.Roster != "standalone" {
		return errors.New("Rio has no current roster available for confirmation")
	}
	expires := controlDeadline(ctx, confirmationTimeout)
	ok, err := confirm(s)
	if err != nil || !ok {
		return err
	}
	if ctx.Err() != nil || !time.Now().Before(expires) {
		return errors.New("Rio Stop confirmation expired before submission")
	}
	ctx, cancel := context.WithTimeout(ctx, exitTimeout)
	defer cancel()
	if err := c.SetDeadline(controlDeadline(ctx, exitTimeout)); err != nil {
		return err
	}
	unconfirmed := errors.New("Rio Stop unconfirmed")
	if err := writeFrame(c, request{Type: "stop", Version: wireVersion, Instance: s.Instance, Revision: s.Revision}); err != nil {
		return errors.Join(unconfirmed, err)
	}
	var retired receipt
	fields, err := readFrame(r, &retired)
	if err != nil || len(fields) != 3 || retired.Type != "retired" || retired.Version != wireVersion || retired.Instance != s.Instance {
		// The observation is tied to the previewed process, even if the receipt was lost.
		check, cancel := context.WithTimeout(ctx, 25*time.Millisecond)
		defer cancel()
		if observer.Wait(check) == nil {
			return errors.Join(unconfirmed, errors.New("original process exited without a graceful receipt"), err)
		}
		return errors.Join(unconfirmed, err)
	}
	if _, err := r.ReadByte(); !errors.Is(err, io.EOF) {
		return errors.Join(unconfirmed, fmt.Errorf("control connection did not retire: %v", err))
	}
	if err := observer.Wait(ctx); err != nil {
		return errors.Join(unconfirmed, err)
	}
	return nil
}
