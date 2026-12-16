package voice

import (
	"bytes"
	"context"
	"errors"
	"sync"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/general"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
)

const providerIOTimeout = 5 * time.Second

type assistantPart struct {
	item  string
	index int
}

type providerFact struct {
	memoryCall  bool
	kind        providerFactKind
	token       uint64
	response    string
	part        assistantPart
	pcm         []byte
	action      providerActionID
	item        string
	text        string
	cancelled   bool
	edit        historyEdit
	afterWrite  bool
	tool        *calls.Call
	endCall     string
	program     *savedProgramProposal
	reliableASR bool

	terminalIDs  []string
	historyOwner *memoryScope
	historyDone  chan struct{}
}

type providerFactKind uint8

const (
	factCreated providerFactKind = iota + 1
	factPCM
	factPartDone
	factTerminal
	factInvalid
	factCommitted
	factCleared
	factInputError
	factPilotFinal
	factAssistantItem
	factHistoryEdited
	factHistoryRejected
	factScopedTool
	factObservationWithdrawn
	factScopedMediaInvalid
	factEndConversation
	factDeviceClock
	factRioConversationTool
	factSavedProgram
)

type voiceProvider interface {
	run(context.Context, func(providerFact) bool) error
	close()
}

type providerActionKind uint8

const (
	providerAppend providerActionKind = iota + 1
	providerCommit
	providerClear
	providerCreate
	providerCancel
	providerTruncate
	providerDelete
	providerProbe
	providerProgramReceipt
	providerClearInstructions
)

type providerActionID struct {
	kind        providerActionKind
	turn        uint64
	appendIndex int
}

type providerAction struct {
	general        *general.Snapshot
	memory         *memoryTurn
	memoryEnabled  bool
	saveSequence   uint8
	memorySequence uint8
	providerActionID
	pcm               []byte
	instructions      string
	preference        interaction.Preference
	defineInteraction func(*interaction.TurnContext) interaction.Definition
	dispatch          *providerDispatch
	cutoff            inputCutoff
	baseAuthor        *baseAuthor
	response          string
	edit              historyEdit
	probeDeadline     func(context.Context, time.Time) (context.Context, context.CancelFunc)
	probeUntil        time.Time
	probeNow          func() time.Time
	route             realtimeTurnRoute
	tool              *calls.Call
	toolResult        object
	admitClockResult  func(func() bool) bool
	dcsResultSequence uint8
	clockTool         object
	clockResult       *realtimeToolReply
	rioTools          []object
	timerTools        bool
	rioResult         *realtimeToolReply
	programTool       object
	programClarify    bool
	announcement      bool
	programReceipt    string
}

type historyEdit struct {
	kind  providerActionKind
	part  assistantPart
	endMS int
}

func (a providerAction) isInterruption() bool {
	return a.kind >= providerCancel && a.kind <= providerProbe
}

type inputCutoff struct {
	at  time.Time
	now func() time.Time
}

func (c inputCutoff) expired() bool {
	return !c.at.IsZero() && !c.now().Before(c.at)
}

type providerDispatch struct {
	// Set by the owner before it grants the writer permission. A new turn
	// may inherit provider history without offering any Memory tools.
	origin    *instructionSet
	inherited *memoryScope
	mu        sync.Mutex
	state     uint8
	authorize func() bool
}

const (
	dispatchStarted  = 1
	dispatchCanceled = 2
)

// Starting a write and retiring its eligibility have one arbitration point.
// Beyond that point the command may have reached the provider.
func (d *providerDispatch) start() bool {
	return d.startBefore(inputCutoff{})
}

func (d *providerDispatch) startBefore(cutoff inputCutoff) bool {
	started, _ := d.claimBefore(cutoff)
	return started
}

func (d *providerDispatch) claimBefore(cutoff inputCutoff) (bool, error) {
	return d.claimChecked(cutoff, nil)
}
func (d *providerDispatch) claimChecked(cutoff inputCutoff, valid func() bool) (bool, error) {
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.state != 0 {
		return false, nil
	}
	if cutoff.expired() {
		return false, context.DeadlineExceeded
	}
	if d.authorize != nil && !d.authorize() || valid != nil && !valid() {
		d.state = dispatchCanceled
		return false, context.Canceled
	}
	d.state = dispatchStarted
	return true, nil
}

func (d *providerDispatch) requireAuthorization(authorize func() bool) {
	d.mu.Lock()
	defer d.mu.Unlock()
	d.authorize = authorize
}

func (d *providerDispatch) cancel() bool {
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.state == dispatchStarted {
		return false
	}
	d.state = dispatchCanceled
	return true
}

func (d *providerDispatch) started() bool {
	if d == nil {
		return false
	}
	d.mu.Lock()
	defer d.mu.Unlock()
	return d.state == dispatchStarted
}

// realtimeTurnRoute supplies application decisions to the adapter at the
// original verification, continuation and settlement boundaries.
type realtimeTurnRoute interface {
	turnContext() context.Context
	interactionContext(first, followup, readFollowup bool) *interaction.TurnContext
	contextUpdate(previous uint64) (uint64, string)
	sessionInstructions() (string, bool)
	prepareWrite() error
	resultScope(calls.Call) turnResultScope
	canContinue(result object, sequence uint8) bool
	prepareResult(calls.Call, object) (object, error)
	claimResult() bool
	discardResultHistory(calls.Call) bool
	bindCall(*calls.Call) bool
	allowsFollowupRead(*calls.Call) bool
	hasOwnedRead(calls.Call) bool
	isTurnLocalRead(*calls.Call) bool
	observationCurrent() bool
}

type turnResultScope uint8

const (
	unscopedResult turnResultScope = iota
	scopedActionResult
	scopedReadResult
)

type streamingProvider interface {
	voiceProvider
	writeAction(context.Context, providerAction) error
}

type historyEditRetirer interface {
	retireHistoryEdit(historyEdit, providerActionID)
}

type responderProvider struct {
	respond Responder
	// Older Responder implementations may reuse their returned PCM. Both
	// cancellation and Start can occur while a previous invocation unwinds.
	slot chan struct{}
}

func (*responderProvider) run(ctx context.Context, _ func(providerFact) bool) error {
	<-ctx.Done()
	return ctx.Err()
}

func (p *responderProvider) create(ctx context.Context, token uint64, input []byte, emit func(providerFact) bool) error {
	select {
	case p.slot <- struct{}{}:
	case <-ctx.Done():
		return ctx.Err()
	}
	if ctx.Err() != nil {
		<-p.slot
		return ctx.Err()
	}
	pcm, err := p.respond(ctx, input)
	if err == nil {
		pcm = bytes.Clone(pcm)
	}
	<-p.slot
	if err != nil {
		return errors.New("provider response failed")
	}
	if len(pcm) == 0 || len(pcm)%2 != 0 || len(pcm)/2 > maxID {
		return errors.New("invalid provider PCM")
	}
	if ctx.Err() != nil {
		return ctx.Err()
	}
	part := assistantPart{item: "deterministic"}
	for _, f := range []providerFact{
		{kind: factCreated, token: token, response: "deterministic"},
		{kind: factPCM, token: token, response: "deterministic", part: part, pcm: pcm},
		{kind: factPartDone, token: token, response: "deterministic", part: part},
		{kind: factTerminal, token: token, response: "deterministic", part: part},
	} {
		if !emit(f) {
			return ctx.Err()
		}
	}
	return nil
}

func (*responderProvider) close() {}
