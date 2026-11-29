package voice

import (
	"bufio"
	"context"
	"encoding/base64"
	"errors"
	"io"
	"log"
	"net"
	"slices"
	"sync"
	"sync/atomic"
	"time"
)

const (
	helloTimeout       = 5 * time.Second
	voiceWriteTimeout  = 5 * time.Second
	generationTimeout  = 30 * time.Second
	deliveryQueueSize  = 64
	maxRetiringWriters = 8
	providerQueueSize  = 64
	inputTimeout       = 10 * time.Second
)

type serviceConfig struct {
	// Only a transport with independently verified client identity may
	// grant action authority. The standalone TCP listener supplies none.
	authorizeDCSActions      func(net.Conn) bool
	mode                     string
	truncateAnyPart          bool
	respondsOnCommit         bool
	immediate                *responderProvider
	dcs                      *DCSRoute
	setup                    func(context.Context, object) (streamingProvider, error)
	setupTimeout             time.Duration
	deadline                 func() (<-chan time.Time, func())
	beforeProviderWrite      func(context.Context, providerActionID) bool
	beforeProviderFact       func(context.Context, providerFact)
	inputNow                 func() time.Time
	writerSettled            func(net.Conn)
	correctionNow            func() time.Time
	correctionTimer          func(time.Duration) (<-chan time.Time, func())
	probeTimeout             time.Duration
	probeNow                 func() time.Time
	observeCorrection        func(correctionObservation)
	afterProviderFact        func(providerFact)
	afterVoiceCommand        func(command)
	observeOutputCompletion  func(*deliveryState)
	afterDCSRetirement       func()
	afterDCSContextUpdate    func(*coreContext)
	beforeInterruptionResult func(context.Context, interruptionWriteResult)
	afterInterruptionResult  func(interruptionWriteResult, bool)
	lifecycle                *Lifecycle
}

// Lifecycle coordinates managed attachment admission with the host Stop fence.
type Lifecycle struct {
	Admit  func(reply func() error) error
	Detach func()
	Failed func()
}

// Serve keeps the deterministic entry point and uses the same attachment and
// operation owners as an internally configured streaming provider.
func Serve(ctx context.Context, ln net.Listener, respond Responder) error {
	return serveVoice(ctx, ln, serviceConfig{immediate: &responderProvider{respond: respond, slot: make(chan struct{}, 1)}})
}

func ServeManaged(ctx context.Context, ln net.Listener, respond Responder, lifecycle Lifecycle) error {
	return serveVoice(ctx, ln, serviceConfig{
		immediate: &responderProvider{respond: respond, slot: make(chan struct{}, 1)},
		lifecycle: &lifecycle,
	})
}

type deliveryEpoch struct {
	revoked         atomic.Bool
	retiredPlayback *pendingPlaybackPublication // service owner only
	dcsRetirement   *dcsOutputRetirement        // service owner only
}

type deliveryItem struct {
	message         object
	transcript      object
	epoch           *deliveryEpoch
	turn            *deliveryEpoch
	pcm             *deliveryPCM
	completed       *deliveryState
	abort           *deliveryState
	fence           *deliveryEpoch
	retireAfterBusy *voiceOperation
}

type deliveryState struct {
	published, complete atomic.Bool
	drainPending        bool // serialized service owner only
	token               uint64
	response            string
	part                assistantPart
	itemVerified        bool
	frames              sync.Mutex
	sent, inFlightEnd   int
	dcsHistory          *dcsOutputHistory // service owner only
}

type dcsOutputHistory struct {
	owner       dcsOutputOwner
	pilotItem   string
	items       []string
	part        assistantPart
	observation *dcsObservation
	actionSent  bool
}

type dcsOutputOwner struct {
	operation *voiceOperation
	peer      *voiceAttachment
	epoch     *deliveryEpoch
}

type dcsOutputRetirement struct {
	owner         dcsOutputOwner
	delivery      *deliveryState
	history       *dcsOutputHistory
	correction    *outputCorrection
	reported      int
	fenced        bool
	extrasHandled bool
	recoverAudio  bool
}
type deliveryPCM struct {
	operation      any
	output, offset int
	pcm            []byte
	state          *deliveryState
}

type voiceAttachment struct {
	*attachment
	conn                   net.Conn
	out                    chan deliveryItem
	epoch                  *deliveryEpoch
	delivery               *deliveryState
	rejectedHealthRequests map[int]struct{}
	retireAfterBusy        *voiceOperation
	managedMu              sync.Mutex
	managedClosed          bool
	managedAdmitted        bool
	managedHello           chan struct{}
}

type acceptedPeer struct{ net.Conn }
type listenerEnd struct{ error }
type readCommand struct {
	peer *voiceAttachment
	cmd  command
}
type readEnd struct {
	peer *voiceAttachment
	err  error
}
type writerEnd struct {
	peer *voiceAttachment
}
type writerBusySent struct {
	peer *voiceAttachment
	op   *voiceOperation
}
type writerFence struct{ epoch *deliveryEpoch }
type writerFinal struct {
	peer  *voiceAttachment
	state *deliveryState
}
type setupResult struct {
	operation *voiceOperation
	provider  streamingProvider
	err       error
}
type providerUpdate struct {
	operation *voiceOperation
	fact      providerFact
}
type dcsWriterWithdrawal struct {
	operation *voiceOperation
	turn      uint64
	current   *coreContext
}
type dcsToolResult struct {
	reserved   bool
	operation  *voiceOperation
	generation *generation
	call       *dcsToolCall
	result     object
}
type providerFailure struct {
	operation *voiceOperation
	token     uint64
}

type providerWriteBegin struct {
	op     *voiceOperation
	action providerAction
	permit chan bool
}

type providerWriteFailure struct {
	op     *voiceOperation
	id     providerActionID
	unsent bool
}

type inputLease struct {
	token          uint64
	utterance      int
	origin         *voiceAttachment
	epoch          *deliveryEpoch
	queuedAppends  int
	startedAppends int
	transition     providerActionKind

	appendDispatch     *providerDispatch
	transitionDispatch *providerDispatch
	reply              *command
	deadline           <-chan time.Time
	stop               func()
	provisional        map[string]string
	reportInactive     bool
	routing            object
	dcs                *dcsTurn
	cutoff             inputCutoff
}

type pilotTurn struct {
	origin    *voiceAttachment
	epoch     *deliveryEpoch
	delivery  *deliveryEpoch
	item      string
	published bool
}

type voiceOperation struct {
	dcsLast, dcsCurrent *coreContext
	dcsFenced           *coreBinding
	dcsActions          bool
	state               conversation
	origin              *voiceAttachment
	start               command
	ctx                 context.Context
	cancel              context.CancelFunc
	setupCtx            context.Context
	stopSetup           context.CancelFunc
	provider            voiceProvider
	writes              chan providerAction
	interrupt           interruptionState
}

type generation struct {
	dcs                          *dcsTurn
	dcsToolUsed                  bool
	dcsActionItem                string
	dcsInputItem                 string
	dcsUnanswered                bool
	dcsRetirement                *dcsOutputRetirement
	dcsTerminalItems             []string
	reply                        *command
	token                        uint64
	origin                       *voiceAttachment
	epoch                        *deliveryEpoch
	response                     string
	part, donePart, terminalPart assistantPart
	finalTranscript              string
	terminal                     bool
	retired                      bool
	cancelWrite                  *providerDispatch
	assistantItems               map[string]struct{}

	createDispatch *providerDispatch

	deadline <-chan time.Time
	stop     func()
}

