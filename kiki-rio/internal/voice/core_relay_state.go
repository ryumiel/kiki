package voice

import (
	"sync/atomic"

	"github.com/ryumiel/kiki/kiki-rio/internal/runloop"
)

const maxCoreRelayID = 9_999_999_999_999_999_999

type coreRelayChange uint8

const (
	coreRelayAccepted coreRelayChange = iota
	coreRelayInvalid
	coreRelayStale
	coreRelayUnavailable
	coreRelayWithdrawRequired
)

type coreRelayPublication struct {
	id       uint64
	instance string
}

type coreRelayCallRef struct {
	provider     string
	conversation string
	publication  uint64
	call         uint64
}

type coreRelayCall struct {
	owner           *runloop.Request
	readOnly        bool
	ref             coreRelayCallRef
	instance        string
	moduleScope     string
	noticeDiscardID string
	state           atomic.Uint32
}

const (
	coreRelayQueued uint32 = iota
	coreRelayWriting
	coreRelayRetired
)

// The writer claims a call before attempting its first write. After this
// point, retirement cannot infer that the operation did not reach Integration.
func (c *coreRelayCall) beginWrite() bool {
	return c.owner.Claim(func() bool { return c.state.CompareAndSwap(coreRelayQueued, coreRelayWriting) })
}

type coreRelaySettlement struct {
	ref     coreRelayCallRef
	unknown bool
}

// One state belongs to one authenticated attachment and its Core provider.
// The caller must verify the grant and local publication before using this
// state. Only the attachment writer's beginWrite competes with the owner loop.
// record writes a terminal outcome synchronously on the owner loop.
type coreRelayState struct {
	provider        string
	record          func(coreRelaySettlement)
	current         coreRelayPublication
	retired         coreRelayPublication
	lastPublication uint64
	lastCall        uint64
	pending         map[uint64]*coreRelayCall
	closed          bool
}

func newCoreRelayState(provider string, record func(coreRelaySettlement)) *coreRelayState {
	return &coreRelayState{provider: provider, record: record, pending: make(map[uint64]*coreRelayCall)}
}

func (s *coreRelayState) publish(instance string, previous uint64) (uint64, coreRelayChange) {
	if s.closed || s.lastPublication == maxCoreRelayID {
		return 0, coreRelayUnavailable
	}
	if instance == "" {
		return 0, coreRelayInvalid
	}
	switch {
	case s.current.id != 0:
		if previous != s.current.id {
			return 0, coreRelayStale
		}
		if instance != s.current.instance {
			return 0, coreRelayWithdrawRequired
		}
		s.current = coreRelayPublication{}
		for _, call := range s.pending {
			if call.ref.publication == previous && call.state.CompareAndSwap(coreRelayQueued, coreRelayRetired) {
				s.finishRetirement(call, false)
			}
		}
	case s.retired.id != 0:
		if previous != s.retired.id || instance == s.retired.instance {
			return 0, coreRelayStale
		}
	default:
		if previous != 0 || s.lastPublication != 0 {
			return 0, coreRelayStale
		}
	}
	if s.closed {
		return 0, coreRelayUnavailable
	}
	s.lastPublication++
	s.current = coreRelayPublication{id: s.lastPublication, instance: instance}
	s.retired = coreRelayPublication{}
	return s.current.id, coreRelayAccepted
}

func (s *coreRelayState) queue(conversation string, publication uint64) *coreRelayCall {
	if s.closed || conversation == "" || publication == 0 || s.current.id != publication ||
		len(s.pending) >= MaxVoiceAttachments || s.lastCall == maxCoreRelayID {
		return nil
	}
	s.lastCall++
	call := &coreRelayCall{
		ref: coreRelayCallRef{
			provider: s.provider, conversation: conversation, publication: publication, call: s.lastCall,
		},
		instance: s.current.instance,
	}
	s.pending[call.ref.call] = call
	return call
}

// The caller records the validated peer result after acceptance. Removing the
// pending call here preserves that result across later publication or loss.
func (s *coreRelayState) acceptResult(ref coreRelayCallRef) bool {
	call := s.pending[ref.call]
	if call == nil || ref != call.ref || !call.state.CompareAndSwap(coreRelayWriting, coreRelayRetired) {
		return false
	}
	delete(s.pending, ref.call)
	return true
}

// The expected publication identifies the instance to retire. Older revisions
// of that instance can still have writing calls on this attachment. A receipt
// is available after every such call has a terminal outcome.
func (s *coreRelayState) withdraw(provider string, publication uint64) coreRelayChange {
	if s.closed || provider != s.provider {
		return coreRelayUnavailable
	}
	if publication == 0 || publication != s.current.id {
		return coreRelayStale
	}
	retiring := s.current
	s.current = coreRelayPublication{}
	for _, call := range s.pending {
		if call.instance == retiring.instance {
			s.retire(call)
		}
	}
	if s.closed {
		return coreRelayUnavailable
	}
	s.retired = retiring
	return coreRelayAccepted
}

func (s *coreRelayState) close() {
	if s.closed {
		return
	}
	s.closed = true
	s.current = coreRelayPublication{}
	s.retired = coreRelayPublication{}
	for _, call := range s.pending {
		s.retire(call)
	}
}

func (s *coreRelayState) retire(call *coreRelayCall) {
	unknown := call.state.Swap(coreRelayRetired) == coreRelayWriting
	s.finishRetirement(call, unknown)
}

func (s *coreRelayState) finishRetirement(call *coreRelayCall, unknown bool) {
	delete(s.pending, call.ref.call)
	s.record(coreRelaySettlement{ref: call.ref, unknown: unknown})
}
