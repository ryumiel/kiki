package voice

import (
	"bufio"
	"bytes"
	"context"
	"encoding/base64"
	"encoding/binary"
	"errors"
	"io"
	"log"
	"net"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"
	"unicode/utf8"

	"github.com/ryumiel/kiki/kiki-rio/internal/externalmemory"
	"github.com/ryumiel/kiki/kiki-rio/internal/voiceruntime"

	"github.com/ryumiel/kiki/kiki-rio/internal/kikiapp"
)

const (
	helloTimeout          = 5 * time.Second
	voiceWriteTimeout     = 5 * time.Second
	generationTimeout     = 30 * time.Second
	deliveryQueueSize     = 64
	maxRetiringWriters    = 8
	MaxVoiceAttachments   = 16
	maxOwnedReadProposals = 8
	providerQueueSize     = 64
	inputTimeout          = 10 * time.Second
)

type serviceConfig struct {
	activityModel             clientActivityModel
	activitySpeech            clientActivitySpeech
	activityFixtureTranscript func([]byte) string
	beforeActivityDispatch    func()
	beforeActivityPCM         func()

	memory                   *externalmemory.Runtime
	noteStoreDir             string
	credentialDiagnostics    bool
	mode                     string
	truncateAnyPart          bool
	respondsOnCommit         bool
	openRole                 func(context.Context) (trainingRoleVoice, error)
	waitRole                 func(context.Context) (func(), error)
	hostedTraining           *hostedTraining
	trainingWriter           trainingWriterFactory
	roleCues                 <-chan roleCue
	roleDrained              func(*deliveryState)
	roleTimer                func(time.Duration) (<-chan time.Time, func())
	roleNow                  func() time.Time
	immediate                *responderProvider
	dcs                      *DCSRoute
	setup                    func(context.Context, object) (streamingProvider, error)
	setupTimeout             time.Duration
	deadline                 func() (<-chan time.Time, func())
	beforeProviderWrite      func(context.Context, providerActionID) bool
	beforeProviderFact       func(context.Context, providerFact)
	inputNow                 func() time.Time
	writerSettled            func(net.Conn)
	afterWriterFinal         func(*deliveryState)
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
	foreground               *frontendLifetime
	coreRelayGrant           func(capabilityEnrollment) (coreRelayGrant, bool)
}

// Lifecycle coordinates managed attachment admission with the host Stop fence.
type Lifecycle struct {
	Admit  func(conn net.Conn, reply func() error) (detach func(), err error)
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
	revoked         epochRevocation
	retiredPlayback *pendingPlaybackPublication // service owner only
	dcsRetirement   *dcsOutputRetirement        // service owner only
	trainingFence   *trainingEpochFence
}

// A saved-program writer claims its call under the same lock that retires
// its origin epoch. Media readers still check the flag without locking.
type epochRevocation struct {
	claimMu sync.Mutex
	value   atomic.Bool
}

func (r *epochRevocation) Load() bool { return r.value.Load() }

func (r *epochRevocation) Store(value bool) {
	r.claimMu.Lock()
	r.value.Store(value)
	r.claimMu.Unlock()
}

type trainingEpochFence struct {
	op   *voiceOperation
	peer *voiceAttachment
	next uint64
}

type deliveryItem struct {
	message         object
	recovery        *sharedRecovery
	capability      *capabilityCall
	coreRelay       *coreRelayDelivery
	coreReceipt     *coreRelayReceipt
	transcript      object
	epoch           *deliveryEpoch
	turn            *deliveryEpoch
	pcm             *deliveryPCM
	completed       *deliveryState
	abort           *deliveryState
	abortAfterDone  bool // output_done can precede playback of a retired Core reading
	fence           *deliveryEpoch
	retireAfterBusy *voiceOperation
}

type roleCue struct {
	operationID string
	epoch       uint64
	phrase      string
	slow        bool
}
type roleResult struct {
	op         *voiceOperation
	generation *generation
	pcm        []byte
	err        error
}