type voiceService struct {
	workers            sync.WaitGroup
	ctx                context.Context
	config             serviceConfig
	events             chan any
	state              conversation
	current            *voiceAttachment
	operation          *voiceOperation
	generation         *generation
	input              *inputLease
	pilot              *pilotTurn
	nextToken          uint64
	outcomes           []dcsOutcomeRecord
	pendingOutcomes    int
	closeMu            sync.Mutex
	connectionCloseErr error
	// Only actual writer completion removes a retired peer or epoch.
	retiring map[*voiceAttachment]struct{}
	fences   map[*deliveryEpoch]*voiceAttachment
}

func serveVoice(ctx context.Context, ln net.Listener, cfg serviceConfig) (result error) {
	if cfg.mode == "" {
		cfg.mode = "general"
	}
	if cfg.mode != "dcs" {
		cfg.dcs = nil
	}
	ctx, cancel := context.WithCancel(ctx)
	s := &voiceService{ctx: ctx, config: cfg, events: make(chan any), retiring: make(map[*voiceAttachment]struct{}), fences: make(map[*deliveryEpoch]*voiceAttachment)}
	defer func() {
		cancel()
		listenerErr := ln.Close()
		s.end()
		if s.current != nil {
			s.detach(s.current)
		}
		s.workers.Wait()
		if cfg.lifecycle != nil {
			if errors.Is(listenerErr, net.ErrClosed) {
				listenerErr = nil
			}
			result = errors.Join(result, listenerErr, s.connectionCloseErr)
		}
	}()
	s.launch(func() {
		for {
			conn, err := ln.Accept()
			if err != nil {
				if ctx.Err() == nil && cfg.lifecycle != nil && cfg.lifecycle.Failed != nil {
					cfg.lifecycle.Failed()
				}
				s.post(ctx, listenerEnd{err})
				return
			}
			if !s.post(ctx, acceptedPeer{conn}) {
				s.closeConnection(conn)
				return
			}
		}
	})
	for {
		var expired <-chan time.Time
		if s.generation != nil {
			expired = s.generation.deadline
		}
		var inputExpired <-chan time.Time
		if s.input != nil {
			inputExpired = s.input.deadline
		}
		var setupExpired <-chan struct{}
		var correctionExpired <-chan time.Time
		if op := s.operation; op != nil && op.setupCtx != nil {
			setupExpired = op.setupCtx.Done()
		}
		if op := s.operation; op != nil && op.interrupt.current != nil {
			correctionExpired = op.interrupt.current.timer
		}
		select {
		case <-ctx.Done():
			return nil
		case <-inputExpired:
			s.expireInput()
		case <-correctionExpired:
			s.expireCorrection(s.operation.interrupt.current)
		case <-setupExpired:
			s.setupFailed(s.operation)
		case <-expired:
			s.lose()
		case item := <-s.events:
			switch e := item.(type) {
			case acceptedPeer:
				s.attach(e.Conn)
			case listenerEnd:
				if ctx.Err() != nil {
					return nil
				}
				return e.error
			case readCommand:
				if s.current == e.peer {
					err := e.peer.handle(e.cmd)
					if observe := s.config.afterVoiceCommand; observe != nil {
						observe(e.cmd)
					}
					if err != nil {
						s.detach(e.peer)
					}
				}
			case readEnd:
				if s.current == e.peer {
					s.detach(e.peer)
					if !errors.Is(e.err, io.EOF) && !errors.Is(e.err, net.ErrClosed) {
						log.Print("voice attachment input closed")
					}
				}
			case writerEnd:
				if s.current == e.peer {
					s.detach(e.peer)
				}
				delete(s.retiring, e.peer)
				for epoch, peer := range s.fences {
					if peer == e.peer {
						epoch.retiredPlayback = nil
						s.settleDCSWriterFence(peer, epoch)
						delete(s.fences, epoch)
					}
				}
				if s.config.writerSettled != nil {
					s.config.writerSettled(e.peer.conn)
				}
			case writerFence:
				peer := s.fences[e.epoch]
				delete(s.fences, e.epoch)
				s.settleDCSWriterFence(peer, e.epoch)
				s.settlePlaybackPublication(peer, e.epoch)
				s.interruptionFenced(e.epoch)
			case writerBusySent:
				if s.current == e.peer && s.operation == e.op && e.peer.retireAfterBusy == e.op {
					s.detach(e.peer)
				}
			case writerFinal:
				if p := s.current; p == e.peer && p.delivery == e.state && p.output != 0 && e.state.drainPending {
					if p.completePlayback() != nil {
						s.detach(p)
					}
				}
			case setupResult:
				s.setupFinished(e)
			case dcsHealthUpdate:
				if s.operation == e.operation {
					s.publishDCSHealth()
				}
			case dcsContextUpdate:
				if !e.onlyIfMissing || e.operation.dcsCurrent == nil {
					s.updateDCSContext(e.operation, e.current)
					if s.config.afterDCSContextUpdate != nil {
						s.config.afterDCSContextUpdate(e.current)
					}
				}
			case dcsWriterWithdrawal:
				s.retireDCSWriterTurn(e)
			case dcsToolResult:
				s.onDCSToolResult(e)
			case providerUpdate:
				if s.operation == e.operation {
					s.onProvider(e.fact)
					if observe := s.config.afterProviderFact; observe != nil {
						observe(e.fact)
					}
				}
			case providerWriteBegin:
				e.permit <- s.operation == e.op && s.beginProviderWrite(e.action)
			case providerWriteFailure:
				if s.operation == e.op {
					s.providerWriteFailed(e)
				}
			case interruptionWriteResult:
				current := s.operation == e.op
				if current {
					s.interruptionWritten(e)
				}
				if observe := s.config.afterInterruptionResult; observe != nil {
					observe(e, current)
				}
			case providerFailure:
				if s.operation == e.operation && (e.token == 0 || (s.generation != nil && s.generation.token == e.token)) {
					if s.config.immediate != nil && e.token != 0 {
						origin := s.generation.origin
						s.finishGeneration()
						s.detach(origin)
					} else {
						s.lose()
					}
				}
			}
		}
		s.advanceInterruption()
	}
}

func (s *voiceService) launch(run func()) {
	s.workers.Go(run)
}

func (s *voiceService) post(ctx context.Context, ev any) bool {
	select {
	case s.events <- ev:
		return true
	case <-ctx.Done():
		return false
	}
}

func (p *voiceAttachment) enqueue(item deliveryItem) error {
	select {
	case p.out <- item:
		return nil
	default:
		return errors.New("voice delivery queue full")
	}
}

func (s *voiceService) admissionBlocked() bool {
	// A retired writer and a provider input transition settle independently.
	// A clear ACK releases the input gate even if a writer is still retiring.
	settlingInput := s.input != nil && s.input.transition != 0
	return settlingInput || s.generation != nil || len(s.retiring) > 0 || len(s.fences) > 0
}

