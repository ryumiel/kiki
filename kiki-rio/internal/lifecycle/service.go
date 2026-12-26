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
	"net/netip"
	"os"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode"

	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
	"github.com/ryumiel/kiki/kiki-rio/internal/rioapp"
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
	Wait(context.Context) (clean bool, err error)
}

type native struct {
	name               string
	sid                string
	verificationLaunch *verificationLaunch
	setLANDiscovery    func(netip.AddrPort)
}

type Config struct {
	Listen         string
	Provider       string
	ListenExplicit bool
	PairingProfile string
}

type service struct {
	mu            sync.Mutex
	cancel        context.CancelFunc
	instance      string
	address       string
	config        Config
	state         string
	revision      uint64
	rosterChanged chan struct{}
	clients       []Client
	requester     stream
	host          *pairing.Host
	lan           *lanAccess
	memoryStartup []memoryOutcome
}

func (s *service) snapshot() Status {
	s.mu.Lock()
	defer s.mu.Unlock()
	status := Status{Type: "status", Version: wireVersion, Instance: s.instance,
		State: s.state, Roster: "unavailable", Impact: shutdownImpact}
	if s.state == "ready" {
		clients := append([]Client{}, s.clients...)
		status.Roster = "standalone"
		status.Revision = strconv.FormatUint(s.revision, 10)
		status.Clients = &clients
		status.Address, status.Listen, status.Provider = s.address, s.config.Listen, s.config.Provider
		status.PairingProfile = s.config.PairingProfile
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
	if s.lan != nil {
		s.lan.discovery.notify()
	}
	return true
}

func (s *service) withdraw() {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.stopAdmission()
}

// The caller owns s.mu.
func (s *service) stopAdmission() {
	s.state = "stopping"
	s.notifyRoster()
	if s.lan != nil {
		s.lan.discovery.notify()
	}
}

// The service mutex covers both the membership check and subscription. A
// change between the preview and wait must not require another transition.
func (s *service) notifyRoster() {
	if s.rosterChanged != nil {
		close(s.rosterChanged)
		s.rosterChanged = nil
	}
}

func (s *service) rosterChange(preview Status) <-chan struct{} {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.state != "ready" || preview.Revision != strconv.FormatUint(s.revision, 10) {
		return nil
	}
	if s.rosterChanged == nil {
		s.rosterChanged = make(chan struct{})
	}
	return s.rosterChanged
}

func (s *service) join(conn net.Conn, reply func() error) (func(), error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.state != "ready" {
		return nil, errNotReady
	}
	if err := reply(); err != nil {
		return nil, err
	}
	s.revision++
	s.notifyRoster()
	id := strconv.FormatUint(s.revision, 10)
	s.clients = append(s.clients, Client{ID: id, Label: rosterLabel(conn)})
	return func() {
		s.mu.Lock()
		defer s.mu.Unlock()
		for i, client := range s.clients {
			if client.ID == id {
				s.clients = slices.Delete(s.clients, i, i+1)
				s.revision++
				s.notifyRoster()
				return
			}
		}
	}, nil
}

func rosterLabel(conn net.Conn) string {
	paired, ok := conn.(interface{ PairingRosterNames() (app, device string) })
	if !ok {
		return "Unpaired voice attachment"
	}
	app, device := paired.PairingRosterNames()
	// Reserve room for both registered names and the separator in 128 runes.
	app, device = rosterName(app, 63), rosterName(device, 62)
	switch {
	case app != "" && device != "":
		return app + " · " + device
	case app != "":
		return app
	case device != "":
		return device
	default:
		return "Paired voice attachment"
	}
}

func rosterName(value string, limit int) string {
	value = strings.Map(func(r rune) rune {
		if unicode.IsControl(r) || unicode.In(r, unicode.Cf) {
			return ' '
		}
		return r
	}, value)
	runes := []rune(strings.Join(strings.Fields(value), " "))
	return strings.TrimSpace(string(runes[:min(len(runes), limit)]))
}

func (s *service) acceptStop(c stream, preview Status, expires time.Time, req request) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.state != "ready" || preview.State != "ready" || preview.Roster != "standalone" || !time.Now().Before(expires) ||
		req.Instance != s.instance || req.Instance != preview.Instance ||
		req.Revision != preview.Revision || req.Revision != strconv.FormatUint(s.revision, 10) {
		return false
	}
	s.stopAdmission()
	s.requester = c
	s.cancel()
	return true
}

