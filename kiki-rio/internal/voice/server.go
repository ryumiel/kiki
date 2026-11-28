package voice

import (
	"bufio"
	"context"
	"encoding/base64"
	"errors"
	"io"
	"log"
	"net"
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
)

type serviceConfig struct {
	immediate voiceProvider
	setup     func(context.Context, object) (voiceProvider, error)
	deadline  func() (<-chan time.Time, func())
}

// Serve keeps the deterministic entry point and uses the same attachment and
// operation owners as an internally configured streaming provider.
func Serve(ctx context.Context, ln net.Listener, respond Responder) error {
	return serveVoice(ctx, ln, serviceConfig{immediate: &responderProvider{respond: respond, slot: make(chan struct{}, 1)}})
}

type deliveryEpoch struct {
	revoked atomic.Bool
}

type deliveryItem struct {
	message   object
	epoch     *deliveryEpoch
	pcm       *deliveryPCM
	completed *deliveryState
	abort     *deliveryState
	fence     *deliveryEpoch
}

type deliveryState struct {
	published, complete atomic.Bool
	drainPending        bool // serialized service owner only
}
type deliveryPCM struct {
	operation      any
	output, offset int
	pcm            []byte
	state          *deliveryState
}

type voiceAttachment struct {
	*attachment
	conn     net.Conn
	out      chan deliveryItem
	epoch    *deliveryEpoch
	delivery *deliveryState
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
type writerFence struct{ epoch *deliveryEpoch }
type writerFinal struct {
	peer  *voiceAttachment
	state *deliveryState
}
type setupResult struct {
	operation *voiceOperation
	provider  voiceProvider
	err       error
}
type providerUpdate struct {
	operation *voiceOperation
	fact      providerFact
}
type providerFailure struct {
	operation *voiceOperation
	token     uint64
}

type voiceOperation struct {
	state    conversation
	origin   *voiceAttachment
	start    command
	ctx      context.Context
	cancel   context.CancelFunc
	provider voiceProvider
}

type generation struct {
	reply                        *command
	token                        uint64
	origin                       *voiceAttachment
	epoch                        *deliveryEpoch
	response                     string
	part, donePart, terminalPart assistantPart
	terminal                     bool

	deadline <-chan time.Time
	stop     func()
}

type voiceService struct {
	workers    sync.WaitGroup
	ctx        context.Context
	config     serviceConfig
	events     chan any
	state      conversation
	current    *voiceAttachment
	operation  *voiceOperation
	generation *generation
	nextToken  uint64
	// Only actual writer completion removes a retired peer or epoch.
	retiring map[*voiceAttachment]struct{}
	fences   map[*deliveryEpoch]*voiceAttachment
}

func serveVoice(ctx context.Context, ln net.Listener, cfg serviceConfig) error {
	ctx, cancel := context.WithCancel(ctx)
	s := &voiceService{ctx: ctx, config: cfg, events: make(chan any), retiring: make(map[*voiceAttachment]struct{}), fences: make(map[*deliveryEpoch]*voiceAttachment)}
	defer func() {
		cancel()
		ln.Close()
		s.end()
		if s.current != nil {
			s.detach(s.current)
		}
		s.workers.Wait()
	}()
	s.launch(func() {
		for {
			conn, err := ln.Accept()
			if err != nil {
				s.post(ctx, listenerEnd{err})
				return
			}
			if !s.post(ctx, acceptedPeer{conn}) {
				conn.Close()
				return
			}
		}
	})
	for {
		var expired <-chan time.Time
		if s.generation != nil {
			expired = s.generation.deadline
		}
		select {
		case <-ctx.Done():
			return nil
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
				if s.current == e.peer && e.peer.handle(e.cmd) != nil {
					s.detach(e.peer)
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
						delete(s.fences, epoch)
					}
				}
			case writerFence:
				delete(s.fences, e.epoch)
			case writerFinal:
				if p := s.current; p == e.peer && p.delivery == e.state && p.output != 0 && e.state.drainPending {
					if p.completePlayback() != nil {
						s.detach(p)
					}
				}
			case setupResult:
				s.setupFinished(e)
			case providerUpdate:
				if s.operation == e.operation {
					s.onProvider(e.fact)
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

func (s *voiceService) attach(conn net.Conn) {
	if s.current != nil || len(s.retiring) >= maxRetiringWriters {
		conn.Close()
		return
	}
	p := &voiceAttachment{conn: conn, out: make(chan deliveryItem, deliveryQueueSize), epoch: &deliveryEpoch{}}
	p.attachment = &attachment{
		session:    &s.state,
		send:       func(m object) error { return p.enqueue(deliveryItem{message: m}) },
		start:      func(c command, state conversation) error { return s.start(p, c, state) },
		end:        s.end,
		statusHeld: func() bool { return s.operation != nil && s.operation.provider == nil },
		busy:       func() bool { return s.generation != nil || len(s.retiring) > 0 || len(s.fences) > 0 },
		completing: func() bool { return s.generation != nil },
		deferDrain: func() bool {
			if p.delivery == nil || p.delivery.complete.Load() {
				return false
			}
			p.delivery.drainPending = true
			return true
		},
		revoke: func() error { return s.revoke(p) },
		submit: func(c command, pcm []byte) error { return s.submit(p, c, pcm) },
	}
	s.current = p
	s.launch(func() {
		err := readVoiceCommands(conn, func(c command) bool { return s.post(s.ctx, readCommand{p, c}) })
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
		if item.abort != nil && (!item.abort.published.Load() || item.abort.complete.Load()) {
			continue
		}
		if item.pcm != nil {
			if err := writeAudio(p.conn, item.epoch, item.pcm); err != nil {
				return err
			}
		} else if err := writeMessage(p.conn, item.message, voiceWriteTimeout); err != nil {
			return err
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

func (s *voiceService) detach(p *voiceAttachment) {
	if s.current != p {
		return
	}
	s.current = nil
	s.retireEpoch(p.epoch)
	s.retiring[p] = struct{}{}
	close(p.out)
	p.conn.Close()
}

func writeAudio(conn net.Conn, epoch *deliveryEpoch, audio *deliveryPCM) error {
	for offset := 0; offset < len(audio.pcm); offset += maxFrame * 2 {
		if epoch.revoked.Load() {
			return nil
		}
		frame := audio.pcm[offset:min(offset+maxFrame*2, len(audio.pcm))]
		m := object{"type": "output_audio", "operation_id": audio.operation, "output_id": audio.output, "start_sample": audio.offset + offset/2, "pcm_base64": base64.StdEncoding.EncodeToString(frame)}
		if err := writeMessage(conn, m, voiceWriteTimeout); err != nil {
			return err
		}
		audio.state.published.Store(true)
	}
	return nil
}

func (s *voiceService) retireEpoch(epoch *deliveryEpoch) {
	epoch.revoked.Store(true)
	if g := s.generation; g != nil && g.epoch == epoch && g.terminal {
		// Exact provider completion can settle privately once no client
		// needs the matching audio-part completion.
		s.finishGeneration()
	}
}

func (s *voiceService) revoke(p *voiceAttachment) error {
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
	ctx, cancel := context.WithCancel(s.ctx)
	op := &voiceOperation{state: state, origin: p, start: c, ctx: ctx, cancel: cancel}
	s.operation = op
	if s.config.immediate != nil {
		op.provider = s.config.immediate
		s.state = state
		return p.replyAndStatus(c, "ok", "operation_started")
	}
	s.launch(func() {
		provider, err := s.config.setup(ctx, state.prompts)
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
	p := s.current
	if e.err != nil || e.provider == nil {
		e.operation.provider = e.provider
		s.end()
		s.setupStatus(e.operation, p, "not_ready", "provider_unavailable")
		return
	}
	op := e.operation
	op.provider = e.provider
	s.state = op.state
	s.launch(func() {
		err := e.provider.run(op.ctx, s.forwarder(op))
		if err != nil && op.ctx.Err() == nil {
			s.post(op.ctx, providerFailure{operation: op})
		}
	})
	s.setupStatus(op, p, "ok", "operation_started")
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
	return func(f providerFact) bool { return s.post(op.ctx, providerUpdate{op, f}) }
}

func (s *voiceService) end() {
	s.finishGeneration()
	op := s.operation
	s.operation = nil
	s.state = conversation{}
	if op == nil {
		return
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
		return p.replyAndStatus(c, "capacity", "output_capacity")
	}
	s.nextToken++
	deadline := s.config.deadline
	if deadline == nil {
		deadline = func() (<-chan time.Time, func()) {
			t := time.NewTimer(generationTimeout)
			return t.C, func() { t.Stop() }
		}
	}
	done, stop := deadline()
	g := &generation{token: s.nextToken, origin: p, epoch: p.epoch, deadline: done, stop: stop}
	s.generation = g
	s.launch(func() {
		if err := op.provider.create(op.ctx, g.token, pcm, s.forwarder(op)); err != nil && op.ctx.Err() == nil {
			s.post(op.ctx, providerFailure{op, g.token})
		}
	})
	if s.config.immediate != nil {
		g.reply = &c
		return nil
	}
	return p.reply(c, "ok", "output_active")
}

func (s *voiceService) finishGeneration() {
	if s.generation != nil {
		s.generation.stop()
		s.generation = nil
	}
}

func (s *voiceService) lose() {
	p := s.current
	if p != nil {
		if err := s.revoke(p); err != nil {
			s.detach(p)
			p = nil
		}
	}
	if p != nil && p.output != 0 && p.delivery != nil {
		abort := object{"type": "output_abort", "operation_id": p.id(), "output_id": p.output, "reason": "provider_lost"}
		if p.enqueue(deliveryItem{message: abort, abort: p.delivery}) != nil {
			s.detach(p)
			p = nil
		}
	}
	s.end()
	if p != nil {
		p.resetMedia()
		if p.hello && p.status("provider_lost") != nil {
			s.detach(p)
		}
	}
}

func (s *voiceService) onProvider(f providerFact) {
	g := s.generation
	if g == nil || g.token != f.token {
		return
	}
	if f.kind == factInvalid {
		s.lose()
		return
	}
	if f.kind == factCreated {
		if g.response == "" {
			g.response = f.response
		}
		return
	}
	if g.response == "" || g.response != f.response {
		return
	}
	p := s.current
	if p != g.origin || p.epoch != g.epoch {
		if f.kind == factTerminal {
			if g.part.item != "" && g.part != f.part {
				s.lose()
			} else {
				s.finishGeneration()
			}
		}
		return
	}
	switch f.kind {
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
		if g.part != f.part {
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
		g.terminal, g.terminalPart = true, f.part
	}
	if s.current == p && g.terminal && g.donePart == g.terminalPart {
		if err := p.enqueue(deliveryItem{epoch: g.epoch, completed: p.delivery, message: object{"type": "output_done", "operation_id": p.id(), "output_id": p.output, "final_samples": p.outputSamples}}); err != nil {
			s.detach(p)
		}
		s.finishGeneration()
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
		p.delivery = &deliveryState{}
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