func (s *voiceService) attach(conn net.Conn) {
	if s.current != nil || len(s.retiring) >= maxRetiringWriters {
		s.closeConnection(conn)
		return
	}
	p := &voiceAttachment{conn: conn, out: make(chan deliveryItem, deliveryQueueSize), epoch: &deliveryEpoch{}}
	if s.config.lifecycle != nil && s.config.lifecycle.Admit != nil {
		p.managedHello = make(chan struct{}, 1)
	}
	p.attachment = &attachment{
		session:    &s.state,
		dcs:        s.config.dcs,
		dcsActions: s.config.dcs != nil && s.config.authorizeDCSActions != nil && s.config.authorizeDCSActions(conn),
		coreStatus: s.dcsHealth,
		outcomes:   s.outcomeSnapshot,
		mode:       s.config.mode,
		send:       func(m object) error { return p.enqueue(deliveryItem{message: m}) },
		start:      func(c command, state conversation) error { return s.start(p, c, state) },
		end:        s.end,
		statusHeld: func() bool { return s.operation != nil && s.operation.provider == nil },
		busy:       s.admissionBlocked,
		completing: func() bool { return s.generation != nil },
		deferDrain: func() bool {
			if p.delivery == nil || p.delivery.complete.Load() {
				return false
			}
			p.delivery.drainPending = true
			return true
		},
		revoke: func(ending bool) error { return s.revoke(p, ending) },
		submit: func(c command, pcm []byte) error { return s.submit(p, c, pcm) },
	}
	if s.config.immediate == nil {
		p.admit = func(c command) {
			p.rejectedHealthRequests = nil
			s.admitInput(p, c)
		}
		p.stage = s.stageInput
		p.discard = func() { s.retireInput(p, false) }
		p.interrupt = func(c command) (bool, error) { return s.handleInterruption(p, c) }
	}
	s.current = p
	if s.operation != nil && !p.dcsActions {
		// A provider conversation that admits an unverified attachment
		// cannot recover action authority through a later reconnect.
		s.operation.dcsActions = false
	}
	s.launch(func() {
		err := readVoiceCommands(conn, func(c command) bool {
			if !s.post(s.ctx, readCommand{p, c}) {
				return false
			}
			if p.managedHello != nil && c.kind == "hello" {
				// The managed writer owns admission. Park only the reader so
				// queued commands cannot affect the conversation before it.
				select {
				case _, admitted := <-p.managedHello:
					return admitted
				case <-s.ctx.Done():
					return false
				}
			}
			return true
		})
		s.post(s.ctx, readEnd{p, err})
	})
	s.launch(func() {
		s.writeDelivery(p)
		s.post(s.ctx, writerEnd{p})
	})
}

func readVoiceCommands(conn net.Conn, forward func(command) bool) error {
	if err := conn.SetReadDeadline(time.Now().Add(helloTimeout)); err != nil {
		return err
	}
	r := bufio.NewReaderSize(conn, maxLine)
	first := true
	for {
		line, err := readLine(r)
		if err != nil {
			return err
		}
		c, err := decode(line)
		if err != nil {
			return err
		}
		if first {
			if c.kind != "hello" {
				return errWire
			}
			if err = conn.SetReadDeadline(time.Time{}); err != nil {
				return err
			}
			first = false
		}
		if !forward(c) {
			return nil
		}
	}
}

func (s *voiceService) writeDelivery(p *voiceAttachment) error {
	for item := range p.out {
		if item.fence != nil {
			if !s.post(s.ctx, writerFence{item.fence}) {
				return s.ctx.Err()
			}
			continue
		}
		if item.epoch != nil && item.epoch.revoked.Load() {
			continue
		}
		if item.turn != nil && item.turn.revoked.Load() {
			continue
		}
		if item.abort != nil && (!item.abort.published.Load() || item.abort.complete.Load()) {
			continue
		}
		if item.transcript != nil {
			if err := writeMessage(p.conn, item.transcript, voiceWriteTimeout); err != nil {
				return err
			}
			// A stop may have retired the output while the transcript write
			// was in flight. The final frame requires its own fence check.
			if item.epoch.revoked.Load() {
				continue
			}
		}
		if item.pcm != nil {
			if err := writeAudio(p.conn, item.epoch, item.pcm); err != nil {
				return err
			}
		} else if err := s.writeDeliveryMessage(p, item.message); err != nil {
			return err
		}
		if item.retireAfterBusy != nil {
			if !s.post(s.ctx, writerBusySent{peer: p, op: item.retireAfterBusy}) {
				return s.ctx.Err()
			}
		}
		if item.completed != nil {
			item.completed.complete.Store(true)
			if !s.post(s.ctx, writerFinal{p, item.completed}) {
				return s.ctx.Err()
			}
		}
	}
	return nil
}

func (s *voiceService) writeDeliveryMessage(p *voiceAttachment, message object) error {
	lifecycle := s.config.lifecycle
	if lifecycle == nil || lifecycle.Admit == nil || message["type"] != "hello_reply" {
		return writeMessage(p.conn, message, voiceWriteTimeout)
	}
	p.managedMu.Lock()
	defer p.managedMu.Unlock()
	if p.managedClosed {
		return net.ErrClosed
	}
	if err := lifecycle.Admit(func() error {
		return writeMessage(p.conn, message, voiceWriteTimeout)
	}); err != nil {
		return err
	}
	p.managedAdmitted = true
	p.managedHello <- struct{}{}
	return nil
}

func (s *voiceService) closeConnection(conn net.Conn) {
	err := conn.Close()
	if s.config.lifecycle == nil || err == nil || errors.Is(err, net.ErrClosed) {
		return
	}
	s.closeMu.Lock()
	defer s.closeMu.Unlock()
	if s.connectionCloseErr == nil {
		s.connectionCloseErr = err
	}
}

func (s *voiceService) detach(p *voiceAttachment) {
	if s.current != p {
		return
	}
	s.prepareDCSOutputRetirement(p)
	s.current = nil
	s.dropInterruption(p, "")
	if s.operation != nil {
		s.operation.interrupt.retiredPlayback = nil
	}
	p.rejectedHealthRequests = nil
	p.retireAfterBusy = nil
	s.retireEpoch(p.epoch)
	s.retireInput(p, false)
	s.retiring[p] = struct{}{}
	close(p.out)
	// Closing the connection first interrupts an in-flight managed hello.
	s.closeConnection(p.conn)
	if lifecycle := s.config.lifecycle; lifecycle != nil {
		p.managedMu.Lock()
		p.managedClosed = true
		if p.managedHello != nil {
			close(p.managedHello)
		}
		if p.managedAdmitted && lifecycle.Detach != nil {
			lifecycle.Detach()
		}
		p.managedMu.Unlock()
	}
}