// Keeps ownership of the accepted Stop connection with the service teardown.
func (s *service) handle(c stream) bool {
	r := bufio.NewReaderSize(c, maxFrame)
	var preview Status
	var expires time.Time
	for {
		deadline := expires
		if deadline.IsZero() {
			deadline = time.Now().Add(messageTimeout)
		}
		if c.SetDeadline(deadline) != nil {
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
			expires = time.Now().Add(confirmationTimeout)
		case "memorystartup":
			if len(fields) == 3 && preview.State == "ready" && req.Instance == preview.Instance && time.Now().Before(expires) {
				s.sendMemoryStartup(c)
			}
			return false
		case "waitroster":
			if len(fields) != 4 || preview.State != "ready" || req.Instance != preview.Instance || req.Revision != preview.Revision || !time.Now().Before(expires) {
				return false
			}
			if changed := s.rosterChange(preview); changed != nil {
				// This is the final request on this connection. EOF or another
				// frame abandons the wait and immediately frees the control slot.
				if c.SetDeadline(time.Now().Add(messageTimeout)) != nil {
					return false
				}
				gone := make(chan struct{})
				go func() { _, _ = r.ReadByte(); close(gone) }()
				select {
				case <-gone:
					return false
				case <-changed:
					// Stop the outstanding read before writing the final status.
					if c.SetDeadline(time.Now()) != nil {
						return false
					}
					<-gone
				}
			}
			current := s.snapshot()
			if current.State == "ready" && c.SetDeadline(time.Now().Add(messageTimeout)) == nil {
				_ = writeFrame(c, current)
			}
			return false
		case "stop":
			return len(fields) == 4 && s.acceptStop(c, preview, expires, req)
		case "paircode":
			if len(fields) != 3 || preview.State != "ready" || req.Instance != preview.Instance || time.Now().After(expires) {
				return false
			}
			invite, err := s.issueCode(req.Instance)
			if err == nil && c.SetDeadline(time.Now().Add(messageTimeout)) == nil {
				_ = writeFrame(c, invite)
			}
			return false
		case "lanstatus", "lanenable", "landisable":
			if preview.State == "ready" && req.Instance == preview.Instance && time.Now().Before(expires) {
				s.manageLAN(c, req, fields)
			}
			return false
		case confirmationGet, confirmationSet:
			if preview.State == "ready" && req.Instance == preview.Instance && time.Now().Before(expires) {
				s.manageCommandConfirmation(c, req, fields)
			}
			return false
		case "pairlist", "pairrevoke", "coregrant", "corerevoke":
			if preview.State == "ready" && req.Instance == preview.Instance && time.Now().Before(expires) {
				s.managePairings(c, req, len(fields))
			}
			return false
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
	closeErr error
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
				m.closeErr = joinCloseError(m.closeErr, c.Close())
				m.mu.Unlock()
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
					err := c.Close()
					m.mu.Lock()
					m.closeErr = joinCloseError(m.closeErr, err)
					m.mu.Unlock()
				}
			}()
		}
	}()
	return m
}

func (m *management) close(acceptEnded bool, keep stream) error {
	err := m.listener.Close()
	if !acceptEnded {
		err = joinCloseError(err, <-m.done)
	}
	m.mu.Lock()
	for c := range m.clients {
		if c != keep {
			err = joinCloseError(err, c.Close())
		}
	}
	m.mu.Unlock()
	m.workers.Wait()
	return errors.Join(err, m.closeErr)
}

func joinCloseError(previous, err error) error {
	if errors.Is(err, os.ErrClosed) || errors.Is(err, net.ErrClosed) {
		return previous
	}
	return errors.Join(previous, err)
}