type deliveryState struct {
	clientActivity      *clientActivity
	activityOutput      *clientActivityOutput
	activityPlayed      bool
	programReadBack     *savedProgramRequest
	instructor          bool
	trainingReservation *trainingReservation
	trainingText        string
	roleEpoch           *deliveryEpoch
	role                bool
	published, complete atomic.Bool
	drainPending        bool // serialized service owner only
	token               uint64
	response            string
	part                assistantPart
	itemVerified        bool
	frames              sync.Mutex
	sent, inFlightEnd   int
	dcsHistory          *dcsOutputHistory // service owner only
	coreRelaySpeech     coreRelayReadSpeech
	relayProofs         *relayProofNode
	terminalClaimed     bool // frames guards the writer claim and deadline retirement
}
type playbackReceipt struct {
	operation       string
	output, samples int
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
	conn                     net.Conn
	out                      chan deliveryItem
	epoch                    *deliveryEpoch
	epochID                  uint64
	delivery                 *deliveryState
	rejectedHealthRequests   map[int]struct{}
	retireAfterBusy          *voiceOperation
	managedMu                sync.Mutex
	managedClosed            bool
	managedDetach            func()
	mediaOwner               bool
	retiredMediaAfterRestart bool
	managedHello             chan struct{}
	commandConfirmation      confirmationSettings
	confirmationNegotiated   bool
	capabilityEnrollment     capabilityEnrollment
	capabilityNegotiated     bool
	programAuthority         atomic.Bool
	lastVoiceSelection       int
	demotedVoice             bool
	capabilityProvider       string
	lastOwnerTask            int
	activityObserver         bool
	publication              *capabilityPublication
	clientActivity           *clientActivityDefinition
	coreRelay                *attachedCoreRelay
	timedOutInstructor       *playbackReceipt
	endedPlayback            *playbackReceipt
	retiredHostedCapture     *retiredHostedCapture
	manualAuthority          context.Context
	cancelManualAuthority    context.CancelFunc
	manualAuthenticated      bool
	manualChallenge          [32]byte
	manualChallengeIssued    bool
	manualChallengeDeadline  time.Time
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
type roleAcquired struct {
	op   *voiceOperation
	role trainingRoleVoice
	err  error
}
type roleDrainFinished struct {
	op       *voiceOperation
	err      error
	release  func()
	openRole func(context.Context) (trainingRoleVoice, error)
}

type reservedRoleVoice struct {
	trainingRoleVoice
	release func()
	once    sync.Once
}

func (v *reservedRoleVoice) Close() {
	v.once.Do(func() {
		v.trainingRoleVoice.Close()
		v.release()
	})
}

type setupResult struct {
	operation *voiceOperation
	provider  streamingProvider
	err       error
	admission context.Context
}
type providerUpdate struct {
	operation *voiceOperation
	fact      providerFact
}
type dcsWriterWithdrawal struct {
	operation *voiceOperation
	turn      uint64
	current   *coreContext
	rejected  *coreBinding
	withdrawn bool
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
	clientTurn      *clientActivityTurn
	memory          externalmemory.Snapshot
	token           uint64
	utterance       int
	origin          *voiceAttachment
	epoch           *deliveryEpoch
	queuedAppends   int
	startedAppends  int
	transition      providerActionKind
	trainingBytes   int
	trainingAudible bool
	partialItem     string
	partialText     string
	draftStarted    bool

	appendDispatch     *providerDispatch
	transitionDispatch *providerDispatch
	reply              *command
	deadline           <-chan time.Time
	stop               func()
	provisional        map[string]string
	provisionalASR     map[string]bool
	programReply       *savedProgramRequest
	reportInactive     bool
	routing            object
	dcs                *dcsTurn
	dcsStart           *coreContext
	sharedFlightStart  *coreBinding
	cutoff             inputCutoff
}

type pilotTurn struct {
	origin      *voiceAttachment
	epoch       *deliveryEpoch
	delivery    *deliveryEpoch
	item        string
	text        string
	published   bool
	reliableASR bool
}

type voiceOperation struct {
	lastNoteObservation    *noteObservation
	noteBinding            coreBinding
	noteSortieID           string
	rememberedFlight       *noteRecord
	pendingLandingNote     *pendingLandingNote
	conditionalAlerts      map[string]*conditionalAlert
	conditionalBinding     coreBinding
	lastConditional        *conditionalObservation
	realTimers             map[string]*time.Timer
	pendingTimerSpeech     []timerExpired
	missionTimers          map[string]string
	earlyMissionTimers     map[string]bool
	pendingTimerStarts     map[*dcsToolCall]bool
	hostedTraining         *hostedTraining
	briefing               *hostedBriefingStart
	sharedID               string
	programASR             bool // The provider session was set up to request ASR evidence.
	programRetired         atomic.Bool
	handoffPilotFinals     map[string]bool // false until the final is recorded for display
	dcsLast, dcsCurrent    *coreContext
	dcsConfirmed           *coreContext
	dcsRetiredInstances    map[string]bool
	dcsMissionVersion      uint64
	dcsMissionEpoch        uint64
	lastSharedFlight       *coreBinding
	dcsFenced              *coreBinding
	dcsActions             bool
	directorRecovering     bool
	draft                  *trainingDraftState
	pendingFinal           *trainingInput
	deferredDirection      *trainingDirectorResult
	state                  conversation
	origin                 *voiceAttachment
	start                  command
	ctx                    context.Context
	cancel                 context.CancelFunc
	setupCtx               context.Context
	stopSetup              context.CancelFunc
	provider               voiceProvider
	role                   trainingRoleVoice
	roleSetup              bool
	roleWaiting            bool
	pendingRoleStart       bool // Held through admission of the originating Start reply.
	roleBusy               bool
	pendingRole            *roleCue
	pendingEpoch           *deliveryEpoch
	roleDeadline           <-chan time.Time
	roleDeadlineInstructor bool
	stopRoleDeadline       func()
	roleCutoff             time.Time
	writes                 chan providerAction
	interrupt              interruptionState
}

func (op *voiceOperation) pendingRoleLeaseFor(p *voiceAttachment) bool {
	return op != nil && op.pendingRoleStart && op.origin == p
}

type trainingDraftState struct {
	turn       uint64
	item, text string
	epoch      *deliveryEpoch
	fence      *atomic.Bool
	result     *trainingDirectorResult
	final      *trainingInput
	preview    *trainingPreview
	early      *generation
}

type trainingPreview struct {
	op        *voiceOperation
	draft     *trainingDraftState
	direction trainingDirection
	phrase    string
	cancel    context.CancelFunc
	pcm       []byte
	err       error
	done      bool
}
type trainingPreviewResult struct {
	preview *trainingPreview
	pcm     []byte
	err     error
}
type trainingTailResult struct {
	op         *voiceOperation
	draft      *trainingDraftState
	generation *generation
	text       string
	pcm        []byte
	err        error
}

func normalizedTrainingDraft(text string) string {
	return strings.ToLower(strings.Join(strings.Fields(text), " "))
}

func (s *voiceService) startTrainingPreview(event *trainingStreamEvent) {
	if event == nil || !event.input.Draft {
		return
	}
	in := event.input
	op, p := s.operation, s.current
	if op == nil || op != in.Operation || p == nil || p != in.Peer || p.epoch != in.Epoch || in.Epoch.revoked.Load() || op.draft == nil || op.draft.fence != in.DraftFence || op.draft.fence.Load() || op.draft.preview != nil || op.roleBusy || op.role == nil {
		return
	}
	if state := s.training.current(op); state == nil || !state.preview(in, event.direction) {
		return
	}
	if event.phrase == "" || !strings.HasPrefix(event.direction.Dialogue, event.phrase) {
		return
	}
	ctx, cancel := context.WithCancel(op.ctx)
	preview := &trainingPreview{op: op, draft: op.draft, direction: event.direction, phrase: event.phrase, cancel: cancel}
	op.draft.preview = preview
	op.roleBusy = true
	s.launch(func() {
		pcm, err := op.role.Synthesize(ctx, event.phrase, event.direction.Slow)
		if len(pcm) == 0 || len(pcm)%2 != 0 || len(pcm) > maxRolePCM {
			pcm = nil
			err = errTrainingVoice
		} else {
			pcm = bytes.Clone(pcm)
		}
		s.post(s.ctx, trainingPreviewResult{preview: preview, pcm: pcm, err: err})
	})
}

func (s *voiceService) trainingPreviewFinished(result trainingPreviewResult) {
	preview := result.preview
	if preview == nil {
		return
	}
	op := preview.op
	op.roleBusy = false
	preview.cancel()
	preview.done = true
	if s.operation == op && op.draft == preview.draft && !preview.draft.fence.Load() && s.current != nil && s.current.epoch == preview.draft.epoch && !preview.draft.epoch.revoked.Load() {
		preview.pcm, preview.err = result.pcm, result.err
		s.finishTrainingDraft(op)
	}
	s.resumeDeferredTrainingDirection(op)
}

func (s *voiceService) resumeDeferredTrainingDirection(op *voiceOperation) {
	if s.operation == op && op.deferredDirection != nil {
		direction := op.deferredDirection
		op.deferredDirection = nil
		s.trainingDirection(direction)
	}
}

func (s *voiceService) finishTrainingDraft(op *voiceOperation) {
	if op == nil || op.draft == nil {
		return
	}
	draft := op.draft
	if draft.final == nil || (draft.preview != nil && !draft.preview.done) {
		return
	}
	if draft.preview != nil && draft.preview.err != nil {
		s.loseReason("training_voice_unavailable")
		return
	}
	if draft.result == nil {
		if draft.preview != nil && draft.early == nil {
			s.startTrainingEarly(op, draft)
		}
		return
	}
	if draft.early != nil {
		s.finishTrainingEarly(op, draft)
		return
	}
	approved := *draft.result
	approved.input = *draft.final
	op.draft = nil
	s.trainingDirection(&approved)
}

func (s *voiceService) startTrainingEarly(op *voiceOperation, draft *trainingDraftState) {
	if op == nil || draft == nil || draft.final == nil || draft.preview == nil || !draft.preview.done || draft.fence.Load() {
		return
	}
	in := *draft.final
	p, g := s.current, s.generation
	if s.operation != op || p == nil || p != in.Peer || p.epoch != in.Epoch || in.Epoch.revoked.Load() || g == nil || g.token != in.Turn || g.epoch != in.Epoch || s.pilot == nil || s.pilot.item != in.Item || !s.pilot.published {
		return
	}
	state := s.training.current(op)
	if state == nil {
		return
	}
	reservation, ok := state.direct(in, draft.preview.direction)
	if !ok {
		s.lose()
		return
	}
	g.role = true
	g.trainingReservation = &reservation
	s.startTrainingDeadline(g, op)
	draft.early = g
	part := assistantPart{item: "training-role"}
	s.onProvider(providerFact{kind: factCreated, token: g.token, response: "training-role"})
	s.onProvider(providerFact{kind: factPCM, token: g.token, response: "training-role", part: part, pcm: draft.preview.pcm})
}

func (s *voiceService) finishTrainingEarly(op *voiceOperation, draft *trainingDraftState) {
	if op == nil || draft == nil || draft.result == nil || draft.early == nil || draft.preview == nil {
		return
	}
	g := draft.early
	d := draft.result.direction
	if s.operation != op || s.generation != g || g.epoch.revoked.Load() || draft.fence.Load() {
		return
	}
	if d.Action != draft.preview.direction.Action || d.Speaker != trainingTower || d.Slow != draft.preview.direction.Slow || !strings.HasPrefix(d.Dialogue, draft.preview.direction.Dialogue) || !strings.HasPrefix(d.Dialogue, draft.preview.phrase) {
		s.lose()
		return
	}
	tail := strings.TrimSpace(strings.TrimPrefix(d.Dialogue, draft.preview.phrase))
	if tail == "" {
		s.trainingTailFinished(trainingTailResult{op: op, draft: draft, generation: g, text: d.Dialogue})
		return
	}
	if op.roleBusy {
		return
	}
	op.roleBusy = true
	ctx, cancel := context.WithCancel(op.ctx)
	g.cancelRole = cancel
	s.launch(func() {
		pcm, err := op.role.Synthesize(ctx, tail, d.Slow)
		if len(pcm) == 0 || len(pcm)%2 != 0 || len(pcm) > maxRolePCM-len(draft.preview.pcm) {
			pcm = nil
			err = errTrainingVoice
		} else {
			pcm = bytes.Clone(pcm)
		}
		s.post(s.ctx, trainingTailResult{op: op, draft: draft, generation: g, text: d.Dialogue, pcm: pcm, err: err})
	})
}

func (s *voiceService) trainingTailFinished(result trainingTailResult) {
	op, g, draft := result.op, result.generation, result.draft
	if op == nil || g == nil || draft == nil {
		return
	}
	op.roleBusy = false
	if s.operation != op || s.generation != g || op.draft != draft || draft.fence.Load() || g.epoch.revoked.Load() {
		s.resumeDeferredTrainingDirection(op)
		return
	}
	if result.err != nil || s.roleTimedOut() {
		s.loseReason("training_voice_unavailable")
		return
	}
	part := assistantPart{item: "training-role"}
	if len(result.pcm) > 0 {
		s.onProvider(providerFact{kind: factPCM, token: g.token, response: "training-role", part: part, pcm: result.pcm})
	}
	if s.operation != op || s.generation != g {
		return
	}
	g.roleText = result.text
	if g.origin.delivery != nil {
		g.origin.delivery.trainingText = result.text
	}
	op.draft = nil
	s.onProvider(providerFact{kind: factPartDone, token: g.token, response: "training-role", part: part})
	s.onProvider(providerFact{kind: factTerminal, token: g.token, response: "training-role", part: part, text: result.text})
}

func (s *voiceService) retireTrainingDraft(op *voiceOperation) bool {
	if op == nil || op.draft == nil {
		return true
	}
	provider, training := op.provider.(*trainingProvider)
	if training && !op.directorRecovering {
		op.directorRecovering = true
		if !provider.cancelDirector() {
			s.loseReason("provider_unavailable")
			return false
		}
	}
	op.discardTrainingDraft()
	return true
}

func (op *voiceOperation) discardTrainingDraft() {
	if draft := op.draft; draft != nil {
		draft.fence.Store(true)
		if draft.preview != nil {
			draft.preview.cancel()
		}
		op.draft = nil
	}
}

type generation struct {
	clientTurn             *clientActivityTurn
	activityOutput         *clientActivityOutput
	activityPreview        *clientActivityPreview
	coreRelaySpeech        coreRelayReadSpeech
	relayProofs            *relayProofNode
	publishedActionSettled bool
	deviceRead             *dcsToolCall
	deviceReadTimer        *time.Timer
	activityBound          bool
	activityRevision       uint64
	activityCore           *attachedCoreRelay
	activityPublication    uint64
	clock                  capabilitySelection
	clockUsed              bool
	clockPendingCall       string
	dcs                    *dcsTurn
	dcsToolUsed            bool
	dcsToolCount           uint8
	dcsPendingCall         *dcsToolCall
	dcsActionItem          string
	dcsInputItem           string
	dcsUnanswered          bool
	dcsRetirement          *dcsOutputRetirement
	dcsTerminalItems       []string
	programChoices         []capabilitySelection
	programReadBack        *savedProgramRequest
	programReply           *savedProgramRequest
	programAnswer          *pilotTurn
	refreshProviders       map[*voiceAttachment]*capabilityPublication
	programProposal        *savedProgramProposal
	programReplaced        bool

	instructor                   bool
	trainingDirectorPending      bool
	trainingReservation          *trainingReservation
	trainingAudible              bool
	roleText                     string
	role                         bool
	cancelRole                   context.CancelFunc
	reply                        *command
	token                        uint64
	origin                       *voiceAttachment
	epoch                        *deliveryEpoch
	response                     string
	part, donePart, terminalPart assistantPart
	finalTranscript              string
	terminal                     bool
	completionSent               bool
	retired                      bool
	cancelWrite                  *providerDispatch
	assistantItems               map[string]struct{}

	createDispatch *providerDispatch

	deadline <-chan time.Time
	stop     func()
}

type voiceService struct {
	noteStore          flightNoteStore
	workers            sync.WaitGroup
	ctx                context.Context
	config             serviceConfig
	events             chan any
	state              conversation
	current            *voiceAttachment
	peers              map[*voiceAttachment]struct{}
	shared             sharedConversation
	voiceRevision      uint64
	voicePaused        bool
	deviceLabels       map[[16]byte]string
	capabilityCalls    map[string]*capabilityCall
	nextCapabilityCall uint64
	refreshID          int
	refresh            *savedCatalogRefresh
	activities         sharedActivities
	training           trainingApplication
	operation          *voiceOperation
	generation         *generation
	input              *inputLease
	pilot              *pilotTurn
	programRequest     *savedProgramRequest
	nextToken          uint64
	outcomes           []dcsOutcomeRecord
	pendingOutcomes    int
	closeMu            sync.Mutex
	connectionCloseErr error
	// Only actual writer completion removes a retired peer or epoch.
	retiring map[*voiceAttachment]struct{}
	fences   map[*deliveryEpoch]*voiceAttachment
}

func (g *generation) hasPendingTool() bool {
	return g.dcsPendingCall != nil || g.clockPendingCall != ""
}

func serveVoice(ctx context.Context, ln net.Listener, cfg serviceConfig) (result error) {
	if cfg.mode == "" {
		cfg.mode = "general"
	}
	if cfg.mode != "dcs" {
		cfg.dcs = nil
	}
	cfg.foreground, _ = ctx.Value(frontendLifetimeKey{}).(*frontendLifetime)
	ctx, cancel := context.WithCancel(ctx)
	s := &voiceService{
		noteStore: flightNoteStore{dir: cfg.noteStoreDir},
		ctx:       ctx, config: cfg, events: make(chan any),
		peers: make(map[*voiceAttachment]struct{}), retiring: make(map[*voiceAttachment]struct{}),
		fences: make(map[*deliveryEpoch]*voiceAttachment),
	}
	var pendingFrontend net.Conn
	var pendingDeadline <-chan time.Time
	clearPendingFrontend := func() {
		if pendingFrontend != nil {
			s.closeConnection(pendingFrontend)
			pendingFrontend, pendingDeadline = nil, nil
		}
	}
	attach := func(conn net.Conn) {
		if !cfg.foreground.whileActive(func() {
			s.attach(conn)
			if cfg.foreground != nil && s.current != nil && s.current.conn == conn {
				cfg.foreground.connection = conn
			}
		}) {
			s.closeConnection(conn)
		}
	}
	defer func() {
		clearPendingFrontend()
		cancel()
		listenerErr := ln.Close()
		s.end()
		for p := range s.peers {
			s.detach(p)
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
			if cfg.foreground != nil && (cfg.foreground.owns == nil || !cfg.foreground.owns(conn)) {
				s.closeConnection(conn)
				continue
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
		var roleExpired <-chan time.Time
		if s.operation != nil {
			roleExpired = s.operation.roleDeadline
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
		case <-pendingDeadline:
			clearPendingFrontend()
		case cue := <-cfg.roleCues:
			s.startRole(cue)
		case <-inputExpired:
			s.expireInput()
		case <-correctionExpired:
			s.expireCorrection(s.operation.interrupt.current)
		case <-roleExpired:
			s.loseTrainingTimeout()
		case <-setupExpired:
			if s.operation.roleSetup {
				s.roleSetupFailed(s.operation)
			} else {
				s.setupFailed(s.operation, nil)
			}
		case <-expired:
			if g := s.generation; g != nil && g.programReply != nil && !g.retired {
				if g.programReply.clarification != nil {
					s.retrySavedProgramClarification(g)
				} else {
					s.answerSavedProgram(g, savedProgramUnclear)
				}
			} else if g != nil && g.programProposal != nil && !g.retired {
				s.finishGeneration()
				s.programFailure(g.origin, g.programProposal.command, "request_not_explicit")
			} else if s.generation != nil && (s.generation.role || s.generation.activityOutput != nil) {
				s.loseReason("training_voice_unavailable")
			} else {
				s.lose()
			}
		case item := <-s.events:
			switch e := item.(type) {
			case acceptedPeer:
				if cfg.foreground != nil && (s.current != nil || len(s.retiring) != 0) {
					// Recover can finish connecting before the old socket's EOF has
					// reached the service. Keep only the latest verified attempt and
					// give its predecessor time to finish without displacing it.
					clearPendingFrontend()
					pendingFrontend, pendingDeadline = e.Conn, time.After(helloTimeout)
				} else {
					attach(e.Conn)
				}
			case listenerEnd:
				if ctx.Err() != nil {
					return nil
				}
				return e.error
			case readCommand:
				s.handleReadCommand(e)
			case deviceReadExpired:
				if g := s.generation; g != nil && g == e.generation && g.deviceRead == e.call {
					s.resumeDeviceRead(g)
				}
			case *savedCatalogRefresh:
				s.finishSavedRefresh(e, false)
			case clientActivityJob:
				s.finishClientActivityJob(e)
			case clientActivityModelDelta:
				s.publishClientActivityModelDelta(e)
			case capabilityExpired:
				if call := s.capabilityCalls[e.id]; call != nil {
					s.retireCapability(call, true)
				}
			case coreRelayExpired:
				e.relay.expire(e.call)
			case coreRelayReceiptWritten:
				s.finishCoreRelayReceipt(e)
			case coreRelayRevoked:
				if e.peer.coreRelay == e.relay {
					s.detachCoreRelay(e.peer)
				}
			case activityEnrollmentRevoked:
				s.revokeActivityEnrollment(e.enrollment)
			case readEnd:
				if _, attached := s.peers[e.peer]; attached {
					s.detach(e.peer)
					if !errors.Is(e.err, io.EOF) && !errors.Is(e.err, net.ErrClosed) {
						log.Print("voice attachment input closed")
					}
				}
			case writerEnd:
				s.detach(e.peer)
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
				if pendingFrontend != nil && s.current == nil && len(s.retiring) == 0 {
					conn := pendingFrontend
					pendingFrontend, pendingDeadline = nil, nil
					attach(conn)
				}
			case writerFence:
				peer := s.fences[e.epoch]
				delete(s.fences, e.epoch)
				s.settleDCSWriterFence(peer, e.epoch)
				s.settlePlaybackPublication(peer, e.epoch)
				s.settleTrainingEpoch(e.epoch)
				s.interruptionFenced(e.epoch)
			case writerBusySent:
				if s.current == e.peer && s.operation == e.op && e.peer.retireAfterBusy == e.op {
					s.detach(e.peer)
				}
			case writerFinal:
				if s.config.afterWriterFinal != nil {
					s.config.afterWriterFinal(e.state)
				}
				if s.roleTimedOut() {
					s.loseTrainingTimeout()
					break
				}
				if p := s.current; p == e.peer && p.delivery == e.state && p.output != 0 && e.state.drainPending {
					if e.state.role || e.state.instructor || e.state.programReadBack != nil || e.state.activityOutput != nil {
						e.state.frames.Lock()
						sent := e.state.sent
						e.state.frames.Unlock()
						if sent != p.outputSamples {
							s.detach(p)
							break
						}
					}
					if p.completePlayback() != nil {
						s.detach(p)
					}
				}
			case roleAcquired:
				s.roleAcquired(e)
			case roleDrainFinished:
				s.roleDrainFinished(e)
			case roleResult:
				s.roleFinished(e)
			case trainingPreviewResult:
				s.trainingPreviewFinished(e)
			case trainingTailResult:
				s.trainingTailFinished(e)
			case setupResult:
				if !cfg.foreground.whileActive(func() { s.setupFinished(e) }) && e.provider != nil {
					s.launch(e.provider.close)
				}
			case timerExpired:
				s.onTimerExpired(e)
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
		s.advancePendingRole()
		s.advanceTimerSpeech()
		s.syncClientActivityMedia()
		s.publishSharedState()
	}
}

func (s *voiceService) handleReadCommand(e readCommand) {
	p, cmd := e.peer, e.cmd
	if _, attached := s.peers[p]; !attached {
		return
	}
	if pairingRevoked(p.conn) || !p.allowsConversationCommand(cmd) {
		s.detach(p)
		return
	}
	if cmd.kind == "manual_core_auth_begin" || cmd.kind == "manual_core_auth_prove" {
		if !p.hello {
			s.detach(p)
			return
		}
		if err := s.handleManualCoreAuth(p, cmd); err != nil {
			s.detach(p)
		}
		return
	}
	if p.shared && cmd.kind == "hello" && !p.hello {
		if cmd.data["version"] == float64(wireVersion) {
			s.negotiateVoiceHandoff(p, cmd)
			features, _ := cmd.data["optional_features"].([]any)
			p.activityObserver = p.capabilityEnrollment.active() &&
				slices.Contains(features, clientActivityOwnerFeature) && slices.Contains(features, clientActivityObserverFeature)
		}
		s.admitSharedHello(p)
		if cmd.data["version"] == float64(wireVersion) {
			s.negotiateCapabilities(p, cmd)
			s.negotiateActivities(p, cmd)
		}
	}
	if p.hello && cmd.rejectedPublicationReply != "" {
		if p.send(object{"type": cmd.rejectedPublicationReply, "request_id": cmd.data["request_id"], "result": "invalid"}) != nil {
			s.detach(p)
		}
		return
	}
	if cmd.kind == "saved_catalog_refresh_reply" {
		f := s.refresh
		if p.savedCatalogRefresh && f != nil && f.provider == p && cmd.num("request_id") == f.id {
			if cmd.data["result"] == "unavailable" {
				s.finishSavedRefresh(f, false)
			} else if p.publication != nil && cmd.data["publication_id"] == p.publication.revision {
				s.finishSavedRefresh(f, true)
			}
		}
		return
	}
	if isActivityCommand(cmd.kind) {
		if err := s.handleActivityCommand(p, cmd); err != nil {
			s.detach(p)
		}
		return
	}
	if cmd.kind == voiceSelect {
		if !p.voiceHandoff || !p.hello || s.selectVoice(p, cmd) != nil {
			s.detach(p)
		}
		return
	}
	if _, sets := cmd.data["prompt_sets"]; sets && !p.voiceHandoff {
		s.detach(p)
		return
	}
	if cmd.kind == capabilityPublish || cmd.kind == capabilityResult {
		if !p.capabilityAccess() {
			s.detach(p)
		} else if cmd.kind == capabilityResult {
			s.receiveCapabilityResult(p, cmd)
		} else if s.publishCapabilities(p, cmd) != nil {
			s.detach(p)
		}
		return
	}
	if cmd.kind == confirmationGet || cmd.kind == confirmationSet {
		if err := p.handleConfirmationDefault(cmd); err != nil {
			s.detach(p)
		}
		return
	}
	if cmd.kind == "conversation_restart" {
		if err := s.restartShared(p, cmd); err != nil {
			s.detach(p)
		}
		return
	}
	if p != s.current && cmd.kind != "hello" {
		if err := p.handleObserver(cmd); err != nil {
			s.detach(p)
		}
		return
	}
	if p.ignoresRestartedMedia(cmd) || p.matchesRetiredHostedInput(cmd) {
		return
	}
	observe := s.config.afterVoiceCommand
	if p.consumeTimedOutInstructor(cmd) || p.matchesEndedPlayback(cmd) {
		if observe != nil {
			observe(cmd)
		}
		return
	}
	if op := s.operation; op != nil && op.briefing != nil && cmd.data["operation_id"] == op.state.id {
		switch {
		case p.abortsHostedBriefing(cmd):
			s.retireHostedVoice()
			return
		case cmd.kind == "utterance_start":
			if err := p.reply(cmd, "busy", "media_active"); err != nil {
				s.detach(p)
			}
			return
		}
	}
	if (cmd.kind == "playback" || cmd.kind == "utterance_start") && s.roleTimedOut() {
		reason := s.trainingTimeoutReason()
		instructor := s.operation != nil && s.operation.roleDeadlineInstructor
		s.loseTrainingTimeout()
		if cmd.kind == "utterance_start" {
			if p.reply(cmd, "not_ready", reason) != nil {
				s.detach(p)
			}
		} else if p.consumeTimedOutInstructor(cmd) {
			if observe != nil {
				observe(cmd)
			}
		} else if instructor && s.current == p && p.handle(cmd) != nil {
			s.detach(p)
		}
		return
	}
	if cmd.kind == "utterance_start" && p.ready && s.operation != nil &&
		cmd.data["operation_id"] == s.state.id && len(s.operation.handoffPilotFinals) == maxRealtimeResponses {
		// Reserve space for the acknowledged item if the current attachment
		// must retire before its final transcription arrives.
		if err := p.reply(cmd, "capacity", "utterance_capacity"); err != nil {
			s.detach(p)
		}
		return
	}

	err := p.handle(cmd)
	if err == nil && p.shared && cmd.kind == "hello" {
		p.negotiateConfirmationDefault(cmd)
		err = s.subscribeShared(p)
	}
	if observe != nil {
		observe(cmd)
	}
	if err != nil {
		s.detach(p)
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
	return settlingInput || s.generation != nil || len(s.retiring) > 0 || len(s.fences) > 0 || (s.operation != nil && s.operation.directorRecovering)
}

type protectedAttachment interface {
	PairingRevoked() bool
	ClaimPairingAttachment() bool
	PairingAttachmentRetired()
}

func pairingRevoked(conn net.Conn) bool {
	protected, ok := conn.(protectedAttachment)
	return ok && protected.PairingRevoked()
}

func (s *voiceService) attach(conn net.Conn) {
	if s.current != nil && pairingRevoked(s.current.conn) {
		s.detach(s.current)
	}
	protected, paired := conn.(protectedAttachment)
	negotiated, _ := conn.(interface{ SharedConversation() bool })
	shared := paired && negotiated != nil && negotiated.SharedConversation()
	mediaOwner := !shared && !s.voicePaused && s.current == nil && len(s.retiring) < maxRetiringWriters
	if (!mediaOwner && !shared) || len(s.peers) >= MaxVoiceAttachments {
		s.closeConnection(conn)
		return
	}
	if paired && !protected.ClaimPairingAttachment() {
		s.closeConnection(conn)
		return
	}
	if paired && !shared {
		s.shared.open()
	}
	p := &voiceAttachment{conn: conn, out: make(chan deliveryItem, deliveryQueueSize), epoch: &deliveryEpoch{}}
	ownedDCS, _ := conn.(*integrationDCSConn)
	if manualCoreEligible(s.config.dcs, conn, shared) && ownedDCS == nil {
		p.manualAuthority, p.cancelManualAuthority = context.WithCancel(s.ctx)
	}
	if lifecycle := s.config.lifecycle; lifecycle != nil && lifecycle.Admit != nil {
		p.managedHello = make(chan struct{}, 1)
	}
	if shared {
		p.commandConfirmation, _ = conn.(confirmationSettings)
		if paired, ok := conn.(capabilityPairing); ok {
			p.capabilityEnrollment.device, p.capabilityEnrollment.revoked = paired.PairingCapabilityEnrollment()
		}
	}
	p.attachment = &attachment{
		settingsAdvertised: p.commandConfirmation != nil,
		session:            &s.state,
		shared:             shared,
		dcs:                s.config.dcs,
		dcsActions:         s.config.dcs != nil && ownedDCS != nil,
		coreStatus:         s.dcsHealth,
		outcomes: func(c command) object {
			return s.outcomeSnapshot(c, p.manualAuthenticated && p.manualAuthority != nil && p.manualAuthority.Err() == nil)
		},
		mode:       s.config.mode,
		send:       func(m object) error { return p.enqueue(deliveryItem{message: m}) },
		start:      func(c command, state conversation) error { return s.start(p, c, state) },
		end:        s.end,
		statusHeld: func() bool { return s.operation != nil && s.operation.provider == nil },
		busy:       s.admissionBlocked,
		completing: func() bool {
			g := s.generation
			return g != nil && (!g.hasPendingTool() || !g.terminal || g.donePart != g.terminalPart)
		},
		onDrain: func() {
			s.positiveDrain(p)
			s.clientActivityDrained(p)
			s.programReadBackDrained(p)
			s.resumeToolAfterAudio(p)
		},
		afterDrain: s.refreshSavedProgramIfChanged,
		validateDrain: func(n int) bool {
			d := p.delivery
			if d == nil || (!d.role && !d.instructor && d.programReadBack == nil && d.activityOutput == nil) {
				return true
			}
			d.frames.Lock()
			defer d.frames.Unlock()
			return n <= max(d.sent, d.inFlightEnd)
		},
		deferDrain: func() bool {
			if p.delivery == nil || p.delivery.complete.Load() {
				return false
			}
			p.delivery.drainPending = true
			return true
		},
		revoke: func(ending bool) error {
			if ending {
				if op := s.operation; op.pendingRoleLeaseFor(p) && op.briefing == nil {
					if err := p.reply(op.start, "not_ready", "operation_ended"); err != nil {
						return err
					}
				}
			}
			err := s.revoke(p, ending)
			if err == nil && ending && s.training.current(s.operation) != nil {
				p.rememberEndedPlayback()
			}
			return err
		},
		submit: func(c command, pcm []byte) error { return s.submit(p, c, pcm) },
	}
	p.admit = func(c command) {
		s.fenceClientActivityCapture(p)
		if s.config.immediate == nil {
			p.rejectedHealthRequests = nil
			s.admitInput(p, c)
		}
	}
	if s.config.immediate == nil {
		p.stage = s.stageInput
		p.discard = func() { s.retireInput(p, false) }
		p.interrupt = func(c command) (bool, error) { return s.handleInterruption(p, c) }
	}
	s.peers[p] = struct{}{}
	if mediaOwner {
		s.claimMediaOwner(p)
	}
	s.launch(func() { s.readAttachment(p, shared) })
	s.launch(func() {
		s.writeDelivery(p)
		s.post(s.ctx, writerEnd{p})
	})
}

func (s *voiceService) readAttachment(p *voiceAttachment, shared bool) {
	err := readVoiceCommands(p.conn, shared, func(c command) bool {
		if !s.post(s.ctx, readCommand{p, c}) {
			return false
		}
		if p.managedHello != nil && c.kind == "hello" {
			// The managed writer owns admission.
			select {
			case _, admitted := <-p.managedHello:
				return admitted
			case <-s.ctx.Done():
				return false
			}
		}
		return true
	})
	if p.cancelManualAuthority != nil {
		p.cancelManualAuthority()
		// A half-closed client can still read. Close both halves before the
		// service processes readEnd so no retired output reaches that peer.
		s.closeConnection(p.conn)
	}
	if _, ok := p.conn.(*integrationDCSConn); ok {
		// The service may still have earlier events to process. Revoke
		// provider work as soon as this verified socket stops receiving.
		s.closeConnection(p.conn)
	}
	s.post(s.ctx, readEnd{p, err})
}

func (s *voiceService) admitSharedHello(p *voiceAttachment) {
	if s.current != nil && pairingRevoked(s.current.conn) {
		s.detach(s.current)
	}
	s.shared.open()
	if !p.activityObserver && !s.voicePaused && s.current == nil && len(s.retiring) < maxRetiringWriters {
		s.claimMediaOwner(p)
	}
}

func (s *voiceService) claimMediaOwner(p *voiceAttachment) {
	p.mediaOwner = true
	s.current = p
	if s.operation != nil && !p.dcsActions {
		// An unverified media attachment cannot recover action authority
		// through a later reconnect.
		s.operation.dcsActions = false
	}
	s.voiceRevision++
	s.broadcastVoiceState(p)
}

func readVoiceCommands(conn net.Conn, shared bool, forward func(command) bool) error {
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
		c, err := decodeShared(line, shared)
		if err != nil {
			return err
		}
		if first {
			if c.kind != "hello" {
				return errWire
			}
			if c.num("version") != wireVersion {
				return writeMessage(conn, object{
					"type": "hello_reply", "request_id": c.data["request_id"],
					"version": wireVersion, "result": "invalid", "reason": "unsupported_version",
				}, voiceWriteTimeout)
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
		if p.manualAuthority != nil && p.manualAuthority.Err() != nil {
			return net.ErrClosed
		}
		if receipt := item.coreReceipt; receipt != nil {
			receipt.delivery.Store(coreReceiptWriting)
			if err := s.writeDeliveryMessage(p, receipt.frame); err != nil {
				return err
			}
			receipt.delivery.Store(coreReceiptWritten)
			s.post(s.ctx, coreRelayReceiptWritten{peer: p, receipt: receipt})
			continue
		}
		if relay := item.coreRelay; relay != nil {
			if p.capabilityEnrollment.active() && !pairingRevoked(p.conn) && relay.beginWrite() {
				if err := s.writeDeliveryMessage(p, relay.frame); err != nil {
					return err
				}
			}
			continue
		}
		if call := item.capability; call != nil {
			if call.claimWriting(p) {
				if err := s.writeDeliveryMessage(p, call.frame); err != nil {
					return err
				}
			} else if (call.authorization != nil || call.activity != nil) && call.state.Load() == capabilityQueued {
				s.post(s.ctx, capabilityExpired{call.id})
			}
			continue
		}
		if item.recovery != nil {
			if err := item.recovery.write(p.conn); err != nil {
				return err
			}
			continue
		}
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
		if item.abort != nil && (!item.abort.published.Load() || item.abort.complete.Load() && !item.abortAfterDone) {
			continue
		}
		if d := item.completed; d != nil && d.activityOutput != nil && !d.activityOutput.authorized() {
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
			if d := item.completed; d != nil && d.activityOutput != nil && !d.activityOutput.authorized() {
				continue
			}
		}
		if item.pcm != nil {
			if before := s.config.beforeActivityPCM; item.pcm.state.activityOutput != nil && before != nil {
				before()
			}
			if err := writeAudio(p.conn, item.epoch, item.pcm); err != nil {
				return err
			}
		} else {
			if d := item.completed; d != nil && d.instructor {
				d.frames.Lock()
				if item.epoch.revoked.Load() {
					d.frames.Unlock()
					continue
				}
				d.terminalClaimed = true
				d.frames.Unlock()
			}
			if err := s.writeDeliveryMessage(p, item.message); err != nil {
				return err
			}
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
	if message["type"] != "hello_reply" || p.managedHello == nil {
		return writeMessage(p.conn, message, voiceWriteTimeout)
	}
	p.managedMu.Lock()
	defer p.managedMu.Unlock()
	if p.managedClosed {
		return net.ErrClosed
	}
	write := func() error {
		return writeMessage(p.conn, message, voiceWriteTimeout)
	}
	if message["result"] == "ok" {
		detach, err := s.config.lifecycle.Admit(p.conn, write)
		if err != nil {
			return err
		}
		p.managedDetach = detach
	} else if err := write(); err != nil {
		return err
	}
	p.managedHello <- struct{}{}
	return nil
}

func (s *voiceService) closeConnection(conn net.Conn) {
	if owned, ok := conn.(*integrationDCSConn); ok {
		provider, _ := owned.revokeAndCloseVoice()
		if provider != nil {
			// The transport gate is already closed. TLS teardown need
			// not delay readEnd or admission of a replacement voice peer.
			s.launch(func() { _ = provider.Close() })
		}
		return
	}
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
	if _, attached := s.peers[p]; !attached {
		return
	}
	if p.cancelManualAuthority != nil {
		p.cancelManualAuthority()
	}
	if p.manualAuthenticated && s.operation != nil && s.operation.origin == p {
		s.end()
	}
	p.withdrawProgramAuthority()
	delete(s.peers, p)
	s.detachCoreRelay(p)
	s.detachCapabilities(p)
	if s.current == p {
		s.voicePaused = p.shared && p.voiceHandoff
		s.voiceRevision++
		s.detachMedia(p)
		s.broadcastVoiceState(nil)
	}
	close(p.out)
	// Closing the connection first interrupts an in-flight managed hello.
	s.closeConnection(p.conn)
	if lifecycle := s.config.lifecycle; lifecycle != nil {
		p.managedMu.Lock()
		p.managedClosed = true
		if p.managedHello != nil {
			close(p.managedHello)
		}
		if p.managedDetach != nil {
			p.managedDetach()
		}
		p.managedMu.Unlock()
	}
	if protected, ok := p.conn.(protectedAttachment); ok {
		protected.PairingAttachmentRetired()
	}
}

func (s *voiceService) detachMedia(p *voiceAttachment) {
	s.prepareDCSOutputRetirement(p)
	if !s.retainHandoffPilotFinal(p) {
		// Input admission reserves this slot. A failed reservation cannot
		// let the retired item reach a later turn of this operation.
		s.end()
	}
	s.current = nil
	p.timedOutInstructor = nil
	s.dropInterruption(p, "")
	if s.operation != nil {
		s.operation.interrupt.retiredPlayback = nil
	}
	p.rejectedHealthRequests = nil
	p.retireAfterBusy = nil
	op := s.operation
	retireOperation := op != nil && (op.pendingRoleLeaseFor(p) || op.briefing != nil ||
		!s.voicePaused && (s.operationMode() == "training" || s.config.foreground != nil))
	if state := s.training.current(op); state != nil && !retireOperation {
		s.rememberTrainingInterruption(p, p.delivery, p.played, false)
		if draft := op.draft; draft != nil && draft.epoch == p.epoch {
			if draft.result == nil {
				retireOperation = !s.retireTrainingDraft(op)
			} else {
				op.discardTrainingDraft()
			}
		}
		if !retireOperation {
			retireOperation = !s.cancelTrainingDirection(op, p.epoch)
		}
		state.retireEpoch()
	}
	s.retireEpoch(p.epoch)
	s.retireTrainingDelivery(p)
	if retireOperation {
		s.end()
	}
	s.retireInput(p, false)
	s.retiring[p] = struct{}{}
}

func writeAudio(conn net.Conn, epoch *deliveryEpoch, audio *deliveryPCM) error {
	for offset := 0; offset < len(audio.pcm); offset += maxFrame * 2 {
		audio.state.frames.Lock()
		if epoch.revoked.Load() || audio.state.activityOutput != nil && !audio.state.activityOutput.authorized() {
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
	if g.instructor && s.operation != nil {
		s.stopRoleTimer(s.operation)
	}
	if g.role || g.activityOutput != nil {
		if s.operation != nil {
			s.stopRoleTimer(s.operation)
			s.operation.pendingRole = nil
		}
		s.finishGeneration()
		return
	}
	if g.clientTurn != nil {
		g.clientTurn.cancel()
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
	if !ending && s.operation != nil && s.operation.briefing != nil {
		s.retireHostedVoice()
		if s.current != p {
			return net.ErrClosed
		}
		return nil
	}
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
	return s.revokeDeliveryForTransition(p, ending)
}

func (s *voiceService) revokeDelivery(p *voiceAttachment) error {
	return s.revokeDeliveryForTransition(p, false)
}

func (s *voiceService) revokeDeliveryForTransition(p *voiceAttachment, ending bool) error {
	old := p.epoch
	if r := s.programRequest; r != nil && r.origin == p {
		s.programRequest = nil
	}
	if p.delivery != nil {
		s.rememberTrainingInterruption(p, p.delivery, p.played, false)
	}
	if op := s.operation; op != nil && op.draft != nil && op.draft.epoch == old {
		if ending {
			op.discardTrainingDraft()
		} else if !s.retireTrainingDraft(op) {
			return errTrainingDirector
		}
	}
	if op := s.operation; op != nil && !ending && !s.cancelTrainingDirection(op, old) {
		return errTrainingDirector
	}
	if op := s.operation; op != nil {
		if state := s.training.current(op); state != nil && state.retireEpoch() {
			old.trainingFence = &trainingEpochFence{op: op, peer: p, next: p.epochID + 2}
		}
	}
	s.retireTrainingDelivery(p)
	if g := s.generation; g != nil && g.epoch == old && g.reply != nil {
		reply := *g.reply
		g.reply = nil
		if err := p.reply(reply, "not_ready", "media_not_ready"); err != nil {
			return err
		}
	}
	s.retireEpoch(old)
	p.epoch = &deliveryEpoch{}
	p.epochID++
	s.fences[old] = p
	return p.enqueue(deliveryItem{fence: old})
}

// An outstanding Director read can cause provider loss even after its turn
// is fenced. Recover the Director while the drill still owns the provider.
func (s *voiceService) cancelTrainingDirection(op *voiceOperation, epoch *deliveryEpoch) bool {
	g := s.generation
	provider, training := op.provider.(*trainingProvider)
	if !training || op.directorRecovering || g == nil || !g.trainingDirectorPending || g.epoch != epoch {
		return true
	}
	op.directorRecovering = true
	return provider.cancelDirector()
}

func (s *voiceService) retireTrainingDelivery(p *voiceAttachment) {
	op, delivery := s.operation, p.delivery
	if op == nil || delivery == nil {
		return
	}
	if delivery.roleEpoch == p.epoch && (delivery.role || delivery.instructor) ||
		delivery.activityOutput != nil && delivery.activityOutput.media.epoch == p.epoch {
		// The delivery can outlive its generation while awaiting playback.
		s.stopRoleTimer(op)
		op.pendingRole = nil
	}
}

func (s *voiceService) rememberTrainingInterruption(p *voiceAttachment, d *deliveryState, samples int, positionKnown bool) {
	state := s.training.current(s.operation)
	if state == nil || p.output == 0 || d == nil || d.roleEpoch != p.epoch || d.trainingReservation == nil ||
		d.trainingReservation.ID.Operation != s.operation.state.id {
		return
	}
	speaker := "tower"
	if d.instructor {
		speaker = "instructor"
	}
	state.interrupted = object{"action": d.trainingReservation.Action, "speaker": speaker, "fullyHeard": false, "positionKnown": positionKnown, "playedSamples": samples}
	if d.trainingText != "" {
		state.interrupted["intendedText"] = boundedTraining(d.trainingText, 1600)
	}
}

func (s *voiceService) settleTrainingEpoch(epoch *deliveryEpoch) {
	fence := epoch.trainingFence
	epoch.trainingFence = nil
	if fence == nil || s.operation != fence.op || s.current != fence.peer {
		return
	}
	state := s.training.current(fence.op)
	if state == nil || !state.advanceEpoch(fence) {
		s.lose()
	}
}

func (s *voiceService) start(p *voiceAttachment, c command, state conversation) (result error) {
	if !s.config.foreground.whileActive(func() { result = s.startActive(p, c, state) }) {
		return net.ErrClosed
	}
	return result
}

func (s *voiceService) startActive(p *voiceAttachment, c command, state conversation) error {
	return s.beginVoiceOperation(p, c, state, nil)
}

func (s *voiceService) beginVoiceOperation(p *voiceAttachment, c command, state conversation, briefing *hostedBriefingStart) error {
	if s.operation != nil {
		return p.reply(c, "busy", "operation_active")
	}
	var hosted *hostedTraining
	if p.shared && s.activities.selection.kind == activityFlightTraining {
		hosted = s.config.hostedTraining
	}
	if p.shared && hosted == nil && (s.config.mode == "general" || s.config.mode == "dcs") {
		if s.shared.promptSets == nil {
			if sets, ok := c.data["prompt_sets"].(object); ok {
				s.shared.promptSets = sets
			} else if p.voiceHandoff {
				s.shared.promptSets = object{s.config.mode: state.prompts}
			}
		}
		if s.shared.promptSets != nil {
			state.prompts, _ = s.shared.promptSets[s.config.mode].(object)
		}
	}
	p.rejectedHealthRequests = nil
	lifetime := s.ctx
	if attachment, ok := p.conn.(*integrationDCSConn); ok && hosted == nil {
		lifetime = context.WithValue(attachment.ctx, coreAttachmentContextKey{}, attachment)
	}
	ctx, cancel := context.WithCancel(lifetime)
	op := &voiceOperation{state: state, origin: p, start: c, ctx: ctx, cancel: cancel, dcsActions: hosted == nil && p.dcsActions,
		sharedID: s.shared.id, hostedTraining: hosted, briefing: briefing}
	s.operation = op
	if p.shared {
		op.lastSharedFlight = s.selectedFlightBinding()
	}
	if s.config.immediate != nil && hosted == nil {
		op.provider = s.config.immediate
		s.state = state
		p.timedOutInstructor = nil
		return p.replyAndStatus(c, "ok", "operation_started")
	}
	if s.operationMode() == "training" {
		s.training.selectActivity(s.config.trainingWriter)
		s.training.start(op)
		op.roleSetup = true
		op.pendingRoleStart = true
		openRole := s.config.openRole
		waitRole := s.config.waitRole
		if hosted != nil {
			openRole = hosted.openRole
			waitRole = hosted.waitRole
		}
		if waitRole != nil {
			op.roleWaiting = true
			op.setupCtx, op.stopSetup = context.WithTimeout(ctx, trainingRoleDrainTimeout)
			drainCtx := op.setupCtx
			s.launch(func() { s.waitForRoleDrain(op, drainCtx, waitRole, openRole) })
			return nil
		}
		op.setupCtx, op.stopSetup = context.WithTimeout(ctx, s.config.setupTimeout)
		s.startRoleSetup(op, op.setupCtx, openRole, nil)
	} else {
		op.setupCtx, op.stopSetup = context.WithTimeout(ctx, s.config.setupTimeout)
		s.startProviderSetup(op)
	}
	return nil
}

func (s *voiceService) waitForRoleDrain(op *voiceOperation, drainCtx context.Context, waitRole func(context.Context) (func(), error), openRole func(context.Context) (trainingRoleVoice, error)) {
	release, err := waitRole(drainCtx)
	if err == nil && release == nil {
		err = errTrainingVoice
	}
	if !s.post(op.ctx, roleDrainFinished{op: op, err: err, release: release, openRole: openRole}) && release != nil {
		release()
	}
}

func (s *voiceService) roleDrainFinished(e roleDrainFinished) {
	op := e.op
	if s.operation != op {
		if e.release != nil {
			e.release()
		}
		return
	}
	if e.err != nil || setupExpiredAt(op.setupCtx, time.Now()) {
		s.roleSetupFailed(op)
		if e.release != nil {
			e.release()
		}
		return
	}
	op.roleWaiting = false
	op.stopSetup()
	op.setupCtx, op.stopSetup = context.WithTimeout(op.ctx, s.config.setupTimeout)
	s.startRoleSetup(op, op.setupCtx, e.openRole, e.release)
}

func (s *voiceService) startRoleSetup(op *voiceOperation, setupCtx context.Context, openRole func(context.Context) (trainingRoleVoice, error), release func()) {
	if release != nil {
		setupCtx = context.WithValue(setupCtx, reservedRoleLease{}, true)
	}
	s.launch(func() {
		var role trainingRoleVoice
		var err error
		if openRole == nil {
			err = errTrainingVoice
		} else {
			role, err = openRole(setupCtx)
		}
		if release != nil {
			if role == nil {
				release()
			} else {
				role = &reservedRoleVoice{trainingRoleVoice: role, release: release}
			}
		}
		if !s.post(s.ctx, roleAcquired{op, role, err}) && role != nil {
			role.Close()
		}
	})
}

func (s *voiceService) roleSetupFailed(op *voiceOperation) {
	if op.roleWaiting && setupExpiredAt(op.setupCtx, time.Now()) {
		log.Print("Training role voice retirement exceeded its deadline; restart Rio if the previous synthesis remains stalled")
	}
	s.end()
	s.setupStatus(op, s.current, "not_ready", "training_voice_unavailable")
}

func (s *voiceService) roleAcquired(e roleAcquired) {
	op := e.op
	if s.operation != op {
		if e.role != nil {
			s.launch(e.role.Close)
		}
		return
	}
	if e.err != nil || e.role == nil || setupExpiredAt(op.setupCtx, time.Now()) {
		if e.role != nil {
			s.launch(e.role.Close)
		}
		s.roleSetupFailed(op)
		return
	}
	op.role = e.role
	op.roleSetup = false
	s.startProviderSetup(op)
}
func (s *voiceService) startProviderSetup(op *voiceOperation) {
	setupCtx := op.setupCtx
	op.programASR = s.config.mode == "general" && op.origin.savedPrograms
	if op.programASR {
		setupCtx = context.WithValue(setupCtx, savedProgramASRContextKey{}, true)
	}
	attachment, _ := op.origin.conn.(*integrationDCSConn)
	prompts := op.state.prompts
	setup, dcs := s.config.setup, s.config.dcs
	if op.hostedTraining != nil {
		setup, dcs, attachment = op.hostedTraining.setup, nil, nil
	}
	if s.operationMode() == "training" {
		prompts = nil
	}
	var probeDone, contextDone chan struct{}
	if dcs != nil {
		contextDone = make(chan struct{})
		s.launch(func() {
			dcs.watchContext(op.ctx, contextDone, func(snapshot *coreContext) bool {
				return s.post(op.ctx, dcsContextUpdate{operation: op, current: snapshot})
			}, func(instance, id string) bool {
				return s.post(op.ctx, timerExpired{operation: op, timerID: id, kind: "mission", instance: instance})
			})
		})
		probeDone = make(chan struct{})
		s.launch(func() {
			if attachment == nil {
				dcs.probe(setupCtx, nil)
			}
			close(probeDone)
			ticker := time.NewTicker(2 * time.Second)
			defer ticker.Stop()
			for {
				select {
				case <-op.ctx.Done():
					return
				case <-ticker.C:
					dcs.probe(op.ctx, attachment)
					if !s.post(op.ctx, dcsHealthUpdate{operation: op}) {
						return
					}
				}
			}
		})
	}
	s.launch(func() {
		if setupCtx.Err() != nil {
			return
		}
		providerContext := setupCtx
		var admission context.Context
		if attachment != nil {
			// The event queue can still contain a Start after Core has
			// revoked the socket. Obtain admission again before setup.
			admitCtx, cancel := context.WithTimeout(setupCtx, dcsCorePeerTimeout)
			control, err := dcs.connect(admitCtx, attachment)
			cancel()
			if err != nil {
				s.post(s.ctx, setupResult{operation: op, err: err})
				return
			}
			if setupCtx.Err() != nil {
				control.CloseNow()
				return
			}
			// Keep the admission socket open through setup. Core closes it
			// on revocation independently of the queued voice-reader EOF.
			live, stop := context.WithCancel(setupCtx)
			providerContext = live
			admission = live
			finished := make(chan struct{})
			go func() {
				defer close(finished)
				defer stop()
				_, _, _ = control.Read(live)
			}()
			defer func() {
				stop()
				control.CloseNow()
				<-finished
			}()
			dcs.readyAt.Store(time.Now().UnixNano())
			// The initial snapshot can report an unavailable context. Let
			// that bounded read settle while the admission socket is live.
			select {
			case <-contextDone:
			case <-providerContext.Done():
				s.post(s.ctx, setupResult{operation: op, err: providerContext.Err()})
				return
			}
		}
		provider, err := setup(providerContext, prompts)
		if providerContext.Err() != nil && err == nil {
			err = providerContext.Err()
		}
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
		if s.post(s.ctx, setupResult{operation: op, provider: provider, err: err, admission: admission}) {
			if admission != nil {
				// The actor may still be processing earlier events. Keep the
				// admission monitor live until setup is accepted or abandoned.
				<-setupCtx.Done()
			}
		} else if provider != nil {
			provider.close()
		}
	})
}

func (s *voiceService) setupFinished(e setupResult) {
	if s.operation != e.operation {
		if e.provider != nil {
			s.launch(e.provider.close)
		}
		return
	}
	op := e.operation
	if op.briefing != nil && !op.briefing.current(s) {
		op.provider = e.provider
		s.end()
		return
	}
	if e.admission != nil && e.admission.Err() != nil {
		e.err = e.admission.Err()
	}

	if e.err != nil || e.provider == nil || setupExpiredAt(op.setupCtx, time.Now()) {
		op.provider = e.provider
		s.setupFailed(op, e.err)
		return
	}
	op.stopSetup()
	op.setupCtx, op.stopSetup = nil, nil
	op.provider = e.provider
	s.state = op.state
	if s.current == op.origin {
		op.origin.timedOutInstructor = nil
	}
	op.writes = make(chan providerAction, providerQueueSize)
	s.launch(func() { s.writeProvider(op, e.provider) })
	s.launch(func() {
		err := e.provider.run(op.ctx, s.forwarder(op))
		if err != nil && op.ctx.Err() == nil {
			s.post(op.ctx, providerFailure{operation: op})
		}
	})
	if op.briefing != nil {
		s.setupStatus(op, s.current, "ok", "connected")
		s.beginHostedBriefing(op)
	} else {
		s.setupStatus(op, s.current, "ok", "operation_started")
	}
}

func setupExpiredAt(ctx context.Context, now time.Time) bool {
	deadline, bounded := ctx.Deadline()
	return ctx.Err() != nil || (bounded && !now.Before(deadline))
}

func (s *voiceService) setupFailed(op *voiceOperation, cause error) {
	defer s.retireFailedDrivenActivity()
	p := s.current
	reason := ""
	if s.config.credentialDiagnostics && s.operationMode() == "dcs" && s.config.dcs != nil && s.config.lifecycle == nil &&
		p != nil && p == op.origin && p.hello && !setupExpiredAt(op.setupCtx, time.Now()) {
		switch {
		case errors.Is(cause, errOpenAIAuthRequired):
			reason = "openai_auth_required"
		case errors.Is(cause, errGrokKeyRequired):
			reason = "grok_key_required"
		}
	}
	s.end()
	if reason != "" {
		// This diagnosis belongs only to the Start reply. The session is still
		// idle, so no status broadcast or replacement attachment inherits it.
		if err := p.reply(op.start, "not_ready", reason); err != nil {
			s.detach(p)
		}
		return
	}
	s.setupStatus(op, p, "not_ready", "provider_unavailable")
}

func (s *voiceService) setupStatus(op *voiceOperation, p *voiceAttachment, result, reason string) {
	if p == nil || !p.hello {
		return
	}
	var err error
	if op.briefing != nil {
		if p != op.origin {
			return
		}
		err = p.status(reason)
		if err == nil {
			op.pendingRoleStart = false
		}
	} else if p == op.origin {
		err = p.reply(op.start, result, reason)
		if err == nil {
			op.pendingRoleStart = false
			err = p.status(reason)
		}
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
	op := s.operation
	if op != nil {
		if p := s.current; p != nil && p.epoch != nil {
			// Other attachments and earlier epochs have already been retired.
			p.epoch.revoked.claimMu.Lock()
			op.programRetired.Store(true)
			p.epoch.revoked.claimMu.Unlock()
		} else {
			op.programRetired.Store(true)
		}
	}
	s.programRequest = nil
	s.finishGeneration()
	s.finishInput()
	s.retirePilot()
	if p := s.current; p != nil {
		p.rejectedHealthRequests = nil
		p.retireAfterBusy = nil
		p.delivery = nil
	}
	s.training.retire(op)
	if s.activities.selection.kind != activityFlightTraining {
		s.training.activity = nil
	}
	s.operation = nil
	s.state = conversation{}
	if op == nil {
		return
	}
	op.discardTrainingDraft()
	if c := op.interrupt.current; c != nil && c.stopTimer != nil {
		c.stopTimer()
	}
	s.stopRoleTimer(op)
	if op.stopSetup != nil {
		op.stopSetup()
	}
	for _, timer := range op.realTimers {
		timer.Stop()
	}
	op.realTimers = nil
	op.cancel()
	if op.provider != nil {
		s.launch(op.provider.close)
	}
	if op.role != nil {
		s.launch(op.role.Close)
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
		if s.trainingCapture(op) && (!s.input.trainingAudible || s.input.trainingBytes < 4800) {
			if err := p.reply(c, "not_ready", "provider_input_failed"); err != nil {
				return err
			}
			s.discardStaging(s.input)
			return nil
		}
		s.input.reply = &c
		s.queueTransition(providerCommit)
		return nil
	}
	s.nextToken++
	g := s.reserveGeneration(s.nextToken, p)
	g.reply = &c
	g.clientTurn = s.clientActivityTurn(p)
	if g.clientTurn != nil {
		s.submitDeterministicActivity(op, g, pcm)
	} else {
		s.submitDeterministicReply(op, g, pcm)
	}
	return nil
}

func (s *voiceService) submitDeterministicReply(op *voiceOperation, g *generation, pcm []byte) {
	s.launch(func() {
		if err := s.config.immediate.create(op.ctx, g.token, pcm, s.forwarder(op)); err != nil && op.ctx.Err() == nil {
			s.post(op.ctx, providerFailure{op, g.token})
		}
	})
}

func (s *voiceService) deadline(duration time.Duration) (<-chan time.Time, func()) {
	if s.config.deadline != nil {
		return s.config.deadline()
	}
	t := time.NewTimer(duration)
	return t.C, func() { t.Stop() }
}

func (s *voiceService) reserveGeneration(token uint64, p *voiceAttachment) *generation {
	timeout := generationTimeout
	if s.operationMode() == "training" {
		timeout = 60 * time.Second
	}
	done, stop := s.deadline(timeout)
	g := &generation{token: token, origin: p, epoch: p.epoch, deadline: done, stop: stop}
	s.bindActivityGeneration(g, p)
	if s.config.immediate == nil && !s.config.respondsOnCommit {
		g.createDispatch = &providerDispatch{}
	}
	s.generation = g
	return g
}

func (s *voiceService) admitInput(p *voiceAttachment, c command) {
	s.dropSavedRefresh()
	s.retirePilot()
	s.nextToken++
	routing, _ := c.data["context"].(map[string]any)
	s.input = &inputLease{token: s.nextToken, utterance: c.num("utterance_id"), origin: p, epoch: p.epoch, routing: routing}
	if s.operationMode() == "general" {
		s.input.memory = s.config.memory.Snapshot()
	}
	waiting := s.operation.interrupt.waiting
	if waiting != nil && waiting.origin == p && waiting.command.num("request_id") == c.num("request_id") {
		s.input.dcsStart = waiting.dcsStart
		s.input.sharedFlightStart = waiting.sharedFlightStart
	} else {
		if current := s.operation.dcsCurrent; current != nil && current.usable() {
			s.input.dcsStart = current
		}
		if p.shared {
			s.input.sharedFlightStart = s.selectedFlightBinding()
		}
	}
	if p.shared {
		if current := s.selectedFlightBinding(); current != nil {
			s.operation.observeSharedFlight(current)
		}
	}
	if r := s.programRequest; r != nil && r.armed && p == r.origin && p.epoch == r.epoch {
		if r.clarification != nil && !s.savedProgramClarificationCurrent(r) {
			s.programRequest = nil
			return
		}
		s.input.programReply = r
	}
}

func (s *voiceService) trainingCapture(op *voiceOperation) bool {
	a := s.activities.client
	return usesTrainingInput(op.provider) || a != nil && a.definition.driven && a.incarnation != ""
}

func (s *voiceService) stageInput(pcm []byte) {
	in := s.input
	if s.trainingCapture(s.operation) {
		in.trainingBytes += len(pcm)
		for i := 0; i+1 < len(pcm); i += 2 {
			sample := int16(binary.LittleEndian.Uint16(pcm[i:]))
			if sample > 32 || sample < -32 {
				in.trainingAudible = true
				break
			}
		}
	}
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
	if kind == providerCommit {
		in.clientTurn = s.clientActivityTurn(in.origin)
	}
	if kind == providerCommit && in.origin.shared && in.clientTurn == nil {
		dcs = s.publicationTurnForFlight(in.origin, in.sharedFlightStart)
		if dcs != nil {
			dcs.missionVersion = s.operation.dcsMissionVersion
			dcs.missionEpoch = s.operation.dcsMissionEpoch
		}
		in.dcs = dcs
	} else if kind == providerCommit && s.config.dcs != nil && s.operation.hostedTraining == nil {
		ctx, cancel := context.WithCancel(s.operation.ctx)
		attachment, _ := in.origin.conn.(*integrationDCSConn)
		dcs = &dcsTurn{
			route: s.config.dcs, ctx: ctx, cancelCtx: cancel, routing: in.routing, prompts: s.state.prompts,
			actions: s.operation.dcsActions && in.origin.dcsActions, attachment: attachment,
			// Commit-driven direct turns settle unsupported proposals through the Core catalog handler.
			deferDirectBind: s.config.respondsOnCommit,
		}
		op := s.operation
		dcs.observeContext = func(current *coreContext) {
			s.post(op.ctx, dcsContextUpdate{operation: op, current: current})
		}
		if in.origin.manualAuthenticated && s.operation.origin == in.origin {
			dcs.manualAuthority = in.origin.manualAuthority
		}
		if current := s.operation.dcsCurrent; in.dcsStart != nil && current != nil && current.usable() && in.dcsStart.Binding.matches(current.Binding) {
			dcs.baseline.Store(in.dcsStart)
			dcs.admitted = in.dcsStart
		}
		dcs.missionVersion = s.operation.dcsMissionVersion
		dcs.missionEpoch = s.operation.dcsMissionEpoch
		in.dcs = dcs
	}
	if kind == providerCommit && dcs == nil && in.clientTurn == nil {
		if provider, ok := s.operation.provider.(*realtimeProvider); ok && provider.grok && s.operationMode() == "general" {
			ctx, cancel := context.WithCancel(s.operation.ctx)
			dcs = &dcsTurn{ctx: ctx, cancelCtx: cancel, prompts: s.state.prompts, commonOnly: true, catalog: &publicationTurn{
				byName: make(map[string]*publishedTool), generalActivity: true,
			}, relayTools: []object{}}
			in.dcs = dcs
		}
	}
	route := dcs.providerRoute()
	if in.clientTurn != nil {
		route = in.clientTurn
	}
	// Commit-driven providers receive the admitted turn's tools before input is released.
	s.operation.writes <- providerAction{
		providerActionID: id, dispatch: in.transitionDispatch, cutoff: in.cutoff, route: route,
		timerTools: dcs != nil && s.config.respondsOnCommit,
	}
}

func (s *voiceService) finishInput() {
	if in := s.input; in != nil {
		if in.clientTurn != nil {
			in.clientTurn.cancel()
		}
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
	if op := s.operation; op != nil && op.draft != nil && op.draft.turn == in.token {
		if !s.retireTrainingDraft(op) {
			return
		}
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
	if op := s.operation; op != nil && op.draft != nil && op.draft.turn == in.token {
		if !s.retireTrainingDraft(op) {
			return
		}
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
			dcs, _ := action.route.(*dcsTurn)
			if action.tool != nil && dcs != nil && dcs.actionAuthorityRevoked() {
				return
			}
			err := stream.writeAction(op.ctx, action)
			var withdrawal dcsWriterContextChange
			if errors.As(err, &withdrawal) {
				var rejected *coreBinding
				if dcs != nil && dcs.admitted != nil {
					binding := dcs.admitted.Binding
					rejected = &binding
				}
				s.post(op.ctx, dcsWriterWithdrawal{operation: op, turn: id.turn, current: withdrawal.current, rejected: rejected, withdrawn: withdrawal.withdrawn})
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
	if id.kind == providerProgramReceipt {
		if action.rioResult != nil {
			return validRealtimeID(action.rioResult.callID)
		}
		return validRealtimeID(action.programReceipt)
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
	dcs, clientTurn := in.dcs, in.clientTurn
	in.dcs, in.clientTurn = nil, nil
	s.finishInput()
	p := in.origin
	var g *generation
	if s.config.respondsOnCommit {
		// This commit can generate a reply even if the client has detached.
		// Retain the original delivery epoch so the reply can be cancelled.
		g = s.reserveGeneration(in.token, p)
		g.epoch = in.epoch
		g.clientTurn = clientTurn
	}
	if s.current != p || p.epoch != in.epoch || !p.ready || in.reply == nil || dcs != nil && dcs.ctx.Err() != nil {
		if g != nil {
			g.retired = true
		}
		if clientTurn != nil {
			clientTurn.cancel()
		}
		if dcs != nil {
			dcs.retire()
			if !dcs.commonOnly {
				s.rememberRetiredDCSItem(f.item)
			}
		}
		return
	}
	if err := p.reply(*in.reply, "ok", "output_active"); err != nil {
		if clientTurn != nil {
			clientTurn.cancel()
		}
		if dcs != nil {
			dcs.retire()
			if !dcs.commonOnly {
				s.rememberRetiredDCSItem(f.item)
			}
		}
		s.detach(p)
		return
	}
	if g == nil {
		g = s.reserveGeneration(in.token, p)
	}
	if dcs != nil && dcs.catalog != nil {
		g.activityBound = true
		g.activityRevision, g.activityCore, g.activityPublication = dcs.catalog.revision, dcs.catalog.core, dcs.catalog.publication
	}
	g.dcs = dcs
	g.clientTurn = clientTurn
	g.programReply = in.programReply
	if g.programReply != nil {
		g.stop()
		g.deadline, g.stop = s.deadline(5 * time.Second)
	}
	if dcs != nil && !dcs.commonOnly {
		g.dcsInputItem = f.item
	}
	op := s.operation
	pilot := &pilotTurn{origin: p, epoch: in.epoch, delivery: &deliveryEpoch{}, item: f.item}
	s.pilot = pilot
	if text, ok := in.provisional[f.item]; ok {
		s.receivePilotFinal(providerFact{item: f.item, text: text, reliableASR: in.provisionalASR[f.item]})
	}
	// A queued final can detach the peer and end its Training operation.
	if op == nil || s.operation != op || s.current != p || p.epoch != in.epoch ||
		s.generation != g || g.retired || s.pilot != pilot || g.createDispatch == nil {
		return
	}
	if g.clientTurn != nil && g.clientTurn.activity.definition.driven {
		return // The owner handles the committed turn after the final transcript.
	}
	if !usesTrainingInput(op.provider) {
		if in.programReply != nil {
			return // Confirmation turns never request a model response.
		}
		action := providerAction{providerActionID: providerActionID{kind: providerCreate, turn: in.token}, dispatch: g.createDispatch, route: g.dcs.providerRoute()}
		if g.clientTurn != nil {
			action.route = g.clientTurn
			op.writes <- action
			return
		}
		if realtime, ok := op.provider.(*realtimeProvider); ok && !realtime.grok && s.operationMode() == "general" && p.capabilityAccess() {
			g.clock = p.deviceClock()
			if g.clock.publication != nil {
				action.clockTool = deviceClockTool
				if p.activityAccess() && (g.activityCore == nil || g.activityCore.mission == nil) {
					action.clockTool = deviceClockFallbackTool
				}
			}
			if p.programAccess() {
				g.refreshProviders = s.refreshProviders()
				action.programTool, g.programChoices = s.programTool()
			}
		}
		if realtime, ok := op.provider.(*realtimeProvider); ok && !realtime.grok {
			mode := s.operationMode()
			action.timerTools = mode == "general" || mode == "dcs"
		}
		if realtime, ok := op.provider.(*realtimeProvider); ok && !realtime.grok && p.activityAccess() &&
			p.capabilityEnrollment.active() && s.operationMode() == "general" {
			action.rioTools = rioModuleConversationTools
			if s.config.hostedTraining != nil {
				action.rioTools = rioConversationTools
			}
			if action.route == nil {
				action.instructions = kikiapp.WithPersonalPreferences(kikiapp.PersonalInstructions, s.state.prompts)
			}
		}
		if action.route == nil && in.memory.Revision != "" {
			if action.instructions == "" {
				action.instructions = kikiapp.WithPersonalPreferences(kikiapp.PersonalInstructions, s.state.prompts)
			}
			action.instructions += externalReplyDetail(in.memory.Detail)
			s.config.memory.Observe(in.memory)
		}
		op.writes <- action
	}
}

func (s *voiceService) rememberRetiredDCSItem(item string) {
	if s.generation != nil && s.generation.dcs != nil && s.generation.dcs.commonOnly {
		return
	}
	if item != "" && s.operation != nil {
		if provider, ok := s.operation.provider.(interface{ rememberDCSHistory(string) }); ok {
			provider.rememberDCSHistory(item)
		}
	}
}

func (g *generation) outputHistory(op *voiceOperation, items []string) *dcsOutputHistory {
	owner := dcsOutputOwner{operation: op, peer: g.origin, epoch: g.epoch}
	actionSent := g.dcs.dispatch.started() || g.dcs.catalog != nil && g.publishedActionSettled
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
		if r.delivery.complete.Load() && r.delivery.coreRelaySpeech == (coreRelayReadSpeech{}) {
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
	if op := s.operation; op != nil {
		if usesTrainingInput(op.provider) && strings.TrimSpace(f.text) == "" {
			return
		}
		if published, retained := op.handoffPilotFinals[f.item]; retained {
			if !published && op.sharedID == s.shared.id {
				op.handoffPilotFinals[f.item] = true
				s.publishSharedRecord(object{"type": "transcript", "operation_id": op.state.id, "speaker": "pilot", "text": f.text, "final": true})
			}
			return
		}
	}
	if in := s.input; in != nil {
		if in.transition == providerCommit && in.transitionDispatch.started() && s.current == in.origin && in.origin.epoch == in.epoch && in.origin.ready {
			const maxProvisionalItems = 8
			if in.provisional == nil {
				in.provisional = make(map[string]string)
			}
			if _, exists := in.provisional[f.item]; !exists && len(in.provisional) < maxProvisionalItems {
				in.provisional[f.item] = f.text
				if f.reliableASR {
					if in.provisionalASR == nil {
						in.provisionalASR = make(map[string]bool)
					}
					in.provisionalASR[f.item] = true
				}
			}
		}
		return
	}
	pilot := s.pilot
	if pilot == nil || pilot.item != f.item || pilot.published || s.current != pilot.origin || pilot.origin.epoch != pilot.epoch {
		return
	}
	pilot.published = true
	pilot.text = f.text
	pilot.reliableASR = f.reliableASR
	m := object{"type": "transcript", "operation_id": pilot.origin.id(), "speaker": "pilot", "text": f.text, "final": true}
	if g := s.generation; g != nil && g.origin == pilot.origin && g.epoch == pilot.epoch && g.programReply != nil {
		reply := g.programReply
		clarifying := reply.clarification != nil
		if clarifying || !f.reliableASR || !startsSpokenProgram(f.text) {
			s.publishSharedRecord(m)
			// Delivering the transcript can detach the origin. Shared history
			// is for display; only the still-current reply can authorize work.
			if s.current != pilot.origin || pilot.origin.epoch != pilot.epoch || s.pilot != pilot ||
				s.generation != g || g.retired || g.programReply != reply {
				return
			}
			if clarifying {
				s.interpretSavedProgramClarification(g, pilot)
			} else {
				command, _ := reply.selection.definition["id"].(string)
				s.answerSavedProgram(g, classifySavedProgramReply(f.text, f.reliableASR, command))
			}
			return
		}
		// A new explicit request replaces rather than approves the read-back.
		s.programRequest, g.programReply = nil, nil
		g.programReplaced = true
		g.stop()
		g.deadline, g.stop = s.deadline(generationTimeout)
		tool, choices := s.programTool()
		g.refreshProviders = s.refreshProviders()
		g.programChoices = choices
		s.operation.writes <- providerAction{
			providerActionID: providerActionID{kind: providerCreate, turn: g.token},
			dispatch:         g.createDispatch, programTool: tool,
		}
	}
	if !pilot.origin.shared {
		if err := pilot.origin.enqueue(deliveryItem{message: m, epoch: pilot.epoch, turn: pilot.delivery}); err != nil {
			s.detach(pilot.origin)
		}
	}
	s.publishSharedRecord(m)
	if s.current != pilot.origin {
		return
	}
	if g := s.generation; g != nil && g.deviceRead != nil {
		s.resumeDeviceRead(g)
		return
	}
	if g := s.generation; g != nil && g.programProposal != nil {
		s.proposeSavedProgram(g, g.programProposal)
		return
	}
	if s.ownerTurnFinal(s.generation, f.text) {
		return
	}
	receiver, receivesFinal := s.operation.provider.(trainingFinalReceiver)
	provider, training := s.operation.provider.(*trainingProvider)
	if training || receivesFinal {
		op := s.operation
		g := s.generation
		if g == nil {
			s.lose()
			return
		}
		if g.epoch == pilot.epoch && !g.retired && s.endHostedTrainingByVoice(op, pilot.origin, f.text) {
			return
		}
		if training {
			state := s.training.current(op)
			if state == nil {
				s.lose()
				return
			}
			final := state.input(op, pilot.origin, pilot.epoch, g.token, f.item, f.text)
			state.startAssessment(provider, final)
			if op.directorRecovering {
				op.pendingFinal = &final
				return
			}
			if draft := op.draft; draft != nil {
				if draft.turn == g.token && draft.epoch == pilot.epoch && draft.item == f.item && normalizedTrainingDraft(draft.text) == normalizedTrainingDraft(f.text) {
					draft.final = &final
					s.finishTrainingDraft(op)
					return
				}
				op.pendingFinal = &final
				s.retireTrainingDraft(op)
				return
			}
			s.sendTrainingInput(provider, final)
			return
		}
		if !receiver.acceptTrainingFinal(op, pilot.origin, pilot.epoch, g.token, f.item, f.text) {
			s.lose()
		}
	}
}

func (s *voiceService) sendTrainingInput(provider *trainingProvider, input trainingInput) {
	if !provider.acceptTrainingInput(input) {
		s.lose()
		return
	}
	s.generation.trainingDirectorPending = true
}

type trainingDraftReceiver interface {
	acceptTrainingDraft(*voiceOperation, *voiceAttachment, *deliveryEpoch, uint64, string, string) bool
}

func completeTrainingPartial(text string) bool {
	normalized := strings.ToLower(strings.Join(strings.Fields(text), " "))
	if normalized == "begin the drill" || normalized == "start the drill" || normalized == "begin drill" || normalized == "start drill" {
		return true
	}
	return len(strings.Fields(normalized)) >= 5 && (strings.HasSuffix(normalized, ".") || strings.HasSuffix(normalized, "?") || strings.HasSuffix(normalized, "!") || strings.HasSuffix(normalized, "ready for departure") || strings.HasSuffix(normalized, "ready for takeoff") || strings.HasSuffix(normalized, "ready to depart"))
}

func (s *voiceService) receivePilotPartial(f providerFact) {
	in := s.input
	op := s.operation
	if in == nil || op == nil || in.transition != 0 || !in.trainingAudible || f.action.kind != providerAppend || f.action.turn != in.token || s.current != in.origin || in.origin.epoch != in.epoch || !in.origin.ready || !validRealtimeID(f.item) {
		return
	}
	if in.partialItem != "" && in.partialItem != f.item {
		return
	}
	if len(in.partialText)+len(f.text) > 16000 {
		if op.draft != nil && op.draft.turn == in.token {
			if !s.retireTrainingDraft(op) {
				return
			}
		}
		in.partialItem = ""
		in.partialText = ""
		in.draftStarted = true
		return
	}
	in.partialItem = f.item
	in.partialText += f.text
	if in.draftStarted && op.draft != nil && op.draft.turn == in.token && normalizedTrainingDraft(in.partialText) != normalizedTrainingDraft(op.draft.text) {
		s.retireTrainingDraft(op)
		return
	}
	if in.draftStarted || !completeTrainingPartial(in.partialText) {
		return
	}
	receiver, receivesDraft := op.provider.(trainingDraftReceiver)
	provider, training := op.provider.(*trainingProvider)
	if !training && !receivesDraft {
		return
	}
	in.draftStarted = true
	op.draft = &trainingDraftState{turn: in.token, item: in.partialItem, text: in.partialText, epoch: in.epoch, fence: &atomic.Bool{}}
	var accepted bool
	if training {
		if state := s.training.current(op); state != nil {
			draft := state.input(op, in.origin, in.epoch, in.token, in.partialItem, in.partialText)
			draft.Draft, draft.DraftFence = true, op.draft.fence
			accepted = provider.acceptTrainingInput(draft)
		}
	} else {
		accepted = receiver.acceptTrainingDraft(op, in.origin, in.epoch, in.token, in.partialItem, in.partialText)
	}
	if !accepted {
		op.draft = nil
	}
}
func (s *voiceService) finishGeneration() {
	if s.generation != nil {
		if s.generation.clientTurn != nil {
			s.generation.clientTurn.cancel()
		}
		if s.generation.dcs != nil {
			s.generation.dcs.retire()
		}
		if s.generation.deviceReadTimer != nil {
			s.generation.deviceReadTimer.Stop()
		}
		if s.generation.cancelRole != nil {
			s.generation.cancelRole()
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

func (s *voiceService) lose() { s.loseReason("provider_lost") }

func (s *voiceService) trainingDirection(result *trainingDirectorResult) {
	if result == nil {
		return
	}
	in := result.input
	op, p, g := s.operation, s.current, s.generation
	if op == nil || op != in.Operation || p == nil || p != in.Peer || p.epoch != in.Epoch || in.Epoch.revoked.Load() || g == nil || g.origin != p || g.epoch != in.Epoch || g.token != in.Turn || s.pilot == nil || s.pilot.item != in.Item || !s.pilot.published {
		return
	}
	g.trainingDirectorPending = false
	if op.roleBusy {
		copy := *result
		op.deferredDirection = &copy
		return
	}
	state := s.training.current(op)
	if state == nil {
		return
	}
	d := result.direction
	reservation, ok := state.direct(in, d)
	if !ok {
		s.lose()
		return
	}
	if d.Speaker == trainingInstructor {
		s.sendTrainingInstructor(op, g, state, reservation, d, in.Text)
		return
	}
	s.finishGeneration()
	s.startRole(roleCue{operationID: op.state.id, epoch: p.epochID, phrase: d.Dialogue, slow: d.Slow})
	if s.generation == nil || !s.generation.role {
		s.lose()
		return
	}
	s.generation.trainingReservation = &reservation
}

func (p *voiceAttachment) consumeTimedOutInstructor(c command) bool {
	r := p.timedOutInstructor
	if r == nil || c.kind != "playback" || c.data["operation_id"] != r.operation || c.data["state"] != "complete" || c.num("output_id") != r.output || c.num("played_samples") != r.samples {
		return false
	}
	p.timedOutInstructor = nil
	return true
}

func (s *voiceService) loseTrainingTimeout() {
	s.rememberTimedOutInstructor()
	s.loseReason(s.trainingTimeoutReason())
}

func (s *voiceService) rememberTimedOutInstructor() {
	if p, op := s.current, s.operation; p != nil && op != nil && op.roleDeadlineInstructor && p.delivery != nil && p.delivery.instructor && p.output != 0 {
		d := p.delivery
		d.frames.Lock()
		if d.terminalClaimed || d.complete.Load() {
			p.timedOutInstructor = &playbackReceipt{operation: op.state.id, output: p.output, samples: p.outputSamples}
		}
		// Serialize retirement against the terminal writer claim.
		p.epoch.revoked.Store(true)
		d.frames.Unlock()
	}
}

func (s *voiceService) loseWithReason(reason string) { s.loseReason(reason) }

func (s *voiceService) loseReason(reason string) {
	if s.operation != nil {
		defer s.retireFailedDrivenActivity()
	}
	if op := s.operation; op != nil && op.provider == nil {
		p := s.current
		s.end()
		s.setupStatus(op, p, "not_ready", reason)
		return
	}
	initialBriefing := s.operation != nil && s.operation.briefing != nil
	if op := s.operation; op != nil {
		op.discardTrainingDraft()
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
		staged := p.delivery.activityOutput != nil
		if initialBriefing || staged {
			p.rememberEndedPlayback()
		}
		abort := object{"type": "output_abort", "operation_id": p.id(), "output_id": p.output, "reason": reason}
		if p.enqueue(deliveryItem{message: abort, abort: p.delivery, abortAfterDone: staged}) != nil {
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
	if s.operation != nil {
		if _, training := s.operation.provider.(*trainingProvider); training {
			if f.instructor {
				switch f.kind {
				case factCommitted, factCleared, factInputError, factPilotFinal, factPilotPartial:
					return
				}
			}
			switch f.kind {
			case factCreated, factPCM, factPartDone, factTerminal, factInvalid, factAssistantItem, factHistoryEdited, factHistoryRejected:
				if !f.instructor && (s.generation == nil || !s.generation.role) {
					return
				}
				if f.instructor && f.kind != factHistoryEdited && f.kind != factHistoryRejected && (s.generation == nil || !s.generation.instructor) {
					return
				}
			}
		}
	}
	switch f.kind {
	case factTrainingDirection:
		s.trainingDirection(f.direction)
		return
	case factTrainingRecovered:
		if op := s.operation; op != nil {
			op.directorRecovering = false
			if final := op.pendingFinal; final != nil {
				op.pendingFinal = nil
				if s.current == final.Peer && final.Peer.epoch == final.Epoch && s.generation != nil && s.generation.token == final.Turn {
					if provider, ok := op.provider.(*trainingProvider); ok {
						s.sendTrainingInput(provider, *final)
					} else {
						s.lose()
					}
				}
			}
		}
		return
	case factTrainingDraft:
		if result := f.direction; result != nil && s.operation != nil {
			op := s.operation
			draft := op.draft
			if draft != nil && !draft.fence.Load() && result.input.DraftFence == draft.fence && result.input.Operation == op && result.input.Turn == draft.turn && result.input.Epoch == draft.epoch && result.input.Item == draft.item {
				draft.result = result
				s.finishTrainingDraft(op)
			}
		}
		return
	case factTrainingStream:
		s.startTrainingPreview(f.stream)
		return
	case factTrainingAssessment:
		if state := s.training.current(s.operation); state != nil {
			state.receiveAssessment(s.operation, s.current, f.assessment)
		}
		return
	case factCommitted, factCleared:
		s.acknowledgeInput(f)
		return
	case factInputError:
		s.providerInputError(f.action)
		return
	case factPilotFinal:
		s.receivePilotFinal(f)
		return
	case factPilotPartial:
		s.receivePilotPartial(f)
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
		if !g.retired && g.programReply != nil && g.programReply.clarification != nil {
			s.retrySavedProgramClarification(g)
		} else {
			s.lose()
		}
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
		if f.kind == factEndConversation {
			s.completeRetiredHistory(g, f.part)
			s.finishGeneration()
			return
		}
		if f.kind == factTerminal || f.kind == factDCSTool || f.kind == factDeviceClock || f.kind == factSavedProgram {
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
	if r := g.programReply; r != nil && r.clarification != nil && f.kind != factSavedProgram {
		if f.kind == factTerminal {
			s.retrySavedProgramClarification(g)
		}
		return
	}
	switch f.kind {
	case factSavedProgram:
		if !g.terminal && g.part.item == "" && f.part.item == "" && f.program != nil && (len(g.programChoices) != 0 || len(g.refreshProviders) != 0) {
			if s.pilot != nil && s.pilot.published {
				s.proposeSavedProgram(g, f.program)
			} else {
				g.programProposal = f.program
				g.terminal = true
			}
		} else if !g.terminal {
			s.lose()
		}
		return
	case factEndConversation:
		if g.terminal {
			return
		}
		// End uses the delivered playback state, even if the provider
		// omits already streamed audio from the terminal.
		g.terminal = true
		err := s.revoke(p, true)
		if err == nil {
			p.rememberEndedPlayback()
		}
		s.end()
		p.resetMedia()
		if err != nil || p.status("operation_ended") != nil {
			s.detach(p)
		}
		return
	case factDCSObservationWithdrawn:
		s.withdrawDCSOutput(p)
	case factPCM:
		if g.instructor {
			if _, ok := g.assistantItems[f.part.item]; !ok {
				s.lose()
				return
			}
		}
		if g.terminal || g.donePart.item != "" || (g.part.item != "" && g.part != f.part) || len(f.pcm)/2 > maxID-p.outputSamples {
			s.lose()
			return
		}
		g.part = f.part
		if g.trainingReservation != nil && !g.trainingAudible {
			g.trainingAudible = slices.ContainsFunc(f.pcm, func(b byte) bool { return b != 0 })
		}
		if err := s.outputPCM(p, g, f.pcm); err != nil {
			s.detach(p)
		}
	case factPartDone:
		if g.part.item == "" || g.part != f.part {
			return
		}
		g.donePart = f.part
	case factRioConversationTool:
		if f.tool == nil || g.part.item != "" || g.terminal {
			s.lose()
			return
		}
		s.dispatchRioConversationTool(g, f.tool)
		return
	case factDeviceClock, factDCSTool:
		if f.kind == factDCSTool && g.clientTurn != nil {
			s.admitClientActivityTool(g, f.tool)
			return
		}
		if f.kind == factDeviceClock {
			if g.terminal {
				return
			}
			if g.part.item == "" {
				s.dispatchDeviceClock(g, f.clockCall)
				return
			}
			g.clockPendingCall = f.clockCall
		} else {
			if g.dcs == nil || f.tool == nil || (g.dcsToolUsed &&
				(!g.dcs.allowsFollowupRead(f.tool) || g.dcsToolCount >= maxOwnedReadProposals)) ||
				(g.part.item != "" && g.part != f.part) {
				s.lose()
				return
			}
			g.dcsToolUsed = true
			g.dcsToolCount++
			if g.part.item == "" {
				// The terminal identifies the item but supplies no PCM.
				s.rememberRetiredDCSItem(f.part.item)
				s.dispatchDCSTool(g, f.tool)
				return
			}
			g.dcsPendingCall = f.tool
		}
		fallthrough
	case factTerminal:
		if g.terminal {
			return
		}
		if g.instructor && strings.TrimSpace(f.text) == "" {
			s.lose()
			return
		}
		if f.cancelled || g.part != f.part {
			s.lose()
			return
		}
		if f.part.item == "" {
			if g.programReadBack == s.programRequest {
				s.programRequest = nil
			}
			s.finishGeneration()
			if p.status("response_completed") != nil {
				s.detach(p)
			}
			return
		}
		if p.delivery != nil {
			p.delivery.itemVerified = true
			if g.programReadBack != nil && g.programReadBack == s.programRequest {
				if f.text == g.programReadBack.readBack {
					p.delivery.programReadBack = g.programReadBack
				} else {
					s.programRequest = nil
				}
			}
			if g.instructor {
				p.delivery.trainingText = f.text
			}
		}
		g.terminal, g.terminalPart = true, f.part
		g.dcsTerminalItems = f.terminalIDs
		g.finalTranscript = f.text
	}
	if s.current == p && g.terminal && !g.completionSent && g.donePart == g.terminalPart {
		if g.trainingReservation != nil && !g.trainingAudible {
			s.loseReason(s.trainingTimeoutReason())
			return
		}
		g.completionSent = true
		if g.dcs != nil && p.delivery != nil {
			p.delivery.dcsHistory = g.outputHistory(s.operation, g.dcsTerminalItems)
		}
		completion := deliveryItem{
			epoch: g.epoch, completed: p.delivery,
			message: object{"type": "output_done", "operation_id": p.id(), "output_id": p.output, "final_samples": p.outputSamples},
		}
		if d := p.delivery; g.programReadBack == nil && g.finalTranscript != "" && p.ready && p.output != 0 &&
			d != nil && d.token == g.token && d.response == g.response && d.part == g.terminalPart {
			completion.transcript = object{"type": "transcript", "operation_id": p.id(),
				"speaker": "rio", "text": g.finalTranscript, "final": true}
			if g.role {
				completion.transcript["role"] = "tower"
			} else if g.instructor {
				completion.transcript["role"] = "instructor"
			}
		}
		// Shared peers display the ordered record, while the existing media
		// queue still delivers completion independently.
		transcript := completion.transcript
		if p.shared {
			completion.transcript = nil
		}
		if err := p.enqueue(completion); err != nil {
			s.detach(p)
		} else if observe := s.config.observeOutputCompletion; observe != nil {
			observe(p.delivery)
		}
		if transcript != nil {
			s.publishSharedRecord(transcript)
		}
		if !g.hasPendingTool() {
			s.finishGeneration()
		}
	}
}

func (s *voiceService) dispatchDCSTool(g *generation, call *dcsToolCall) {
	if !call.readOnly() {
		g.dcsActionItem = call.ItemID
	}
	g.response = ""
	g.createDispatch = &providerDispatch{}
	op := s.operation
	reserved := call.Name == "execute_comm" || call.Name == "execute_checklist" || call.Name == "execute_jester" ||
		call.Name == "start_mission_timer" || call.Name == "cancel_mission_timer"
	if call.publicationTool != nil {
		reserved = !call.readOnly()
	}
	s.expireOutcomes(time.Now())
	if reserved && s.pendingOutcomes+len(s.outcomes) >= maxDCSOutcomes {
		s.operation.writes <- providerAction{
			providerActionID: providerActionID{kind: providerCreate, turn: g.token},
			dispatch:         g.createDispatch, route: g.dcs.providerRoute(), tool: call, toolResult: dcsOutcome("rejected", "outcomes_capacity"),
		}
		return
	}
	if reserved {
		s.pendingOutcomes++
	}
	if call.timerName() == "start_mission_timer" {
		if op.pendingTimerStarts == nil {
			op.pendingTimerStarts = make(map[*dcsToolCall]bool)
		}
		op.pendingTimerStarts[call] = true
	}
	if g.activityBound {
		s.dispatchPublishedTool(g, op, call, reserved)
		return
	}
	s.launch(func() {
		result := g.dcs.handle(s.ctx, *call)
		s.post(s.ctx, dcsToolResult{operation: op, generation: g, call: call, result: result, reserved: reserved})
	})
}

func (s *voiceService) resumeToolAfterAudio(p *voiceAttachment) {
	g := s.generation
	if g == nil || g.origin != p || g.epoch != p.epoch || !g.hasPendingTool() {
		return
	}
	// The continuation owns a new output. Wait for the previous output to drain
	// so its response and part remain available for interruption and retirement.
	call := g.dcsPendingCall
	clockCall := g.clockPendingCall
	g.dcsPendingCall = nil
	g.clockPendingCall = ""
	// The pilot item belongs to the discussion already heard in the first output.
	g.dcsInputItem = ""
	g.part, g.donePart, g.terminalPart = assistantPart{}, assistantPart{}, assistantPart{}
	g.completionSent = false
	g.terminal, g.dcsTerminalItems, g.finalTranscript = false, nil, ""
	p.delivery = nil
	if call != nil {
		s.dispatchDCSTool(g, call)
	} else {
		s.dispatchDeviceClock(g, clockCall)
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
		if p.enqueue(deliveryItem{message: abort, abort: p.delivery, abortAfterDone: p.delivery.coreRelaySpeech != (coreRelayReadSpeech{}) || p.delivery.dcsHistory != nil}) != nil {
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
		p.delivery = &deliveryState{role: g.role, instructor: g.instructor, roleEpoch: g.epoch, token: g.token,
			response: g.response, part: g.part, itemVerified: verified, coreRelaySpeech: g.coreRelaySpeech, relayProofs: g.relayProofs}
		if g.clientTurn != nil {
			p.delivery.clientActivity = g.clientTurn.activity
			p.delivery.activityOutput = g.activityOutput
		}
		if g.trainingReservation != nil {
			state := s.training.current(s.operation)
			if state == nil {
				return errWire
			}
			r, ok := state.bind(*g.trainingReservation, p, g.epoch)
			if !ok {
				return errWire
			}
			p.delivery.trainingReservation = &r
			p.delivery.trainingText = g.roleText
		}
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

// startRole accepts a caller-authorized cue on the serialized service owner.
// The caller owns current-turn authorization; this checks operation and epoch.
func (s *voiceService) startRole(cue roleCue) {
	op, p := s.operation, s.current
	if !utf8.ValidString(cue.phrase) || strings.TrimSpace(cue.phrase) == "" || utf8.RuneCountInString(cue.phrase) > 1600 {
		return
	}
	if op == nil || cue.operationID != op.state.id || p == nil || cue.epoch != p.epochID || op.role == nil || op.provider == nil || !p.ready {
		return
	}
	if op.roleBusy {
		if op.pendingRole == nil {
			op.pendingRole = &cue
			op.pendingEpoch = p.epoch
		}
		return
	}
	if p.output != 0 || p.input != 0 || s.input != nil || s.admissionBlocked() {
		return
	}
	s.nextToken++
	g := s.reserveGeneration(s.nextToken, p)
	g.role = true
	g.roleText = cue.phrase
	s.startTrainingDeadline(g, op)
	op.roleBusy = true
	ctx, cancel := context.WithCancel(op.ctx)
	g.cancelRole = cancel
	s.launch(func() {
		pcm, err := op.role.Synthesize(ctx, cue.phrase, cue.slow)
		if len(pcm) == 0 || len(pcm)%2 != 0 || len(pcm) > maxRolePCM {
			pcm = nil
			err = errTrainingVoice
		} else {
			pcm = bytes.Clone(pcm)
		}
		s.post(s.ctx, roleResult{op: op, generation: g, pcm: pcm, err: err})
	})
}

func (s *voiceService) startTrainingDeadline(g *generation, op *voiceOperation) {
	op.roleDeadlineInstructor = g.instructor
	now := time.Now
	if s.config.roleNow != nil {
		now = s.config.roleNow
	}
	op.roleCutoff = now().Add(60 * time.Second)
	if s.config.roleTimer != nil {
		op.roleDeadline, op.stopRoleDeadline = s.config.roleTimer(60 * time.Second)
	} else {
		timer := time.NewTimer(60 * time.Second)
		op.roleDeadline, op.stopRoleDeadline = timer.C, func() { timer.Stop() }
	}
}

func (s *voiceService) roleFinished(result roleResult) {
	g := result.generation
	op := result.op
	op.roleBusy = false

	if s.operation != result.op || s.generation != g || g.epoch.revoked.Load() {
		s.resumeDeferredTrainingDirection(op)
		return
	}
	if s.roleTimedOut() {
		s.loseReason("training_voice_unavailable")
		return
	}
	if result.err != nil || len(result.pcm) == 0 || len(result.pcm)%2 != 0 || len(result.pcm) > maxRolePCM {
		s.loseReason("training_voice_unavailable")
		return
	}
	part := assistantPart{item: "training-role"}
	for _, fact := range []providerFact{
		{kind: factCreated, token: g.token, response: "training-role"},
		{kind: factPCM, token: g.token, response: "training-role", part: part, pcm: result.pcm},
		{kind: factPartDone, token: g.token, response: "training-role", part: part},
		{kind: factTerminal, token: g.token, response: "training-role", part: part, text: g.roleText},
	} {
		s.onProvider(fact)
	}
}

func (s *voiceService) positiveDrain(p *voiceAttachment) {
	d := p.delivery
	// The read or writer-final owner event checks the deadline before committing
	// either scene credit or transport completion.
	if p != s.current || d == nil || (!d.role && !d.instructor) || !d.complete.Load() || p.output == 0 || p.played != p.outputSamples || p.epoch != d.roleEpoch || p.epoch.revoked.Load() {
		return
	}
	d.frames.Lock()
	sent := d.sent
	d.frames.Unlock()
	if sent == p.outputSamples {
		if d.trainingReservation != nil {
			r := *d.trainingReservation
			evidence := voiceruntime.Playback{Complete: true, Verified: d.itemVerified, Samples: p.played, ExpectedSamples: sent}
			if !s.training.played(s.operation, p, d.roleEpoch, r, evidence, d.trainingText) {
				s.lose()
				return
			}
			d.trainingReservation = nil
			if op := s.operation; op != nil && op.briefing != nil && r.Action == trainingBrief &&
				op.briefing.turn == r.ID.Turn && op.briefing.current(s) {
				op.briefing = nil
			}
		}
		if s.operation != nil {
			s.stopRoleTimer(s.operation)
		}
		if s.config.roleDrained != nil {
			s.config.roleDrained(d)
		}
	}
}

// ServeOpenAITraining selects the dedicated Training composer.
func ServeOpenAITraining(ctx context.Context, ln net.Listener, authPath string) error {
	transport := personalHTTPTransport()
	defer transport.CloseIdleConnections()
	setup := newPersonalSetup(authPath, readPlatformPersonalSource, transport, time.Now)
	config := setup.trainingService(openTrainingRoleVoice)
	config.waitRole = trainingRoleDrainWait()
	return serveVoice(ctx, ln, config)
}

func (s personalSetup) trainingService(open func(context.Context) (trainingRoleVoice, error)) serviceConfig {
	return trainingServiceConfig(s.connectTrainingProvider, open)
}

func (s *voiceService) roleNow() time.Time {
	if s.config.roleNow != nil {
		return s.config.roleNow()
	}
	return time.Now()
}
func (s *voiceService) stopRoleTimer(op *voiceOperation) {
	if op.stopRoleDeadline != nil {
		op.stopRoleDeadline()
		op.stopRoleDeadline = nil
	}
	op.roleDeadline = nil
	op.roleDeadlineInstructor = false
}

func (s *voiceService) trainingTimeoutReason() string {
	if s.operation != nil && s.operation.roleDeadlineInstructor {
		return "provider_lost"
	}
	return "training_voice_unavailable"
}

func trainingServiceConfig(setup func(context.Context, object) (streamingProvider, error), open func(context.Context) (trainingRoleVoice, error)) serviceConfig {
	return serviceConfig{mode: "training", setupTimeout: realtimeSetupTimeout, setup: setup, openRole: open}
}
func (s *voiceService) roleTimedOut() bool {
	op := s.operation
	if op == nil || op.roleDeadline == nil {
		return false
	}
	if !s.roleNow().Before(op.roleCutoff) {
		return true
	}
	select {
	case <-op.roleDeadline:
		return true
	default:
		return false
	}
}

func (s *voiceService) advancePendingRole() {
	op, p := s.operation, s.current
	if op == nil || op.pendingRole == nil || op.roleBusy {
		return
	}
	if p == nil || p.epoch != op.pendingEpoch || !p.ready {
		op.pendingRole = nil
		op.pendingEpoch = nil
		return
	}
	if p.output != 0 || p.input != 0 || s.input != nil || s.admissionBlocked() {
		return
	}
	cue := *op.pendingRole
	op.pendingRole = nil
	op.pendingEpoch = nil
	s.startRole(cue)
}