func writeAudio(conn net.Conn, epoch *deliveryEpoch, audio *deliveryPCM) error {
	for offset := 0; offset < len(audio.pcm); offset += maxFrame * 2 {
		audio.state.frames.Lock()
		if epoch.revoked.Load() {
			audio.state.frames.Unlock()
			return nil
		}
		frame := audio.pcm[offset:min(offset+maxFrame*2, len(audio.pcm))]
		start := audio.offset + offset/2
		audio.state.inFlightEnd = start + len(frame)/2
		audio.state.frames.Unlock()
		m := object{"type": "output_audio", "operation_id": audio.operation, "output_id": audio.output, "start_sample": start, "pcm_base64": base64.StdEncoding.EncodeToString(frame)}
		err := writeMessage(conn, m, voiceWriteTimeout)
		audio.state.frames.Lock()
		if err == nil {
			audio.state.sent = audio.state.inFlightEnd
		}
		audio.state.inFlightEnd = 0
		audio.state.frames.Unlock()
		if err != nil {
			return err
		}
		audio.state.published.Store(true)
	}
	return nil
}

func (s *voiceService) retireEpoch(epoch *deliveryEpoch) {
	epoch.revoked.Store(true)
	g := s.generation
	if g == nil || g.epoch != epoch {
		return
	}
	if g.dcs != nil {
		g.dcs.retire()
		// A provider create write alone does not make an acknowledged
		// utterance part of completed discussion. A sent Core action does.
		if g.dcsRetirement == nil && g.part.item == "" && !g.dcs.dispatch.started() {
			s.rememberRetiredDCSItem(g.dcsInputItem)
			g.dcsUnanswered = true
		}
	}
	unsent := g.createDispatch != nil && g.createDispatch.cancel()
	if g.terminal || unsent {
		s.finishDCSRetirement(g, g.dcsTerminalItems)
		// A completed response or one fenced before dispatch has no further
		// provider evidence to await. The writer retires independently.
		s.finishGeneration()
	} else {
		g.retired = true
		s.cancelRetiredGeneration(g)
	}
}

func (s *voiceService) revoke(p *voiceAttachment, ending bool) error {
	if ending {
		s.settleInputReply("not_ready", "operation_ended")
		s.dropInterruption(p, "operation_ended")
	} else {
		s.retireInput(p, true)
		s.dropInterruption(p, "media_not_ready")
	}
	if s.current != p {
		return net.ErrClosed
	}
	if !ending {
		s.prepareDCSOutputRetirement(p)
	}
	return s.revokeDelivery(p)
}

func (s *voiceService) revokeDelivery(p *voiceAttachment) error {
	old := p.epoch
	if g := s.generation; g != nil && g.epoch == old && g.reply != nil {
		reply := *g.reply
		g.reply = nil
		if err := p.reply(reply, "not_ready", "media_not_ready"); err != nil {
			return err
		}
	}
	s.retireEpoch(old)
	p.epoch = &deliveryEpoch{}
	s.fences[old] = p
	return p.enqueue(deliveryItem{fence: old})
}

func (s *voiceService) start(p *voiceAttachment, c command, state conversation) error {
	if s.operation != nil {
		return p.reply(c, "busy", "operation_active")
	}
	p.rejectedHealthRequests = nil
	ctx, cancel := context.WithCancel(s.ctx)
	op := &voiceOperation{state: state, origin: p, start: c, ctx: ctx, cancel: cancel, dcsActions: p.dcsActions}
	s.operation = op
	if s.config.immediate != nil {
		op.provider = s.config.immediate
		s.state = state
		return p.replyAndStatus(c, "ok", "operation_started")
	}
	setupCtx, stopSetup := context.WithTimeout(ctx, s.config.setupTimeout)
	op.setupCtx, op.stopSetup = setupCtx, stopSetup
	var probeDone, contextDone chan struct{}
	if s.config.dcs != nil {
		contextDone = make(chan struct{})
		s.launch(func() {
			s.config.dcs.watchContext(op.ctx, contextDone, func(snapshot *coreContext) bool {
				return s.post(op.ctx, dcsContextUpdate{operation: op, current: snapshot})
			})
		})
		probeDone = make(chan struct{})
		s.launch(func() {
			s.config.dcs.probe(setupCtx)
			close(probeDone)
			ticker := time.NewTicker(2 * time.Second)
			defer ticker.Stop()
			for {
				select {
				case <-op.ctx.Done():
					return
				case <-ticker.C:
					s.config.dcs.probe(op.ctx)
					if !s.post(op.ctx, dcsHealthUpdate{operation: op}) {
						return
					}
				}
			}
		})
	}
	s.launch(func() {
		provider, err := s.config.setup(setupCtx, state.prompts)
		if err == nil && probeDone != nil {
			select {
			case <-probeDone:
			case <-setupCtx.Done():
			}
			select {
			case <-contextDone:
			case <-setupCtx.Done():
			}
		}
		if !s.post(s.ctx, setupResult{op, provider, err}) && provider != nil {
			provider.close()
		}
	})
	return nil
}

func (s *voiceService) setupFinished(e setupResult) {
	if s.operation != e.operation {
		if e.provider != nil {
			s.launch(e.provider.close)
		}
		return
	}
	op := e.operation
	if e.err != nil || e.provider == nil || setupExpiredAt(op.setupCtx, time.Now()) {
		op.provider = e.provider
		s.setupFailed(op)
		return
	}
	op.stopSetup()
	op.setupCtx, op.stopSetup = nil, nil
	op.provider = e.provider
	s.state = op.state
	op.writes = make(chan providerAction, providerQueueSize)
	s.launch(func() { s.writeProvider(op, e.provider) })
	s.launch(func() {
		err := e.provider.run(op.ctx, s.forwarder(op))
		if err != nil && op.ctx.Err() == nil {
			s.post(op.ctx, providerFailure{operation: op})
		}
	})
	s.setupStatus(op, s.current, "ok", "operation_started")
}

func setupExpiredAt(ctx context.Context, now time.Time) bool {
	deadline, bounded := ctx.Deadline()
	return ctx.Err() != nil || (bounded && !now.Before(deadline))
}

func (s *voiceService) setupFailed(op *voiceOperation) {
	p := s.current
	s.end()
	s.setupStatus(op, p, "not_ready", "provider_unavailable")
}

func (s *voiceService) setupStatus(op *voiceOperation, p *voiceAttachment, result, reason string) {
	if p == nil || !p.hello {
		return
	}
	var err error
	if p == op.origin {
		err = p.replyAndStatus(op.start, result, reason)
	} else {
		err = p.status(reason)
	}
	if err != nil {
		s.detach(p)
	}
}

func (s *voiceService) forwarder(op *voiceOperation) func(providerFact) bool {
	return func(f providerFact) bool {
		if before := s.config.beforeProviderFact; before != nil {
			before(op.ctx, f)
		}
		return s.post(op.ctx, providerUpdate{op, f})
	}
}

func (s *voiceService) end() {
	s.finishGeneration()
	s.finishInput()
	s.retirePilot()
	if p := s.current; p != nil {
		p.rejectedHealthRequests = nil
		p.retireAfterBusy = nil
		p.delivery = nil
	}
	op := s.operation
	s.operation = nil
	s.state = conversation{}
	if op == nil {
		return
	}
	if c := op.interrupt.current; c != nil && c.stopTimer != nil {
		c.stopTimer()
	}
	if op.stopSetup != nil {
		op.stopSetup()
	}
	op.cancel()
	if op.provider != nil {
		s.launch(op.provider.close)
	}
}