func serve(signal context.Context, n native, config Config, onReady func(string)) error {
	return serveWithVoiceListener(signal, n, config, onReady, net.Listen)
}

func serveWithVoiceListener(signal context.Context, n native, config Config, onReady func(string), listenVoice func(string, string) (net.Listener, error)) error {
	return serveWithListeners(signal, n, config, onReady, listenVoice, n.listen)
}

func serveWithListeners(signal context.Context, n native, config Config, onReady func(string), listenVoice func(string, string) (net.Listener, error), listenControl func() (localListener, error)) (result error) {
	if err := signal.Err(); err != nil {
		return err
	}
	lease, err := n.lock("lease")
	if err != nil {
		return err
	}
	defer func() { result = errors.Join(result, lease.Close()) }()

	runVoice, err := managedGeneralVoice(signal, config)
	if err != nil {
		return err
	}

	var host *pairing.Host
	if config.PairingProfile != "" {
		profile, err := pairing.OpenProfile(config.PairingProfile)
		if err != nil {
			return err
		}
		host, err = pairing.OpenHost(profile)
		if err != nil {
			return err
		}
		defer host.Close()
	}
	control, err := listenControl()
	if err != nil {
		return err
	}
	ctx, cancel := managedVoiceContext(signal)
	defer cancel()
	random := make([]byte, 16)
	if _, err := rand.Read(random); err != nil {
		return errors.Join(err, control.Close())
	}
	s := &service{instance: hex.EncodeToString(random), state: "starting", config: config, cancel: cancel, host: host}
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

	listener, err := listenVoice("tcp", config.Listen)
	if err != nil {
		s.withdraw()
		return errors.Join(err, m.close(false, nil))
	}
	if host != nil {
		listener = host.Protect(listener, s.withPairing)
		lan, err := s.startLAN(listener, listenVoice, n.setLANDiscovery)
		if err != nil {
			s.withdraw()
			return errors.Join(err, listener.Close(), m.close(false, nil))
		}
		listener = lan
	}
	if !s.publishReady(listener.Addr().String()) {
		return errors.Join(listener.Close(), m.close(false, nil))
	}
	onReady(listener.Addr().String())
	voiceDone := make(chan error, 1)
	go func() {
		lifecycle := voice.Lifecycle{Admit: s.join, Failed: s.withdraw, MemoryStartup: s.recordMemoryStartup}
		voiceDone <- runVoice(ctx, listener, lifecycle)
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
	if host != nil {
		err = errors.Join(err, host.Close())
	}
	if requester != nil {
		err = finishStop(requester, s.instance, err)
	}
	return err
}

// managedVoiceContext retains application composition while the service retires
// its admission state before observing the launcher signal as cancellation.
func managedVoiceContext(signal context.Context) (context.Context, context.CancelFunc) {
	return context.WithCancel(context.WithoutCancel(signal))
}

func managedGeneralVoice(ctx context.Context, config Config) (func(context.Context, net.Listener, voice.Lifecycle) error, error) {
	switch config.Provider {
	case "deterministic":
		return func(ctx context.Context, listener net.Listener, lifecycle voice.Lifecycle) error {
			return rioapp.ServeManaged(ctx, listener, voice.DeterministicReply, lifecycle)
		}, nil
	case "openai":
		// The same-user child inherits the source selector. The startup check
		// neither contacts OpenAI nor retains the token.
		path := os.Getenv("RIO_CODEX_AUTH_PATH")
		if err := voice.CheckOpenAICredential(ctx, path); err != nil {
			if ctx.Err() != nil {
				return nil, ctx.Err()
			}
			return nil, ErrOpenAICredential
		}
		return func(ctx context.Context, listener net.Listener, lifecycle voice.Lifecycle) error {
			return rioapp.ServeManagedOpenAI(ctx, listener, path, lifecycle)
		}, nil
	case "grok":
		if config.PairingProfile == "" {
			return nil, errors.New("managed Grok General requires a pairing profile")
		}
		key := strings.TrimSpace(os.Getenv("XAI_API_KEY"))
		if key == "" {
			return nil, errors.New("managed Grok General requires XAI_API_KEY in the host process environment")
		}
		return func(ctx context.Context, listener net.Listener, lifecycle voice.Lifecycle) error {
			return rioapp.ServeManagedGrok(ctx, listener, key, lifecycle)
		}, nil
	default:
		return nil, errors.New("unsupported managed General provider")
	}
}

func finishStop(c stream, instance string, err error) error {
	if err == nil {
		err = c.SetDeadline(time.Now().Add(messageTimeout))
		if err == nil {
			err = writeFrame(c, receipt{Type: "retired", Version: wireVersion, Instance: instance})
		}
	}
	return errors.Join(err, c.Close())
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

// AwaitEmptyRoster observes only the selected instance. Stop still takes
// its own preview and requires explicit confirmation on another connection.
func AwaitEmptyRoster(ctx context.Context, instance string) (Status, error) {
	n, err := newNative()
	if err != nil {
		return Status{}, err
	}
	return awaitRoster(ctx, n, instance, 0)
}

func awaitRoster(ctx context.Context, n native, instance string, count int) (Status, error) {
	for {
		if err := ctx.Err(); err != nil {
			return Status{}, err
		}
		status, err := observeRoster(ctx, n, instance, count)
		if err != nil {
			return Status{}, err
		}
		if status.Clients == nil || status.State != "ready" || status.Instance != instance {
			return Status{}, errNotReady
		}
		if len(*status.Clients) == count {
			return status, nil
		}
	}
}

func observeRoster(ctx context.Context, n native, instance string, count int) (Status, error) {
	c, _, err := n.dial(ctx, false)
	if err != nil {
		return Status{}, err
	}
	defer c.Close()
	if err := c.SetDeadline(controlDeadline(ctx, messageTimeout)); err != nil {
		return Status{}, err
	}
	r := bufio.NewReaderSize(c, maxFrame)
	status, err := query(c, r)
	if err != nil {
		return Status{}, err
	}
	if status.State != "ready" || status.Instance != instance || status.Clients == nil {
		return Status{}, errNotReady
	}
	if len(*status.Clients) == count {
		return status, nil
	}
	if err := writeFrame(c, request{Type: "waitroster", Version: wireVersion, Instance: instance, Revision: status.Revision}); err != nil {
		return Status{}, err
	}
	next, err := readStatus(r)
	if err == nil && next.Revision == status.Revision {
		return Status{}, errors.New("unchanged Rio roster notification")
	}
	return next, err
}

func controlDeadline(ctx context.Context, duration time.Duration) time.Time {
	deadline := time.Now().Add(duration)
	if bound, ok := ctx.Deadline(); ok && bound.Before(deadline) {
		return bound
	}
	return deadline
}

func Stop(ctx context.Context, confirm func(context.Context, Status) (bool, error)) error {
	n, err := newNative()
	if err != nil {
		return err
	}
	return stop(ctx, n, confirm)
}

func stop(ctx context.Context, n native, confirm func(context.Context, Status) (bool, error)) error {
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
	confirmation, cancelConfirmation := context.WithTimeout(ctx, confirmationTimeout)
	defer cancelConfirmation()
	ok, err := confirm(confirmation, s)
	if err != nil || !ok {
		return err
	}
	if confirmation.Err() != nil {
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
		if _, waitErr := observer.Wait(check); waitErr == nil {
			return errors.Join(unconfirmed, errors.New("original process exited without a graceful receipt"), err)
		}
		return errors.Join(unconfirmed, err)
	}
	if _, err := r.ReadByte(); !errors.Is(err, io.EOF) {
		return errors.Join(unconfirmed, fmt.Errorf("control connection did not retire: %v", err))
	}
	clean, err := observer.Wait(ctx)
	if err != nil {
		return errors.Join(unconfirmed, err)
	}
	if !clean {
		return errors.Join(unconfirmed, errors.New("original process exited unsuccessfully"))
	}
	return nil
}