func (s *voiceService) submit(p *voiceAttachment, c command, pcm []byte) error {
	op := s.operation
	if op == nil || op.provider == nil {
		return p.reply(c, "not_ready", "provider_unavailable")
	}
	if s.state.lastOutput == maxID {
		s.retireInput(p, false)
		return p.replyAndStatus(c, "capacity", "output_capacity")
	}
	if op.writes != nil {
		s.input.reply = &c
		s.queueTransition(providerCommit)
		return nil
	}
	s.nextToken++
	g := s.reserveGeneration(s.nextToken, p)
	g.reply = &c
	s.launch(func() {
		if err := s.config.immediate.create(op.ctx, g.token, pcm, s.forwarder(op)); err != nil && op.ctx.Err() == nil {
			s.post(op.ctx, providerFailure{op, g.token})
		}
	})
	return nil
}

func (s *voiceService) deadline(duration time.Duration) (<-chan time.Time, func()) {
	if s.config.deadline != nil {
		return s.config.deadline()
	}
	t := time.NewTimer(duration)
	return t.C, func() { t.Stop() }
}

func (s *voiceService) reserveGeneration(token uint64, p *voiceAttachment) *generation {
	done, stop := s.deadline(generationTimeout)
	g := &generation{token: token, origin: p, epoch: p.epoch, deadline: done, stop: stop}
	if s.config.immediate == nil && !s.config.respondsOnCommit {
		g.createDispatch = &providerDispatch{}
	}
	s.generation = g
	return g
}

func (s *voiceService) admitInput(p *voiceAttachment, c command) {
	s.retirePilot()
	s.nextToken++
	routing, _ := c.data["context"].(map[string]any)
	s.input = &inputLease{token: s.nextToken, utterance: c.num("utterance_id"), origin: p, epoch: p.epoch, routing: routing}
}

func (s *voiceService) stageInput(pcm []byte) {
	in := s.input
	writes := s.operation.writes
	// Reserve room for settlement even when capture saturates the writer.
	if len(writes) >= cap(writes)-2 {
		s.abortCapture(in)
		s.discardStaging(in)
		return
	}
	in.queuedAppends++
	id := providerActionID{kind: providerAppend, turn: in.token, appendIndex: in.queuedAppends}
	writes <- providerAction{providerActionID: id, pcm: pcm, dispatch: &providerDispatch{}}
}

func (s *voiceService) queueTransition(kind providerActionKind) {
	in := s.input
	if in.stop != nil {
		in.stop()
	}
	in.transition = kind
	in.transitionDispatch = &providerDispatch{}
	now := s.config.inputNow
	if now == nil {
		now = time.Now
	}
	in.cutoff = inputCutoff{at: now().Add(inputTimeout), now: now}
	in.deadline, in.stop = s.deadline(time.Until(in.cutoff.at))
	id := providerActionID{kind: kind, turn: in.token}
	var dcs *dcsTurn
	if kind == providerCommit && s.config.dcs != nil {
		ctx, cancel := context.WithCancel(s.operation.ctx)
		dcs = &dcsTurn{route: s.config.dcs, ctx: ctx, cancelCtx: cancel, routing: in.routing, prompts: s.state.prompts, actions: s.operation.dcsActions && in.origin.dcsActions}
		if current := s.operation.dcsCurrent; current != nil && current.usable() {
			dcs.baseline.Store(current)
		}
		in.dcs = dcs
	}
	s.operation.writes <- providerAction{providerActionID: id, dispatch: in.transitionDispatch, cutoff: in.cutoff, dcs: dcs}
}

func (s *voiceService) finishInput() {
	if in := s.input; in != nil {
		if in.dcs != nil {
			in.dcs.retire()
		}
		if in.appendDispatch != nil {
			in.appendDispatch.cancel()
		}
		if in.transitionDispatch != nil {
			in.transitionDispatch.cancel()
		}
		if in.stop != nil {
			in.stop()
		}
		s.input = nil
	}
}

func (s *voiceService) discardStaging(in *inputLease) {
	if s.input != in || in.transition == providerClear {
		return
	}
	in.origin.retiredInput = in.utterance
	if in.appendDispatch != nil && in.appendDispatch.cancel() {
		in.startedAppends--
		in.appendDispatch = nil
	}
	if in.startedAppends != 0 {
		s.queueTransition(providerClear)
	} else {
		s.finishDiscard(in)
	}
}

func (s *voiceService) finishDiscard(in *inputLease) {
	s.finishInput()
	p := in.origin
	if in.reportInactive && s.current == p && p.epoch == in.epoch {
		if err := p.status("input_discarded"); err != nil {
			s.detach(p)
		}
	}
}

func (s *voiceService) retireInput(p *voiceAttachment, replying bool) {
	if s.pilot != nil && s.pilot.origin == p {
		s.retirePilot()
	}
	in := s.input
	if in == nil || in.origin != p {
		return
	}
	p.retiredInput = in.utterance
	if replying {
		s.settleInputReply("not_ready", "media_not_ready")
	} else {
		in.reply = nil
	}
	if in.transition != providerCommit || in.transitionDispatch.cancel() {
		s.discardStaging(in)
	}
}

func (s *voiceService) settleInputReply(result, reason string) {
	in := s.input
	if in == nil || in.reply == nil {
		return
	}
	reply := *in.reply
	in.reply = nil
	p := in.origin
	if s.current == p && p.epoch == in.epoch {
		if err := p.reply(reply, result, reason); err != nil {
			s.detach(p)
		}
	}
}

func (s *voiceService) abortCapture(in *inputLease) {
	p := in.origin
	if s.current != p || p.epoch != in.epoch || p.input != in.utterance {
		return
	}
	p.retiredInput = in.utterance
	p.resetInput()
	m := object{"type": "input_aborted", "operation_id": p.id(), "utterance_id": in.utterance, "reason": "provider_input_failed"}
	if p.send(m) != nil || p.status("provider_input_failed") != nil {
		s.detach(p)
	}
}

func (s *voiceService) rejectUnsentCommit(in *inputLease) {
	in.reportInactive = in.reply != nil && s.current == in.origin && in.origin.epoch == in.epoch
	s.settleInputReply("not_ready", "provider_input_failed")
	s.discardStaging(in)
}

func (s *voiceService) expireInput() {
	in := s.input
	if in.transition == providerCommit && in.transitionDispatch.cancel() {
		s.rejectUnsentCommit(in)
		return
	}
	s.lose()
}

func (s *voiceService) writeProvider(op *voiceOperation, stream streamingProvider) {
	for {
		select {
		case <-op.ctx.Done():
			return
		case action := <-op.writes:
			id := action.providerActionID
			permit := make(chan bool, 1)
			if !s.post(op.ctx, providerWriteBegin{op, action, permit}) {
				return
			}
			select {
			case <-op.ctx.Done():
				return
			case allowed := <-permit:
				if !allowed {
					if action.isInterruption() {
						s.post(op.ctx, interruptionWriteResult{op: op, action: action})
					}
					continue
				}
			}
			if before := s.config.beforeProviderWrite; before != nil && !before(op.ctx, id) {
				action.dispatch.cancel()
				if action.isInterruption() {
					s.post(op.ctx, interruptionWriteResult{op: op, action: action, err: context.Canceled})
				} else {
					s.post(op.ctx, providerWriteFailure{op, id, true})
				}
				continue
			}
			err := stream.writeAction(op.ctx, action)
			var withdrawal dcsWriterContextChange
			if errors.As(err, &withdrawal) {
				s.post(op.ctx, dcsWriterWithdrawal{operation: op, turn: id.turn, current: withdrawal.current})
				continue
			}
			if action.isInterruption() {
				result := interruptionWriteResult{op: op, action: action, err: err}
				if observe := s.config.beforeInterruptionResult; observe != nil {
					observe(s.ctx, result)
				}
				if !s.post(s.ctx, result) {
					return
				}
			} else if err != nil && op.ctx.Err() == nil {
				s.post(op.ctx, providerWriteFailure{op, id, !action.dispatch.started()})
			}
		}
	}
}

func (s *voiceService) beginProviderWrite(action providerAction) bool {
	id := action.providerActionID
	if action.isInterruption() {
		return s.beginInterruptionWrite(action)
	}
	if id.kind == providerCreate {
		g := s.generation
		if g == nil || g.token != id.turn {
			return false
		}
		if s.current != g.origin || g.origin.epoch != g.epoch || !g.origin.ready {
			s.finishGeneration()
			return false
		}
		return true
	}
	in := s.input
	if in == nil || in.token != id.turn {
		return false
	}
	if id.kind == providerAppend {
		if in.transition == providerClear {
			return false
		}
		in.startedAppends = id.appendIndex
		in.appendDispatch = action.dispatch
		return true
	}
	return in.transition == id.kind && in.transitionDispatch == action.dispatch
}

func (s *voiceService) providerWriteFailed(e providerWriteFailure) {
	if !e.unsent {
		if e.id.kind == providerCreate {
			if g := s.generation; g != nil && g.token == e.id.turn {
				s.lose()
			}
		} else {
			s.providerInputError(e.id)
		}
		return
	}
	in := s.input
	if in == nil || in.token != e.id.turn {
		if g := s.generation; e.id.kind == providerCreate && g != nil && g.token == e.id.turn {
			if s.current != g.origin || g.origin.epoch != g.epoch {
				s.finishGeneration()
			} else {
				s.lose()
			}
		}
		return
	}
	switch {
	case e.id.kind == providerAppend && in.transition == 0:
		s.abortCapture(in)
		s.discardStaging(in)
	case e.id.kind == providerAppend && in.transition == providerCommit && in.transitionDispatch.cancel(),
		e.id.kind == providerCommit && in.transition == providerCommit && in.transitionDispatch.cancel():
		s.rejectUnsentCommit(in)
	case e.id.kind == providerClear && in.transition == providerClear:
		s.lose()
	}
}

func (s *voiceService) providerInputError(id providerActionID) {
	in := s.input
	if in == nil || id.turn != in.token {
		return
	}
	if id.kind == providerAppend {
		if id.appendIndex <= in.startedAppends {
			s.lose()
		}
	} else if in.transition == id.kind && in.transitionDispatch.started() {
		s.lose()
	}
}

func (s *voiceService) acknowledgeInput(f providerFact) {
	in := s.input
	if in == nil || !in.transitionDispatch.started() || f.action.turn != in.token || f.action.kind != in.transition {
		return
	}
	if (f.kind == factCleared && in.transition != providerClear) || (f.kind == factCommitted && in.transition != providerCommit) {
		return
	}
	// An already-reached deadline wins even if select delivered the ACK first.
	if in.cutoff.expired() {
		s.expireInput()
		return
	}
	select {
	case <-in.deadline:
		s.expireInput()
		return
	default:
	}
	if f.kind == factCleared {
		s.finishDiscard(in)
		return
	}
	dcs := in.dcs
	in.dcs = nil
	s.finishInput()
	p := in.origin
	var g *generation
	if s.config.respondsOnCommit {
		// This commit can generate a reply even if the client has detached.
		// Retain the original delivery epoch so the reply can be cancelled.
		g = s.reserveGeneration(in.token, p)
		g.epoch = in.epoch
	}
	if s.current != p || p.epoch != in.epoch || !p.ready || in.reply == nil || dcs != nil && dcs.ctx.Err() != nil {
		if g != nil {
			g.retired = true
		}
		if dcs != nil {
			dcs.retire()
			s.rememberRetiredDCSItem(f.item)
		}
		return
	}
	if err := p.reply(*in.reply, "ok", "output_active"); err != nil {
		if dcs != nil {
			dcs.retire()
			s.rememberRetiredDCSItem(f.item)
		}
		s.detach(p)
		return
	}
	if g == nil {
		g = s.reserveGeneration(in.token, p)
	}
	g.dcs = dcs
	if dcs != nil {
		g.dcsInputItem = f.item
	}
	s.pilot = &pilotTurn{origin: p, epoch: in.epoch, delivery: &deliveryEpoch{}, item: f.item}
	if text, ok := in.provisional[f.item]; ok {
		s.receivePilotFinal(providerFact{item: f.item, text: text})
	}
	if s.generation == g && g.createDispatch != nil {
		s.operation.writes <- providerAction{providerActionID: providerActionID{kind: providerCreate, turn: in.token}, dispatch: g.createDispatch, dcs: g.dcs}
	}
}

func (s *voiceService) rememberRetiredDCSItem(item string) {
	if item != "" && s.operation != nil {
		if provider, ok := s.operation.provider.(interface{ rememberDCSHistory(string) }); ok {
			provider.rememberDCSHistory(item)
		}
	}
}

func (g *generation) outputHistory(op *voiceOperation, items []string) *dcsOutputHistory {
	owner := dcsOutputOwner{operation: op, peer: g.origin, epoch: g.epoch}
	actionSent := g.dcs.dispatch.started()
	if !actionSent && g.dcsActionItem != "" && g.dcs.resultDispatch.started() {
		// A rejected action may have a written provider result without any
		// Core send. Retire that pair if the follow-up is abandoned.
		items = slices.Concat(items, []string{g.dcsActionItem, dcsResultItemID(g.token)})
	}
	return &dcsOutputHistory{owner: owner, pilotItem: g.dcsInputItem, items: items, part: g.part,
		observation: g.dcs.observed.Load(), actionSent: actionSent}
}

func (s *voiceService) finishDCSRetirement(g *generation, items []string) {
	if r := g.dcsRetirement; r != nil {
		r.history = g.outputHistory(s.operation, items)
		s.correctRetiredDCSHistory(r)
	}
}

func (s *voiceService) settleDCSWriterFence(peer *voiceAttachment, epoch *deliveryEpoch) {
	if r := epoch.dcsRetirement; r != nil && r.owner.peer == peer && r.owner.epoch == epoch {
		epoch.dcsRetirement = nil
		r.fenced = true
		s.correctRetiredDCSHistory(r)
	}
}

func (s *voiceService) prepareDCSExplicitCorrection(c *outputCorrection) {
	if s.config.dcs == nil || c.epoch.dcsRetirement != nil {
		return
	}
	history := c.delivery.dcsHistory
	owner := dcsOutputOwner{operation: s.operation, peer: c.origin, epoch: c.epoch}
	g := s.generation
	ownedGeneration := g != nil && g.dcs != nil && g.origin == c.origin && g.epoch == c.epoch &&
		g.token == c.delivery.token && g.response == c.delivery.response && g.part == c.delivery.part
	if !ownedGeneration && (history == nil || history.owner != owner || history.part != c.delivery.part) {
		return
	}
	r := &dcsOutputRetirement{owner: owner, delivery: c.delivery, history: history, correction: c}
	if ownedGeneration {
		g.dcsRetirement = r
	}
	c.dcsRetirement = r
	c.epoch.dcsRetirement = r
	s.fences[c.epoch] = c.origin
}

func (s *voiceService) correctRetiredDCSCorrection(r *dcsOutputRetirement) {
	history, correction := r.history, r.correction
	if !r.extrasHandled {
		if !r.delivery.complete.Load() {
			for _, item := range history.items {
				if item != history.part.item {
					s.rememberRetiredDCSItem(item)
				}
			}
		}
		r.extrasHandled = true
	}
	// Wire completion can precede playback drain. A published answer can
	// still have an explicit, unclaimed audio edit after the peer leaves.
	if !r.recoverAudio || history.part != correction.delivery.part ||
		!slices.Contains(history.items, history.part.item) {
		return
	}
	r.recoverAudio = false
	report := correction.report
	r.delivery.frames.Lock()
	report.samples = min(report.samples, r.delivery.sent)
	r.delivery.frames.Unlock()
	s.rememberDCSStopEdit(history.part, report)
}

func (s *voiceService) rememberDCSStopEdit(part assistantPart, report stopReport) {
	edit, supported := report.historyEdit(part, s.config.truncateAnyPart)
	if !supported {
		return
	}
	if provider, ok := s.operation.provider.(interface{ rememberDCSHistoryEdit(historyEdit) }); ok {
		provider.rememberDCSHistoryEdit(edit)
	}
}

func (s *voiceService) correctRetiredDCSHistory(r *dcsOutputRetirement) {
	// The terminal identifies the items. The writer fence settles which
	// frames and whether the normal completion actually reached the peer.
	if !r.fenced || r.history == nil || r.history.owner != r.owner || s.operation != r.owner.operation {
		return
	}
	history := r.history
	played := 0
	if r.delivery != nil {
		if r.correction != nil {
			s.correctRetiredDCSCorrection(r)
			return
		}
		if r.delivery.complete.Load() {
			return
		}
		r.delivery.frames.Lock()
		played = min(r.reported, r.delivery.sent)
		r.delivery.frames.Unlock()
	}
	r.history = nil
	if played == 0 && !history.actionSent {
		s.rememberRetiredDCSItem(history.pilotItem)
	}
	for _, item := range history.items {
		if item == history.part.item && played > 0 {
			s.rememberDCSStopEdit(history.part, stopReport{samples: played})
			continue
		}
		s.rememberRetiredDCSItem(item)
	}
}

func (s *voiceService) retirePilot() {
	if s.pilot != nil {
		s.pilot.delivery.revoked.Store(true)
		s.pilot = nil
	}
}

func (s *voiceService) receivePilotFinal(f providerFact) {
	if in := s.input; in != nil {
		if in.transition == providerCommit && in.transitionDispatch.started() && s.current == in.origin && in.origin.epoch == in.epoch && in.origin.ready {
			const maxProvisionalItems = 8
			if in.provisional == nil {
				in.provisional = make(map[string]string)
			}
			if _, exists := in.provisional[f.item]; !exists && len(in.provisional) < maxProvisionalItems {
				in.provisional[f.item] = f.text
			}
		}
		return
	}
	pilot := s.pilot
	if pilot == nil || pilot.item != f.item || pilot.published || s.current != pilot.origin || pilot.origin.epoch != pilot.epoch {
		return
	}
	pilot.published = true
	m := object{"type": "transcript", "operation_id": pilot.origin.id(), "speaker": "pilot", "text": f.text, "final": true}
	if err := pilot.origin.enqueue(deliveryItem{message: m, epoch: pilot.epoch, turn: pilot.delivery}); err != nil {
		s.detach(pilot.origin)
	}
}
func (s *voiceService) finishGeneration() {
	if s.generation != nil {
		if s.generation.dcs != nil {
			s.generation.dcs.retire()
		}
		if s.generation.createDispatch != nil {
			s.generation.createDispatch.cancel()
		}
		if s.generation.cancelWrite != nil {
			s.generation.cancelWrite.cancel()
		}
		s.generation.stop()
		s.generation = nil
	}
}

func (s *voiceService) lose() {
	s.loseWithReason("provider_lost")
}

func (s *voiceService) loseWithReason(reason string) {
	if op := s.operation; op != nil && op.provider == nil {
		p := s.current
		s.end()
		s.setupStatus(op, p, "not_ready", reason)
		return
	}
	if in := s.input; in != nil {
		if in.transition == 0 {
			s.abortCapture(in)
		}
		s.settleInputReply("not_ready", reason)
		s.finishInput()
	}
	p := s.current
	if p != nil {
		s.dropInterruption(p, reason)
		if s.current != p {
			p = nil
		} else if err := s.revokeDelivery(p); err != nil {
			s.detach(p)
			p = nil
		}
	}
	if p != nil && p.output != 0 && p.delivery != nil {
		abort := object{"type": "output_abort", "operation_id": p.id(), "output_id": p.output, "reason": reason}
		if p.enqueue(deliveryItem{message: abort, abort: p.delivery}) != nil {
			s.detach(p)
			p = nil
		}
	}
	s.end()
	if p != nil {
		p.resetMedia()
		if p.hello && p.status(reason) != nil {
			s.detach(p)
		}
	}
}

func (s *voiceService) onProvider(f providerFact) {
	switch f.kind {
	case factCommitted, factCleared:
		s.acknowledgeInput(f)
		return
	case factInputError:
		s.providerInputError(f.action)
		return
	case factPilotFinal:
		s.receivePilotFinal(f)
		return
	case factAssistantItem:
		s.verifyAssistantItem(f)
		return
	case factHistoryEdited, factHistoryRejected:
		s.historyReceipt(f)
		return
	}
	g := s.generation
	if g == nil || g.token != f.token {
		return
	}
	if g.dcsRetirement != nil && g.retired && g.response != "" && g.response == f.response && f.terminalIDs != nil {
		part := f.part
		if c := g.dcsRetirement.correction; c != nil {
			// The explicit stop owns the audible part. Validated terminal
			// IDs can include unfinished calls with no decodable media.
			if part.item != "" && part != c.delivery.part {
				s.lose()
				return
			}
			if slices.Contains(f.terminalIDs, c.delivery.part.item) {
				part = c.delivery.part
			}
		}
		s.finishDCSRetirement(g, f.terminalIDs)
		s.completeRetiredHistory(g, part)
		s.finishGeneration()
		return
	}
	if f.kind == factInvalid {
		s.lose()
		return
	}
	if f.kind == factScopedMediaInvalid {
		if !g.retired && g.response != "" && g.response == f.response {
			s.lose()
		}
		return
	}
	if f.kind == factCreated {
		if g.response == "" {
			g.response = f.response
			s.cancelRetiredGeneration(g)
		}
		return
	}
	if g.response == "" || g.response != f.response {
		return
	}
	p := s.current
	if g.retired || p != g.origin || p.epoch != g.epoch {
		if f.kind == factTerminal || f.kind == factDCSTool {
			if g.part.item != "" && g.part != f.part && (!f.cancelled || f.part.item != "") {
				s.lose()
			} else {
				s.finishDCSRetirement(g, f.terminalIDs)
				if g.dcsUnanswered {
					s.rememberRetiredDCSItem(f.part.item)
				}
				s.completeRetiredHistory(g, f.part)
				s.finishGeneration()
			}
		}
		return
	}
	switch f.kind {
	case factDCSObservationWithdrawn:
		s.withdrawDCSOutput(p)
	case factDCSTool:
		if g.dcs == nil || g.dcsToolUsed || g.part.item != "" || f.tool == nil {
			s.lose()
			return
		}
		g.dcsToolUsed = true
		if !f.tool.readOnly() {
			g.dcsActionItem = f.tool.ItemID
		}
		g.response = ""
		g.createDispatch = &providerDispatch{}
		op := s.operation
		reserved := f.tool.Name == "execute_comm" || f.tool.Name == "execute_checklist" || f.tool.Name == "execute_jester"
		s.expireOutcomes(time.Now())
		if reserved && s.pendingOutcomes+len(s.outcomes) >= maxDCSOutcomes {
			s.operation.writes <- providerAction{
				providerActionID: providerActionID{kind: providerCreate, turn: g.token},
				dispatch:         g.createDispatch, dcs: g.dcs, tool: f.tool, toolResult: dcsOutcome("rejected", "outcomes_capacity"),
			}
			return
		}
		if reserved {
			s.pendingOutcomes++
		}
		s.launch(func() {
			result := g.dcs.handle(s.ctx, *f.tool)
			s.post(s.ctx, dcsToolResult{operation: op, generation: g, call: f.tool, result: result, reserved: reserved})
		})
	case factPCM:
		if g.terminal || g.donePart.item != "" || (g.part.item != "" && g.part != f.part) || len(f.pcm)/2 > maxID-p.outputSamples {
			s.lose()
			return
		}
		g.part = f.part
		if err := s.outputPCM(p, g, f.pcm); err != nil {
			s.detach(p)
		}
	case factPartDone:
		if g.part.item == "" || g.part != f.part {
			return
		}
		g.donePart = f.part
	case factTerminal:
		if g.terminal {
			return
		}
		if f.cancelled || g.part != f.part {
			s.lose()
			return
		}
		if f.part.item == "" {
			s.finishGeneration()
			if p.status("response_completed") != nil {
				s.detach(p)
			}
			return
		}
		if p.delivery != nil {
			p.delivery.itemVerified = true
		}
		g.terminal, g.terminalPart = true, f.part
		g.dcsTerminalItems = f.terminalIDs
		g.finalTranscript = f.text
	}
	if s.current == p && g.terminal && g.donePart == g.terminalPart {
		if g.dcs != nil && p.delivery != nil {
			p.delivery.dcsHistory = g.outputHistory(s.operation, g.dcsTerminalItems)
		}
		completion := deliveryItem{
			epoch: g.epoch, completed: p.delivery,
			message: object{"type": "output_done", "operation_id": p.id(), "output_id": p.output, "final_samples": p.outputSamples},
		}
		if d := p.delivery; g.finalTranscript != "" && p.ready && p.output != 0 &&
			d != nil && d.token == g.token && d.response == g.response && d.part == g.terminalPart {
			completion.transcript = object{"type": "transcript", "operation_id": p.id(),
				"speaker": "rio", "text": g.finalTranscript, "final": true}
		}
		if err := p.enqueue(completion); err != nil {
			s.detach(p)
		} else if observe := s.config.observeOutputCompletion; observe != nil {
			observe(p.delivery)
		}
		s.finishGeneration()
	}
}

func (s *voiceService) prepareDCSOutputRetirement(p *voiceAttachment) {
	if s.operation == nil || p.epoch.dcsRetirement != nil {
		return
	}
	owner := dcsOutputOwner{operation: s.operation, peer: p, epoch: p.epoch}
	g, delivery := s.generation, p.delivery
	var retirement *dcsOutputRetirement
	if g != nil && g.dcs != nil && g.origin == p && g.epoch == p.epoch && g.dcsRetirement == nil {
		retirement = &dcsOutputRetirement{owner: owner, fenced: true}
		g.dcsRetirement = retirement
		if delivery != nil && delivery.token == g.token {
			retirement.delivery, retirement.reported, retirement.fenced = delivery, p.played, false
		}
	} else if p.output != 0 && delivery != nil && delivery.dcsHistory != nil && delivery.dcsHistory.owner == owner {
		retirement = &dcsOutputRetirement{
			owner: owner, delivery: delivery, history: delivery.dcsHistory, reported: p.played,
		}
	}
	if retirement != nil && !retirement.fenced {
		p.epoch.dcsRetirement = retirement
		// Enqueuing an abort or fence can fail on a full queue. The same
		// registered epoch is then settled by the attachment writer exit.
		s.fences[p.epoch] = p
	}
}

func (s *voiceService) withdrawDCSOutput(p *voiceAttachment) {
	if s.config.afterDCSRetirement != nil {
		defer s.config.afterDCSRetirement()
	}
	s.prepareDCSOutputRetirement(p)
	p.epoch.revoked.Store(true)
	if p.output != 0 && p.delivery != nil {
		abort := object{"type": "output_abort", "operation_id": p.id(), "output_id": p.output, "reason": "context_changed"}
		if p.enqueue(deliveryItem{message: abort, abort: p.delivery}) != nil {
			s.detach(p)
			return
		}
		// The allocated output is retired even if its first write has not yet
		// recorded publication. An in-flight frame can still reach playback.
		s.operation.interrupt.rememberRetiredPlayback(p.output)
		p.output, p.outputSamples, p.played, p.delivery = 0, 0, 0, nil
	}
	if s.revokeDelivery(p) != nil || p.status("context_changed") != nil {
		s.detach(p)
	}
}

func (s *voiceService) outputPCM(p *voiceAttachment, g *generation, pcm []byte) error {
	if g.reply != nil {
		if err := p.reply(*g.reply, "ok", "output_active"); err != nil {
			return err
		}
		g.reply = nil
	}
	if p.output == 0 {
		if s.state.lastOutput == maxID {
			return errWire
		}
		s.state.lastOutput++
		p.output = s.state.lastOutput
		_, verified := g.assistantItems[g.part.item]
		p.delivery = &deliveryState{token: g.token, response: g.response, part: g.part, itemVerified: verified}
		if err := p.status("output_active"); err != nil {
			return err
		}
	}
	audio := &deliveryPCM{operation: p.id(), output: p.output, offset: p.outputSamples, pcm: pcm, state: p.delivery}
	if err := p.enqueue(deliveryItem{epoch: g.epoch, pcm: audio}); err != nil {
		return err
	}
	p.outputSamples += len(pcm) / 2
	return nil
}

// Keep the deadline on the whole frame, including its terminating LF.
func writeMessage(conn net.Conn, message object, timeout time.Duration) error {
	if err := conn.SetWriteDeadline(time.Now().Add(timeout)); err != nil {
		return err
	}
	return encode(conn, message)
}
