package voice

import (
	"bufio"
	"context"
	"encoding/base64"
	"encoding/binary"
	"errors"
	"io"
	"log"
	"net"

	"slices"
	"sync"
	"sync/atomic"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/general"
	"github.com/ryumiel/kiki/kiki-rio/internal/interaction"
	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/runloop"
	"github.com/ryumiel/kiki/kiki-rio/internal/worldmodel"
)

const (
	helloTimeout        = 5 * time.Second
	voiceWriteTimeout   = 5 * time.Second
	generationTimeout   = 30 * time.Second
	deliveryQueueSize   = 64
	maxRetiringWriters  = 8
	MaxVoiceAttachments = 16
	providerQueueSize   = 64
	inputTimeout        = 10 * time.Second
)

type serviceConfig struct {
	// Only test entry points install candidate framing. Keep the accepted
	// connection itself for identity, revocation, shutdown and managed Admit.
	fixtureWire func(net.Conn) *voiceSocket
	// In-process fixtures can supply a bound registry and observe the save
	// request independently of repository setup and publication.
	fixtureMemory             *memory.Registry
	memoryRequest             func(*memory.Job, context.Context, string, string) object
	maintenanceRun            func(*maintenanceBatch) (string, string)
	memoryLoaded              func(*memory.Registry)
	observeSelectedRelay      func(*attachedCoreRelay)
	observeMemoryResult       func(name, status string)
	observePreamble           func(bool)
	observeVoiceStep          func(busy, syncPending bool, maintenanceResult string)
	maintenanceCheckpoint     func(string)
	textModel                 textModel
	character                 *characterEndpoint
	clientPolicy              bool
	privateTaskModel          privateTaskModel
	beforePrivateTaskClaim    func(context.Context)
	privateTaskHooks          *privateTaskHooks
	requiredActivity          string
	activityModel             clientActivityModel
	activitySpeech            clientActivitySpeech
	activityAudio             func(context.Context) (activityAudioSession, error)
	activityFixtureTranscript func([]byte) string
	beforeActivityDispatch    func()
	beforeActivityPCM         func()

	turnPolicy               interaction.Policy
	noteStoreDir             string
	credentialDiagnostics    bool
	mode                     string
	generalInstructions      bool
	generalEndTool           bool
	truncateAnyPart          bool
	respondsOnCommit         bool
	activityPlaybackTimer    func(time.Duration) (<-chan time.Time, func())
	activityPlaybackNow      func() time.Time
	immediate                *responderProvider
	dcs                      coreRoute
	setup                    func(context.Context, object) (streamingProvider, error)
	setupTimeout             time.Duration
	setupDeadline            func(context.Context, time.Duration) (context.Context, context.CancelFunc)
	deadline                 func() (<-chan time.Time, func())
	beforeProviderWrite      func(context.Context, providerActionID) bool
	afterProviderWrite       func(providerActionID, bool)
	afterVoiceStep           func(attached, admitted bool)
	afterCoreProbe           func()
	coreProbeTick            func(time.Duration) (<-chan time.Time, func())
	beforeProviderFact       func(context.Context, providerFact)
	inputNow                 func() time.Time
	writerSettled            func(net.Conn)
	beforeWriterFinal        func()
	afterWriterFinal         func(*deliveryState)
	correctionNow            func() time.Time
	correctionTimer          func(time.Duration) (<-chan time.Time, func())
	probeDeadline            func(context.Context, time.Time) (context.Context, context.CancelFunc)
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
	integration              IntegrationPolicy
	relayPayload             relayPayloadPolicy
	application              func(*voiceOperation) OperationApplication
	coreRelayGrant           func(capabilityEnrollment) (coreRelayGrant, bool)
	mapMissionClock          func(worldmodel.Scope) missionClockReader
}

// Lifecycle coordinates managed attachment admission with the host Stop fence.
type Lifecycle struct {
	MemoryStartup func(map[string]string)
	Admit         func(conn net.Conn, reply func() error) (detach func(), err error)
	Failed        func()
}

func Deterministic(respond Responder, lifecycle *Lifecycle) Provider {
	return Provider{config: serviceConfig{
		immediate: &responderProvider{respond: respond, slot: make(chan struct{}, 1)},
		lifecycle: lifecycle,
	}}
}

type deliveryEpoch struct {
	character       *characterSession
	revoked         epochRevocation
	retiredPlayback *pendingPlaybackPublication // service owner only
	dcsRetirement   *dcsOutputRetirement        // service owner only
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

type deliveryItem struct {
	activityPosition *clientActivityModelAudio
	refresh          *savedCatalogRefresh
	characterDone    object
	memory           *memoryScope
	message          object
	privateTask      *privateTaskScope
	recovery         *sharedRecovery
	capability       *capabilityCall
	coreRelay        *coreRelayDelivery
	coreReceipt      *coreRelayReceipt
	transcript       object
	epoch            *deliveryEpoch
	turn             *deliveryEpoch
	pcm              *deliveryPCM
	completed        *deliveryState
	abort            *deliveryState
	abortAfterDone   bool // output_done can precede playback drain
	fence            *deliveryEpoch
	retireAfterBusy  *voiceOperation
}

type deliveryState struct {
	owner                   *runloop.Request
	character               *characterSession
	memory                  *memoryScope
	clientActivity          *clientActivity
	activityOutput          *clientActivityOutput
	activityPlayed          bool
	activityInterrupted     bool
	programReadBack         *savedProgramRequest
	mediaEpoch              *deliveryEpoch
	published, complete     atomic.Bool
	drainPending            bool // serialized service owner only
	token                   uint64
	response                string
	part                    assistantPart
	itemVerified            bool
	frames                  sync.Mutex
	sent, inFlightEnd       int
	pendingActivityPlayback *activityPlaybackPosition // guarded by frames, consumed by the in-flight writer
	dcsHistory              *dcsOutputHistory         // service owner only
	coreRelaySpeech         coreRelayReadSpeech
	observationSpeech       coreRelayReadSpeech
	relayProofs             *relayProofNode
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
	socket                   *voiceSocket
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
	baseSession              bool
	privateTasks             *privateTaskScope
	connectionDone           chan struct{}
	coreRelay                *attachedCoreRelay
	endedPlayback            *playbackReceipt
	retiredActivityCapture   *retiredActivityCapture
	manualAuthority          context.Context
	cancelManualAuthority    context.CancelFunc
	manualAuthenticated      bool
	manualChallenge          [32]byte
	manualChallengeIssued    bool
	manualChallengeDeadline  time.Time
}

type acceptedPeer struct{ net.Conn }
type listenerEnd struct{ error }
type memoryPreparation struct {
	ctx   context.Context
	peer  *voiceAttachment
	ready chan memory.Snapshot
}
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
type memoryOutputExpired struct {
	peer  *voiceAttachment
	state *deliveryState
}
type writerFinal struct {
	peer  *voiceAttachment
	state *deliveryState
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
	call       *calls.Call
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
	op               *voiceOperation
	id               providerActionID
	unsent           bool
	expiredAdmission *instructionSet
	memoryRetired    bool
	baseRetired      bool
	dispatch         *providerDispatch
}

type inputLease struct {
	isolatedActivity bool
	request          *voiceRequest
	memoryPins       memory.Snapshot
	general          *general.Snapshot
	generalExchange  uint64
	commitContext    *memoryScope
	memory           *memoryTurn
	clientTurn       *clientActivityTurn
	base             *baseDefinition
	activityRevision uint64
	clock            capabilitySelection
	preference       interaction.Preference
	token            uint64
	utterance        int
	origin           *voiceAttachment
	epoch            *deliveryEpoch
	queuedAppends    int
	startedAppends   int
	transition       providerActionKind
	captureBytes     int
	captureAudible   bool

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
	sharedFlightStart  *relayAdmission
	cutoff             inputCutoff
}

type handoffFinal struct {
	published       bool
	generalExchange uint64
}

type pilotTurn struct {
	owner           *runloop.Request
	selection       *pilotSelection
	generalExchange uint64
	origin          *voiceAttachment
	epoch           *deliveryEpoch
	delivery        *deliveryEpoch
	item            string
	text            string
	published       bool
	reliableASR     bool
}

type voiceOperation struct {
	pendingReceipt               *providerDispatch
	watches                      *conditionSession
	missionTimers                map[missionSource]*missionTimers
	memoryItems                  []string
	memoryContext, generalMemory *memoryScope
	activityOwner                *clientActivity
	application                  OperationApplication
	realTimers                   map[string]*time.Timer
	previousTimer                timerReference
	pendingTimerSpeech           []timerExpired

	sharedID                     string
	programASR                   bool // The provider session was set up to request ASR evidence.
	programRetired               atomic.Bool
	handoffPilotFinals           map[string]handoffFinal
	dcsLast, dcsCurrent          *coreContext
	dcsConfirmed                 *coreContext
	dcsRetiredInstances          map[string]bool
	dcsMissionVersion            uint64
	dcsMissionEpoch              uint64
	lastSharedFlight             *relayAdmission
	dcsFenced                    *coreBinding
	dcsActions                   bool
	state                        conversation
	origin                       *voiceAttachment
	start                        command
	ctx                          context.Context
	cancel                       context.CancelFunc
	setupCtx                     context.Context
	stopSetup                    context.CancelFunc
	provider                     voiceProvider
	activityPlaybackDeadline     <-chan time.Time
	stopActivityPlaybackDeadline func()
	activityPlaybackCutoff       time.Time
	writes                       chan providerAction
	interrupt                    interruptionState
}

type generation struct {
	outsideConversation    bool
	announcement           bool
	pendingReminder        *timerExpired
	maintenanceRef         memory.Reference
	baseCallHandled        bool
	spatialUtterance       int
	spatialOperation       string
	generalExchange        uint64
	memory                 *memoryTurn
	localMemory            *activityMemory
	memoryContext          *memoryScope
	base                   *baseDefinition
	cancelActivitySpeech   context.CancelFunc
	clientTurn             *clientActivityTurn
	activityOutput         *clientActivityOutput
	activityPreview        *clientActivityPreview
	coreRelaySpeech        coreRelayReadSpeech
	missionSpeech          *timerExpired
	relayProofs            *relayProofNode
	publishedActionSettled bool
	deviceReadTimer        *time.Timer
	activityBound          bool
	activityRevision       uint64
	activityCore           *attachedCoreRelay
	activityPublication    uint64
	clock                  capabilitySelection
	applicationCall        *ApplicationCall
	tools                  toolInvocations
	dcs                    *dcsTurn
	dcsActionItem          string
	dcsInputItem           string
	dcsUnanswered          bool
	rejectedCommit         bool
	dcsRetirement          *dcsOutputRetirement
	dcsTerminalItems       []string
	program                savedProgramTurn

	reply          *command
	token          uint64
	origin         *voiceAttachment
	epoch          *deliveryEpoch
	response       string
	progress       responseProgress
	retired        bool
	cancelWrite    *providerDispatch
	assistantItems map[string]struct{}

	createDispatch    *providerDispatch
	baseInitialCreate *providerDispatch

	deadline <-chan time.Time
	stop     func()
}

type voiceService struct {
	lessonMaterials                 *trainingMaterials
	activeRequest, selectingRequest *voiceRequest
	guidance                        *instructionSet
	generalAdmitted                 bool
	generalVersion                  *instructionSet
	maintenance                     memoryMaintenance
	memoryConfigured                bool
	memory                          *memory.Registry
	memoryScope                     *memoryScope
	workers                         sync.WaitGroup
	ctx                             context.Context
	config                          serviceConfig
	events                          chan any
	state                           conversation
	current                         *voiceAttachment
	peers                           map[*voiceAttachment]struct{}
	shared                          sharedConversation
	voiceRevision                   uint64
	voicePaused                     bool
	deviceLabels                    map[[16]byte]string
	capabilityCalls                 map[string]*capabilityCall
	nextCapabilityCall              uint64
	refreshID                       int
	refresh                         *savedCatalogRefresh
	activities                      sharedActivities
	baseDefinition                  *baseDefinition
	privateTask                     *privateTaskJob
	privateTaskHistory              []privateTaskRecord
	baseRequired                    bool
	operation                       *voiceOperation
	generation                      *generation
	input                           *inputLease
	pilot                           *pilotTurn
	programRequest                  *savedProgramRequest
	nextToken                       uint64
	outcomes                        []dcsOutcomeRecord
	pendingOutcomes                 int
	closeMu                         sync.Mutex
	connectionCloseErr              error
	// Only actual writer completion removes a retired peer or epoch.
	retiring map[*voiceAttachment]struct{}
	fences   map[*deliveryEpoch]*voiceAttachment
}

// Provider pairs realtime I/O with its bounded text model and transport lifetime.
type Provider struct {
	config    serviceConfig
	closeIdle func()
}

func (p Provider) Close() {
	if p.closeIdle != nil {
		p.closeIdle()
	}
}

// Transport handles device events and media deadlines for a single Rio run.
type Transport struct {
	*voiceService
	startupCheck                        func(context.Context) map[string]string
	listener                            net.Listener
	listenerErr                         error
	pendingFrontend                     net.Conn
	pendingDeadline                     <-chan time.Time
	supervisedRelay, supervisedFrontend bool
}

func (p Provider) Transport(ctx context.Context, ln net.Listener) (*Transport, error) {
	cfg := configure(ctx, p.config)
	if cfg.mode == "" {
		cfg.mode = "general"
	}
	if cfg.mode != "dcs" {
		cfg.dcs = nil
	}
	if cfg.character == nil && cfg.mode == "general" && cfg.immediate == nil {
		cfg.character = configuredCharacter()
	}
	cfg.foreground, _ = ctx.Value(frontendLifetimeKey{}).(*frontendLifetime)
	supervisedRelay, _ := ctx.Value(supervisedRelayKey{}).(bool)
	supervisedFrontend, _ := ctx.Value(supervisedFrontendKey{}).(bool)
	if (supervisedFrontend || supervisedRelay) && cfg.foreground == nil {
		return nil, errors.New("supervised Rio requires a verified launcher")
	}

	return &Transport{listener: ln, supervisedRelay: supervisedRelay, supervisedFrontend: supervisedFrontend,
		voiceService: &voiceService{config: cfg, events: make(chan any),
			shared:       sharedConversation{messageFraming: cfg.fixtureWire != nil},
			baseRequired: cfg.clientPolicy,
			peers:        make(map[*voiceAttachment]struct{}), retiring: make(map[*voiceAttachment]struct{}),
			fences: make(map[*deliveryEpoch]*voiceAttachment)}}, nil
}

func (s *Transport) MemoryPolicy() (memory.InstructionPolicy, bool) {
	return instructionPolicy, s.config.mode == "general" && s.config.setup != nil
}

func (s *Transport) BindMemory(registry *memory.Registry) {
	s.memory, s.memoryConfigured = registry, registry != nil
	s.startupCheck = registry.StartupCheck()
}

func (s *Transport) Start(ctx context.Context) *sync.WaitGroup {
	s.ctx = ctx
	cfg, ln := s.config, s.listener
	if check := s.startupCheck; check != nil {
		s.startupCheck = nil
		s.launch(func() {
			results := check(ctx)
			if lifecycle := cfg.lifecycle; ctx.Err() == nil && lifecycle != nil && lifecycle.MemoryStartup != nil {
				lifecycle.MemoryStartup(results)
			}
		})
	}
	if registry := s.memory; registry != nil {
		if cfg.memoryLoaded != nil {
			cfg.memoryLoaded(registry)
		}
		s.launch(func() { s.watchMemory(registry) })
	}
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
			if s.supervisedRelay {
				conn = newSupervisedRelayConn(ctx, conn)
			} else if s.supervisedFrontend {
				conn = newSupervisedFrontendConn(ctx, conn)
			}
			if !s.post(ctx, acceptedPeer{conn}) {
				s.closeConnection(conn)
				return
			}
		}
	})
	return &s.workers
}

func (s *Transport) clearPendingFrontend() {
	if s.pendingFrontend != nil {
		s.closeConnection(s.pendingFrontend)
		s.pendingFrontend, s.pendingDeadline = nil, nil
	}
}

func (s *Transport) attachVerified(conn net.Conn) {
	cfg := s.config
	if !cfg.foreground.whileActive(func() {
		if s.attach(conn) && cfg.foreground != nil {
			cfg.foreground.connection = conn
		}
	}) {
		s.closeConnection(conn)
	}
}

func (s *Transport) Stop() {
	s.endFallonActivity()
	s.clearPendingFrontend()
	s.listenerErr = s.listener.Close()
	s.end()
	for p := range s.peers {
		s.detach(p)
	}
}

func (s *Transport) CloseError() error {
	if s.config.lifecycle == nil {
		return nil
	}
	if errors.Is(s.listenerErr, net.ErrClosed) {
		s.listenerErr = nil
	}
	return errors.Join(s.listenerErr, s.connectionCloseErr)
}

type deadlineEvent uint8

const (
	privateElapsed deadlineEvent = iota
	frontendElapsed
	inputElapsed
	correctionElapsed
	playbackElapsed
	setupElapsed
	generationElapsed
)

func (s *Transport) Next() (any, error) {
	var expired <-chan time.Time
	if s.generation != nil {
		expired = s.generation.deadline
	}
	var inputExpired <-chan time.Time
	if s.input != nil {
		inputExpired = s.input.deadline
	}
	var playbackExpired <-chan time.Time
	if s.operation != nil {
		playbackExpired = s.operation.activityPlaybackDeadline
	}
	var setupExpired <-chan struct{}
	var correctionExpired <-chan time.Time
	if op := s.operation; op != nil && op.setupCtx != nil {
		setupExpired = op.setupCtx.Done()
	}
	if op := s.operation; op != nil && op.interrupt.current != nil {
		correctionExpired = op.interrupt.current.timer
	}
	var privateDeadline <-chan struct{}
	if job := s.privateTask; job != nil && job.status == "pending" {
		privateDeadline = job.ctx.Done()
	}

	select {
	case <-s.ctx.Done():
		return nil, nil
	case <-privateDeadline:
		return privateElapsed, nil
	case <-s.pendingDeadline:
		return frontendElapsed, nil
	case <-inputExpired:
		return inputElapsed, nil
	case <-correctionExpired:
		return correctionElapsed, nil
	case <-playbackExpired:
		return playbackElapsed, nil
	case <-setupExpired:
		return setupElapsed, nil
	case <-expired:
		return generationElapsed, nil
	case item := <-s.events:
		if ended, ok := item.(listenerEnd); ok {
			if s.ctx.Err() != nil {
				return nil, nil
			}
			return nil, ended.error
		}
		return item, nil
	}
}

func (s *Transport) Dispatch(item any) {
	cfg := s.config
	var completedMaintenance string
	switch e := item.(type) {
	case deadlineEvent:
		switch e {
		case privateElapsed:
			s.expirePrivateTask()
		case frontendElapsed:
			s.clearPendingFrontend()
		case inputElapsed:
			s.expireInput()
		case correctionElapsed:
			s.expireCorrection(s.operation.interrupt.current)
		case playbackElapsed:
			s.loseReason(s.operation.activityPlaybackFailureReason())
		case setupElapsed:
			s.setupFailed(s.operation, nil)
		case generationElapsed:
			if g := s.generation; g != nil && !g.retired && s.expireSavedProgram(g) {
				break
			}
			if s.generation != nil && s.generation.activityOutput != nil {
				s.loseReason(s.operation.activityPlaybackFailureReason())
			} else {
				s.lose()
			}
		}
	case acceptedPeer:
		if cfg.foreground != nil && (len(s.peers) != 0 || len(s.retiring) != 0) {
			// Recover can finish connecting before the old socket's EOF has
			// reached the service. Keep only the latest verified attempt and
			// give its predecessor time to finish without displacing it.
			s.clearPendingFrontend()
			s.pendingFrontend, s.pendingDeadline = e.Conn, time.After(helloTimeout)
		} else {
			s.attachVerified(e.Conn)
		}
	case characterEvent:
		s.characterUpdate(e)
	case memoryPreparation:
		// Let the connection reader preserve input order while Git runs
		// outside the voice owner and provider delivery loops.
		registry, activity := s.memory, memoryActivity(s.activities.selection.ID)
		if registry == nil || e.peer != s.current || !e.peer.hello || s.config.mode != "general" {
			e.ready <- memory.Snapshot{}
			return
		}
		if e.ctx.Err() == nil {
			s.launch(func() { e.ready <- registry.Snapshot(e.ctx, activity) })
		}
	case readCommand:
		s.handleReadCommand(e)
	case deviceReadExpired:
		if g := s.generation; g != nil && g == e.generation && g.tools.AfterPilot() == e.call {
			s.resumeDeviceRead(g)
		}
	case *savedCatalogRefresh:
		s.finishSavedRefresh(e, false)
	case clientActivityJob:
		s.finishClientActivityJob(e)
	case clientActivityAudioEvent:
		s.receiveClientActivityAudio(e)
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
	case privateTaskClaim:
		s.claimPrivateTask(e)
	case privateTaskFinished:
		s.finishPrivateTask(e)
	case privateTaskRevoked:
		s.retirePrivateTasks(e.owner)
	case baseAuthorRevoked:
		s.retireBaseDefinition(e.author)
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
		if s.pendingFrontend != nil && len(s.peers) == 0 && len(s.retiring) == 0 {
			conn := s.pendingFrontend
			s.pendingFrontend, s.pendingDeadline = nil, nil
			s.attachVerified(conn)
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
	case memoryOutputExpired:
		s.retireMemoryOutput(e)
	case *activityOutputLost:
		s.retireLostActivityOutput(e)
	case writerFinal:
		if s.config.afterWriterFinal != nil {
			s.config.afterWriterFinal(e.state)
		}
		if s.activityPlaybackTimedOut() {
			s.loseReason(s.operation.activityPlaybackFailureReason())
			break
		}
		if p := s.current; p == e.peer && p.delivery == e.state && p.output != 0 && e.state.drainPending {
			if !e.state.validFinal(p.outputSamples) {
				s.detach(p)
				break
			}
			if p.completePlayback() != nil {
				s.detach(p)
			}
		}
	case setupResult:
		if !cfg.foreground.whileActive(func() { s.setupFinished(e) }) && e.provider != nil {
			s.launch(e.provider.close)
		}
	case *missionWake:
		if s.operation != nil {
			s.operation.acceptMissionWake(e)
		}
	case timerExpired:
		s.onTimerExpired(e)
	case dcsHealthUpdate:
		if s.operation == e.operation {
			s.publishDCSHealth()
			if observe := s.config.afterCoreProbe; observe != nil {
				observe()
			}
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
	case *maintenanceBatch:
		if s.maintenance.pending == e {
			s.maintenance.pending = nil
		}
	case maintenanceResult:
		s.finishMaintenance(e)
		completedMaintenance = e.status
	case instructionPolicyObserved:
		s.applyInstructionDenials(e.registry)
	case *memory.Registry:
		if !e.IsCurrent() {
			s.applyInstructionDenials(e)
			return
		}
		s.maintenance.stop()
		s.installMemoryRegistry(e)
	case memoryCompletion:
		s.finishMemory(e)
	case dcsToolResult:
		s.onDCSToolResult(e)
	case providerUpdate:
		if s.operation == e.operation && !s.acceptProviderFact(e.fact) {
			return
		}
		if s.operation == e.operation && e.operation.activityAuthorized() {
			s.onProvider(e.fact)
			if observe := s.config.afterProviderFact; observe != nil {
				observe(e.fact)
			}
		}
	case receiptWritten:
		if s.operation == e.op && e.op.pendingReceipt == e.dispatch {
			e.op.pendingReceipt = nil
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
	s.advance(completedMaintenance)
}

func (s *Transport) advance(completedMaintenance string) {
	s.advanceInterruption()

	s.syncCoreRelayNoticeScopes()
	s.syncConditions()
	s.syncMissionTimers()
	s.advanceTimerSpeech()
	s.syncClientActivityMedia()
	s.publishSharedState()
	if observe := s.config.observeVoiceStep; observe != nil {
		busy := s.input != nil || s.generation != nil || s.pilot != nil && s.pilot.selection != nil ||
			s.maintenance.running != nil || s.maintenance.pending != nil
		observe(busy, s.maintenance.awaiting != "", completedMaintenance)
	}
	if observe := s.config.afterVoiceStep; observe != nil {
		observe(s.current != nil, s.current != nil && s.current.ready && !s.admissionBlocked())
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
		s.negotiateVoiceHandoff(p, cmd)
		offered, _ := cmd.data["optional_features"].([]any)
		if p.voiceHandoff && s.config.character != nil {
			switch {
			case slices.Contains(offered, any(persistentCharacter)):
				p.characterFeature = persistentCharacter
			case slices.Contains(offered, any(characterFeature)):
				p.characterFeature = characterFeature
			}
		}
		if s.config.fixtureWire != nil {
			p.settingsAdvertised = p.settingsAdvertised && slices.Contains(offered, any(confirmationFeature))
		}
		p.activityObserver = p.capabilityEnrollment.active() &&
			slices.Contains(offered, clientActivityOwnerFeature) && slices.Contains(offered, clientActivityObserverFeature)
		s.admitSharedHello(p)
		s.negotiateCapabilities(p, cmd)
		s.negotiateActivities(p, cmd)
		s.negotiateBaseDefinition(p, cmd)
		s.negotiatePrivateTasks(p, cmd)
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
	if cmd.kind == privateTaskRequest {
		if s.handlePrivateTask(p, cmd.data) != nil {
			s.detach(p)
		}
		return
	}
	if cmd.kind == generalGet || cmd.kind == generalPut {
		if p.handleGeneral(cmd) != nil {
			s.detach(p)
		}
		return
	}
	if cmd.kind == baseDefinitionRequest {
		if s.handleBaseDefinition(p, cmd.data) != nil {
			s.detach(p)
		}
		return
	}
	if isActivityCommand(cmd.kind) {
		if err := s.handleActivityCommand(p, cmd); err != nil {
			s.detach(p)
		}
		return
	}
	switch cmd.kind {
	case "character_subscribe", "character_answer", "character_leave", "character_resumed":
		if s.characterCommand(p, cmd) != nil {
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
	if p.ignoresRestartedMedia(cmd) || p.matchesRetiredActivityCapture(cmd) {
		return
	}
	observe := s.config.afterVoiceCommand
	if p.matchesEndedPlayback(cmd) {
		if observe != nil {
			observe(cmd)
		}
		return
	}
	if (cmd.kind == "playback" || cmd.kind == "utterance_start") && s.activityPlaybackTimedOut() {
		reason := s.operation.activityPlaybackFailureReason()
		s.loseReason(reason)
		if cmd.kind == "utterance_start" && p.reply(cmd, "not_ready", reason) != nil {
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

	if cmd.kind == "utterance_start" && s.operation != nil && cmd.data["operation_id"] == s.state.id {
		if reason := s.voiceDefinitionBlock(p); reason != "" {
			if p.reply(cmd, "not_ready", reason) != nil {
				s.detach(p)
			}
			return
		}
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
	// A reconnect can reserve media ownership while HTTP upgrade is still
	// pending. The actor may retire a retained operation in the meantime.
	// Settle internal fences, but let hello publish the first, current status.
	if p.socket != nil && !p.hello && item.fence == nil {
		if item.message["type"] == "status" {
			return nil
		}
		return errWire
	}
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

type protectedAttachment interface {
	PairingRevoked() bool
	ClaimPairingAttachment() bool
	PairingAttachmentRetired()
}

func pairingRevoked(conn net.Conn) bool {
	protected, ok := conn.(protectedAttachment)
	return ok && protected.PairingRevoked()
}

func (p *voiceAttachment) wire() net.Conn {
	if p.socket != nil {
		return p.socket
	}
	return p.conn
}

func (s *voiceService) attach(conn net.Conn) bool {
	if s.current != nil && pairingRevoked(s.current.conn) {
		s.detach(s.current)
	}
	protected, paired := conn.(protectedAttachment)
	negotiated, _ := conn.(interface{ SharedConversation() bool })
	shared := paired && negotiated != nil && negotiated.SharedConversation()
	mediaOwner := !shared && !s.voicePaused && s.current == nil && len(s.retiring) < maxRetiringWriters
	if (!mediaOwner && !shared) || len(s.peers) >= MaxVoiceAttachments {
		s.closeConnection(conn)
		return false
	}
	if paired && !protected.ClaimPairingAttachment() {
		s.closeConnection(conn)
		return false
	}
	if paired && !shared {
		s.shared.Open()
	}
	p := &voiceAttachment{conn: conn, out: make(chan deliveryItem, deliveryQueueSize), epoch: &deliveryEpoch{}, connectionDone: make(chan struct{})}
	if open := s.config.fixtureWire; open != nil {
		p.socket = open(conn)
	}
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
	var outcomes func(command) object
	_, ownedRelay := conn.(*supervisedRelayConn)
	if s.config.dcs != nil || ownedRelay {
		outcomes = func(c command) object {
			return s.outcomeSnapshot(c, p.manualAuthenticated && p.manualAuthority != nil && p.manualAuthority.Err() == nil)
		}
	}
	p.attachment = &attachment{
		settingsAdvertised: p.commandConfirmation != nil,
		session:            &s.state,
		shared:             shared,
		dcs:                s.config.dcs,
		dcsActions:         s.config.dcs != nil && ownedDCS != nil,
		coreStatus:         s.dcsHealth,
		outcomes:           outcomes,
		mode:               s.config.mode,
		send:               func(m object) error { return p.enqueue(deliveryItem{message: m}) },
		start:              func(c command, state conversation) error { return s.start(p, c, state) },
		end:                s.end,
		statusHeld:         func() bool { return s.operation != nil && s.operation.provider == nil },
		busy:               s.admissionBlocked,
		completing: func() bool {
			g := s.generation
			return g != nil && (!g.tools.WaitingForAudio() || !g.progress.complete())
		},
		onDrain: func() {
			if p.delivery != nil && p.delivery.character != nil {
				c := p.delivery.character
				if c.persistent && c.phase == "drained" {
					c.retired.Store(int64(c.output))
					c.phase, c.output = "ready", 0
					p.characterState("idle")
				} else {
					p.closeCharacter()
				}
			} else {
				p.characterState("idle")
			}
			s.clientActivityDrained(p)
			s.programReadBackDrained(p)
			s.resumeToolAfterAudio(p)
		},
		afterDrain:    func() { s.refreshSavedProgramIfChanged(); s.resumeActivityOutput(p) },
		validateDrain: func(n int) bool { return p.delivery.validDrain(n) },
		deferDrain:    func() bool { return p.delivery.deferDrain() },
		revoke:        func(ending bool) error { return s.revoke(p, ending) },
		submit:        func(c command, pcm []byte) error { return s.submit(p, c, pcm) },
	}
	p.admit = func(c command) bool { return s.admitInput(p, c) }
	p.discard = func() { s.retireInput(p, false) }
	if s.config.immediate == nil {
		p.stage = s.stageInput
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
	return true
}

// Preserve wire order without spending the lookup budget in the decoder.
// The native peer can send End during a press and waits seven seconds.
func (s *voiceService) prepareMemory(p *voiceAttachment) memory.Snapshot {
	ctx, cancel := context.WithTimeout(s.ctx, 2*time.Second)
	defer cancel()
	ready := make(chan memory.Snapshot, 1)
	if s.post(ctx, memoryPreparation{ctx: ctx, peer: p, ready: ready}) {
		select {
		case pins := <-ready:
			if ctx.Err() == nil {
				return pins
			}
		case <-ctx.Done():
		}
	}
	// Nil would trigger a second snapshot during admission or history replay.
	return memory.Snapshot{}
}

func (s *voiceService) readAttachment(p *voiceAttachment, shared bool) {
	err := s.config.relayPayload.readVoiceCommands(p.wire(), shared, s.config.clientPolicy, func(c command) bool {
		if s.memoryConfigured && (c.kind == "start" || c.kind == "utterance_start") {
			c.memoryPins = s.prepareMemory(p)
			if s.ctx.Err() != nil {
				return false
			}
		}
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
	if supervisedVoiceOwner(p.conn) != nil {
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
	s.shared.Open()
	if !p.activityObserver && !s.voicePaused && s.current == nil && len(s.retiring) < maxRetiringWriters {
		s.claimMediaOwner(p)
	}
}

func (s *voiceService) claimMediaOwner(p *voiceAttachment) {
	s.checkMemoryAudience(p)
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

func (d relayPayloadPolicy) readVoiceCommands(conn net.Conn, shared, requireShared bool, forward func(command) bool) error {
	if err := conn.SetReadDeadline(time.Now().Add(helloTimeout)); err != nil {
		return err
	}
	if ws, ok := conn.(*voiceSocket); ok {
		return ws.readCommands(d, shared, requireShared, forward)
	}
	r := bufio.NewReaderSize(conn, maxLine)
	first := true
	for {
		line, err := readLine(r)
		if err != nil {
			return err
		}
		c, err := d.decodeShared(line, shared)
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
			offered, _ := c.data["optional_features"].([]any)
			if shared && (slices.Contains(offered, "dcs-core-relay/2") || slices.Contains(offered, "activity-selection/1")) {
				return writeMessage(conn, object{"type": "hello_reply", "request_id": c.data["request_id"], "version": wireVersion, "mode": "general", "result": "invalid", "reason": "upgrade_required"}, voiceWriteTimeout)
			}
			if requireShared && !shared {
				return writeMessage(conn, object{
					"type": "hello_reply", "request_id": c.data["request_id"], "version": wireVersion,
					"result": "invalid", "mode": "general", "reason": "protected_shared_required",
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
			} else if relay.relay != nil && relay.call.state.Load() == coreRelayQueued {
				s.post(s.ctx, coreRelayExpired{relay.relay, relay.call.ref})
			}
			continue
		}
		if call := item.capability; call != nil {
			if call.claimWriting(p) {
				if err := s.writeDeliveryMessage(p, call.frame); err != nil {
					return err
				}
			} else if (call.owner != nil || call.authorization != nil || call.activity != nil) && call.state.Load() == capabilityQueued {
				s.post(s.ctx, capabilityExpired{call.id})
			}
			continue
		}
		if item.recovery != nil {
			if err := item.recovery.write(p.wire()); err != nil {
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
		if !item.memory.valid() {
			// The generation can finish before its queued completion. The
			// client cannot drain playback without output_done or an abort.
			if item.completed != nil && !s.post(s.ctx, memoryOutputExpired{p, item.completed}) {
				return s.ctx.Err()
			}
			continue
		}
		if item.turn != nil && item.turn.revoked.Load() {
			continue
		}
		if item.abort != nil && (!item.abort.published.Load() || item.abort.complete.Load() && !item.abortAfterDone) {
			continue
		}
		if d := item.completed; d != nil && !s.allowActivityCompletion(d) {
			continue
		}
		if item.transcript != nil {
			// End can revoke playback during filesystem-backed memory checks.
			if item.epoch.revoked.Load() || item.completed != nil && !item.completed.owner.Live() {
				continue
			}
			if err := writeMessage(p.wire(), item.transcript, voiceWriteTimeout); err != nil {
				return err
			}
			// A stop may have retired the output while the transcript write
			// was in flight. The final frame requires its own fence check.
			if item.epoch.revoked.Load() {
				continue
			}
			if !item.memory.valid() {
				if item.completed != nil && !s.post(s.ctx, memoryOutputExpired{p, item.completed}) {
					return s.ctx.Err()
				}
				continue
			}
			if d := item.completed; d != nil && !s.allowActivityCompletion(d) {
				continue
			}
		}
		if item.characterDone != nil {
			item.completed.character.submit(item.characterDone)
		}
		if item.pcm != nil {
			if before := s.config.beforeActivityPCM; item.pcm.state.activityOutput != nil && before != nil {
				before()
			}
			if err := writeAudio(p.wire(), item.epoch, item.pcm); err != nil {
				if lost, ok := err.(*activityOutputLost); ok {
					s.post(s.ctx, lost)
					continue
				}
				return err
			}
		} else {
			if scope := item.privateTask; scope != nil &&
				(scope.retired.Load() || !p.capabilityEnrollment.active() || pairingRevoked(p.conn) || s.ctx.Err() != nil) {
				continue
			}
			if before := s.config.beforeWriterFinal; item.completed != nil && before != nil {
				before()
			}
			if item.epoch != nil && item.epoch.revoked.Load() || item.completed != nil && !item.completed.owner.Live() {
				continue
			}
			if f := item.refresh; f != nil && (!p.programAccess() || !f.dispatch.start()) {
				continue
			}
			// Only a frame already in Write can own this position. On the
			// same connection writeAudio always resolves it before dequeuing
			// this fact. A separate owner waits only for that bounded write.
			if position := item.activityPosition; position != nil {
				select {
				case <-position.settled:
					item.message["samples"] = position.samples
				case <-p.connectionDone:
					return net.ErrClosed
				case <-s.ctx.Done():
					return s.ctx.Err()
				}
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
		return writeMessage(p.wire(), message, voiceWriteTimeout)
	}
	p.managedMu.Lock()
	defer p.managedMu.Unlock()
	if p.managedClosed {
		return net.ErrClosed
	}
	write := func() error {
		return writeMessage(p.wire(), message, voiceWriteTimeout)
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
	if owned := supervisedVoiceOwner(conn); owned != nil {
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
	if p.connectionDone != nil {
		close(p.connectionDone)
	}
	s.retirePrivateTasks(p)
	if d := s.baseDefinition; d != nil && d.author.peer == p {
		s.retireBaseDefinition(d.author)
	}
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
	s.retireActivityDelivery(p)
	s.reportRetiredActivityDelivery(p)
	if !s.retainHandoffPilotFinal(p) {
		// Input admission reserves this slot. A failed reservation cannot
		// let the retired item reach a later turn of this operation.
		s.end()
	}
	s.current = nil

	s.dropInterruption(p, "")
	if s.operation != nil {
		s.operation.interrupt.retiredPlayback = nil
	}
	p.rejectedHealthRequests = nil
	p.retireAfterBusy = nil
	retireOperation := s.operation != nil && !s.voicePaused && s.config.foreground != nil
	s.retireEpoch(p.epoch)
	if retireOperation {
		s.end()
	}
	s.retireInput(p, false)
	s.retiring[p] = struct{}{}
}

func writeAudio(conn net.Conn, epoch *deliveryEpoch, audio *deliveryPCM) error {
	for offset := 0; offset < len(audio.pcm); offset += maxFrame * 2 {
		audio.state.frames.Lock()
		if !audio.state.memory.valid() || epoch.revoked.Load() {
			audio.state.frames.Unlock()
			return nil
		}
		if ok, lost := audio.state.authorizeActivityWrite(); !ok || !audio.state.owner.Live() {
			audio.state.frames.Unlock()
			if lost != nil {
				return lost
			}
			return nil
		}
		frame := audio.pcm[offset:min(offset+maxFrame*2, len(audio.pcm))]
		start := audio.offset + offset/2
		audio.state.inFlightEnd = start + len(frame)/2
		audio.state.frames.Unlock()
		err := audio.routeFrame(conn, start, frame)
		audio.state.frames.Lock()
		if err == nil {
			audio.state.sent = audio.state.inFlightEnd
		}
		audio.state.inFlightEnd = 0
		if position := audio.state.pendingActivityPlayback; position != nil {
			audio.state.pendingActivityPlayback = nil
			audio.state.activityOutput.modelAudio.finish(position.confirmed(audio.state.sent))
		}
		audio.state.frames.Unlock()
		if err != nil {
			return err
		}
		audio.state.published.Store(true)
	}
	return nil
}

func (audio *deliveryPCM) routeFrame(conn net.Conn, start int, frame []byte) error {
	if c := audio.state.character; c != nil {
		c.sendPCM(audio, start, frame)
		return writeMessage(conn, object{"type": "character_audio", "operation_id": audio.operation, "output_id": audio.output, "session_id": c.id, "start_sample": start, "samples": len(frame) / 2}, voiceWriteTimeout)
	}
	if ws, ok := conn.(*voiceSocket); ok {
		return ws.writePCM(audio, start, frame)
	}
	return writeMessage(conn, audio.jsonFrame(start, frame), voiceWriteTimeout)
}

func (audio *deliveryPCM) jsonFrame(start int, frame []byte) object {
	return object{"type": "output_audio", "operation_id": audio.operation, "output_id": audio.output, "start_sample": start, "pcm_base64": base64.StdEncoding.EncodeToString(frame)}
}

func (g *generation) retireTools() {
	g.tools.Retire()
	g.program.retire()
}

func (g *generation) retire() {
	g.tools.Owner.Cancel()
	g.memory.stopLookup()
	g.retireTools()
	g.retired = true
}

func (s *voiceService) retireEpoch(epoch *deliveryEpoch) {
	if r := s.activeRequest; r != nil && r.epoch == epoch {
		s.cancelRequest()
	}
	if epoch.character != nil {
		epoch.character.cancel()
		epoch.character = nil
	}
	epoch.revoked.Store(true)
	g := s.generation
	if g == nil || g.epoch != epoch {
		return
	}
	s.retireQueuedClockReads(g)
	if g.activityOutput != nil {
		if s.operation != nil {
			s.stopActivityPlaybackTimer(s.operation)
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
		if g.dcsRetirement == nil && g.progress.part.item == "" && !g.dcs.dispatch.started() {
			s.rememberRetiredDCSItem(g.dcsInputItem)
			g.dcsUnanswered = true
		}
	}
	if g.noTerminalOutstanding() || g.tools.MemoryPending() {
		s.finishDCSRetirement(g, g.dcsTerminalItems)
		// A completed response or one fenced before dispatch has no further
		// provider evidence to await. The writer retires independently.
		s.finishGeneration()
	} else {
		g.retire()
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
	s.retireActivityDelivery(p)
	s.reportRetiredActivityDelivery(p)
	if g := s.generation; g != nil && g.epoch == old && g.reply != nil {
		if err := g.rejectPendingReply(p, "media_not_ready"); err != nil {
			return err
		}
	}
	s.retireEpoch(old)
	p.epoch = &deliveryEpoch{}
	p.epochID++
	s.fences[old] = p
	return p.enqueue(deliveryItem{fence: old})
}

func (s *voiceService) retireActivityDelivery(p *voiceAttachment) {
	op, delivery := s.operation, p.delivery
	if op == nil || delivery == nil {
		return
	}
	if delivery.activityOutput != nil && delivery.activityOutput.media.epoch == p.epoch {
		// The delivery can outlive its generation while awaiting playback.
		s.stopActivityPlaybackTimer(op)
		delivery.settleActivityPlayback(p.played, p.played)
		if r := delivery.activityOutput.local; r != nil {
			r.settle(false)
		}
	}
}

type activityPlaybackPosition struct {
	played, previous int
}

func (p activityPlaybackPosition) confirmed(sent int) int {
	if p.played <= sent {
		return p.played
	}
	return min(p.previous, sent)
}

// A stop can name a frame the receiver read before Write returned. Only
// that writer can confirm the tentative position, even after the service
// drops the correction or retires the operation.
func (d *deliveryState) settleActivityPlayback(played, previous int) {
	audio := d.activityOutput.modelAudio
	if audio == nil {
		return
	}
	position := activityPlaybackPosition{played, previous}
	d.frames.Lock()
	defer d.frames.Unlock()
	audio.awaitsFence = true
	if played > d.sent && d.inFlightEnd > d.sent {
		audio.stop()
		d.pendingActivityPlayback = &position
		return
	}
	audio.finish(position.confirmed(d.sent))
}

func (d *deliveryState) confirmedPlayback(samples int) int {
	d.frames.Lock()
	defer d.frames.Unlock()
	return min(samples, d.sent)
}

func (s *voiceService) reportRetiredActivityDelivery(p *voiceAttachment) {
	if d := p.delivery; p.output != 0 && d != nil && d.activityOutput != nil && d.activityOutput.modelAudio != nil {
		s.reportClientActivityInterruption(d, p.output, d.confirmedPlayback(p.played))
	}
}

func (s *voiceService) start(p *voiceAttachment, c command, state conversation) (result error) {
	if !s.config.foreground.whileActive(func() { result = s.startActive(p, c, state) }) {
		return net.ErrClosed
	}
	return result
}

func (s *voiceService) startActive(p *voiceAttachment, c command, state conversation) error {
	return s.beginVoiceOperation(p, c, state)
}

func (op *voiceOperation) activityAuthorized() bool {
	return op.activityOwner == nil || op.activityOwner.ownerAuthorized()
}

func (s *voiceService) beginVoiceOperation(p *voiceAttachment, c command, state conversation) error {
	if s.operation != nil {
		return p.reply(c, "busy", "operation_active")
	}
	if reason := s.voiceDefinitionBlock(p); reason != "" {
		return p.reply(c, "not_ready", reason)
	}
	if _, supervised := p.conn.(*supervisedRelayConn); supervised && !(s.baseTurnApplies(p) && s.activeBaseDefinition() != nil) {
		selection := s.activities.selection
		if !p.corePublicationReady() || !selection.HasCore() || selection.Core != p.coreRelay.binding {
			return p.replyAndStatus(c, "not_ready", "context_changed")
		}
	}
	activityOwner := s.drivenActivity()
	if activityOwner != nil && !activityOwner.ownerAuthorized() {
		return p.replyAndStatus(c, "not_ready", "activity_owner_required")
	}
	if required := s.config.requiredActivity; required != "" &&
		(!p.shared || !(required == LegacyTrainingActivity && s.trainingActive()) && (activityOwner == nil || activityOwner.definition.id != required)) {
		return p.replyAndStatus(c, "not_ready", "activity_owner_required")
	}
	if p.shared && (s.config.mode == "general" || s.config.mode == "dcs") {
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
	if _, paired := p.conn.(generalStore); s.config.mode == "general" && (paired || s.config.clientPolicy) {
		state.prompts = nil
		delete(s.shared.promptSets, "general")
	}
	if s.baseTurnApplies(p) && !s.ensureGeneralInstructions() {
		return p.replyAndStatus(c, "not_ready", "activity_unavailable")
	}
	p.rejectedHealthRequests = nil
	lifetime := s.ctx
	if activityOwner != nil {
		lifetime = activityOwner.ctx
	}
	if attachment := supervisedVoiceOwner(p.conn); attachment != nil {
		lifetime = context.WithValue(attachment.ctx, coreAttachmentContextKey{}, attachment)
	}
	ctx, cancel := context.WithCancel(lifetime)
	op := &voiceOperation{state: state, origin: p, start: c, ctx: ctx, cancel: cancel, dcsActions: p.dcsActions,
		sharedID: s.shared.ID(), activityOwner: activityOwner}
	if s.config.application != nil && (!s.config.clientPolicy && p.shared || !p.shared && s.config.dcs != nil) {
		op.application = s.config.application(op)
	}
	s.operation = op
	if p.shared {
		op.lastSharedFlight = s.selectedFlightBinding()
	}
	if s.config.immediate != nil {
		op.provider = s.config.immediate
		s.state = state

		return p.replyAndStatus(c, "ok", "operation_started")
	}
	withDeadline := s.config.setupDeadline
	if withDeadline == nil {
		withDeadline = context.WithTimeout
	}
	op.setupCtx, op.stopSetup = withDeadline(ctx, s.config.setupTimeout)
	s.startProviderSetup(op)
	return nil
}

func (s *voiceService) startProviderSetup(op *voiceOperation) {
	setupCtx := op.setupCtx
	history := s.workingHistory(op)
	op.generalMemory, op.memoryContext = history.scope, history.scope
	op.programASR = s.config.mode == "general" && op.origin.savedPrograms
	if op.programASR {
		setupCtx = context.WithValue(setupCtx, savedProgramASRContextKey{}, true)
	}
	attachment, _ := op.origin.conn.(*integrationDCSConn)
	prompts := op.state.prompts
	setup, dcs := s.config.setup, s.config.dcs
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
				probeCore(setupCtx, dcs, nil)
			}
			close(probeDone)
			ticks := s.config.coreProbeTick
			if ticks == nil {
				ticks = func(interval time.Duration) (<-chan time.Time, func()) {
					ticker := time.NewTicker(interval)
					return ticker.C, ticker.Stop
				}
			}
			tick, stop := ticks(2 * time.Second)
			defer stop()
			for {
				select {
				case <-op.ctx.Done():
					return
				case <-tick:
					probeCore(op.ctx, dcs, attachment)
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
		if !op.activityAuthorized() {
			s.post(s.ctx, setupResult{operation: op, err: context.Canceled})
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
			dcs.coreReadyAt().Store(time.Now().UnixNano())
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
		if realtime, ok := provider.(*realtimeProvider); ok && err == nil {
			err = history.restore(providerContext, realtime)
		}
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
	if e.admission != nil && e.admission.Err() != nil {
		e.err = e.admission.Err()
	}
	// The setup worker restores only General history. When another
	// Activity owns admission, discard any stale restoration separately.
	// A successfully written item still needs its deletion receipt.
	if p, ok := e.provider.(*realtimeProvider); ok && e.err == nil && s.activities.selection.ID != "" &&
		op.generalMemory != nil && op.memoryContext == op.generalMemory &&
		(p.restoredConversation == "" || !op.generalMemory.valid()) {
		if p.restoredConversation != "" {
			p.clearGeneral.Store(true)
		}
		op.memoryContext, op.generalMemory = nil, nil
	}
	if !op.activityAuthorized() || !op.memoryContext.valid() {
		e.err = context.Canceled
	}

	if e.err != nil || e.provider == nil || setupExpiredAt(op.setupCtx, time.Now()) {
		op.provider = e.provider
		s.setupFailed(op, e.err)
		return
	}
	op.stopSetup()
	op.setupCtx, op.stopSetup = nil, nil
	op.provider = e.provider
	if realtime, ok := e.provider.(*realtimeProvider); ok {
		realtime.operationID = op.state.id
		// General may have renewed between restoration and adoption.
		if realtime.restoredConversation != "" && realtime.restoredConversation != op.sharedID {
			realtime.clearGeneral.Store(true)
		}
	}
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

func (s *voiceService) setupFailed(op *voiceOperation, cause error) {
	defer s.retireFailedDrivenActivity()
	p := s.current
	reason := ""
	_, ownedRelay := op.origin.conn.(*supervisedRelayConn)
	legacyDCS := s.config.mode == "dcs" && s.config.dcs != nil
	if s.config.credentialDiagnostics && (ownedRelay || legacyDCS) && s.config.lifecycle == nil &&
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
	if p == op.origin {
		err = p.reply(op.start, result, reason)
		if err == nil {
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
	s.cancelRequest()
	op := s.operation
	if op != nil {
		if p := s.current; p != nil {
			s.retireActivityDelivery(p)
		}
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

	s.operation = nil
	s.state = conversation{}
	if op == nil {
		return
	}

	if c := op.interrupt.current; c != nil && c.stopTimer != nil {
		c.stopTimer()
	}
	s.stopActivityPlaybackTimer(op)
	if op.stopSetup != nil {
		op.stopSetup()
	}
	op.clearMissionTimers()
	for _, timer := range op.realTimers {
		timer.Stop()
	}
	op.realTimers = nil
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
		if s.input.base != nil && !s.input.base.author.active() {
			s.discardStaging(s.input)
			return p.reply(c, "not_ready", "definition_required")
		}
		if s.requiresActivityCaptureEvidence() && (!s.input.captureAudible || s.input.captureBytes < 4800) {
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
	var base *baseDefinition
	r := s.activeRequest
	if in := s.input; in != nil && in.origin == p {
		base, r = in.base, in.request
		s.finishInput()
	}
	if r == nil || r.origin != p || r.epoch != p.epoch || r.operation != op || !r.Live() {
		return p.reply(c, "not_ready", "media_not_ready")
	}
	if base != nil && !base.author.active() {
		return p.reply(c, "not_ready", "definition_required")
	}
	g := s.generationFor(r)
	g.reply = &c
	g.base = base
	if base == nil {
		g.clientTurn = s.clientActivityTurn(p)
	}
	if s.trainingActive() {
		if err := p.reply(c, "ok", "response_completed"); err != nil {
			return err
		}
		g.reply = nil
		g.memory = s.admitMemory(&inputLease{utterance: int(g.token), isolatedActivity: true})
		s.routeTraining(g, s.config.activityFixtureTranscript(pcm))
	} else if g.clientTurn != nil {
		s.submitDeterministicActivity(op, g, pcm)
	} else {
		s.submitDeterministicReply(op, g, pcm)
	}
	return nil
}

func (s *voiceService) submitDeterministicReply(op *voiceOperation, g *generation, pcm []byte) {
	dispatch := g.newDispatch()
	g.createDispatch = dispatch
	s.launch(func() {
		if err := s.config.immediate.create(op.ctx, g.token, pcm, dispatch, s.forwarder(op)); err != nil && op.ctx.Err() == nil {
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
	return s.generationFor(s.admitRequest(token, p))
}

func (s *voiceService) generationFor(r *voiceRequest) *generation {
	return s.newGeneration(r, r.token)
}

// A saved-program prompt, execution wait and outcome belong to the
// initiating request even though each uses a fresh provider turn.
func (s *voiceService) programGeneration(token uint64, p *voiceAttachment) *generation {
	if r := s.activeRequest; s.ownsAdmission(r, p) {
		return s.newGeneration(r, token)
	}
	return nil
}

func (s *voiceService) newGeneration(r *voiceRequest, token uint64) *generation {
	p := r.origin
	done, stop := s.deadline(generationTimeout)
	g := &generation{token: token, origin: p, epoch: r.epoch, deadline: done, stop: stop}
	if s.operation != nil {
		g.memoryContext = s.operation.memoryContext
	}
	s.bindActivityGeneration(g, p)
	g.tools.Owner = r.Request
	g.tools.Generation = token
	if s.config.immediate == nil && !s.config.respondsOnCommit {
		g.createDispatch = g.newDispatch()
	}
	s.generation = g
	return g
}

func (s *voiceService) admitInput(p *voiceAttachment, c command) bool {
	// A busy or stale request cannot retire the preceding turn's playback.
	// grantInput runs only after media and utterance checks have succeeded.
	if s.memory != nil && (s.generalVersion != nil || s.guidance != nil) && !s.memory.IsCurrent() {
		p.admissionFailure = "activity_unavailable"
		return false
	}
	if s.operation != nil && !s.operation.memoryContext.reusable(c.memoryPins) {
		s.end()
		p.resetMedia()
		p.admissionFailure = "operation_ended"
		return false
	}
	if s.voiceDefinitionBlock(p) != "" {
		return false
	}
	var base *baseDefinition
	if s.baseTurnApplies(p) {
		base = s.activeBaseDefinition()
	}
	var captured *general.Snapshot
	if store, ok := p.conn.(generalStore); ok && p.shared {
		current, result := store.GeneralSettings(nil)
		if result != "ok" {
			p.admissionFailure = "general_settings_unavailable"
			return false
		}
		captured = &current
	} else if s.config.clientPolicy || base != nil && base.general {
		captured = &general.Snapshot{Settings: general.Settings{Detail: "brief"}}
	}
	s.fenceClientActivityCapture(p)
	if s.config.immediate != nil && base == nil {
		s.nextToken++
		s.admitRequest(s.nextToken, p)
		return true
	}
	p.rejectedHealthRequests = nil
	s.dropSavedRefresh()
	s.retirePilot()
	s.nextToken++
	routing, _ := c.data["context"].(map[string]any)
	// Only an admitted pilot reply can carry an armed prompt across
	// admissions. A timer or other independent request retires it.
	var reply *savedProgramRequest
	if r := s.programRequest; (base == nil || base.general) && r != nil && r.armed && r.origin == p && r.originCurrent(s) && (r.clarification == nil || s.savedProgramClarificationCurrent(r)) {
		next := *r
		reply = &next
	}
	s.input = &inputLease{request: s.admitRequest(s.nextToken, p), token: s.nextToken, utterance: c.num("utterance_id"), origin: p, epoch: p.epoch,
		memoryPins: c.memoryPins, general: captured, routing: routing, base: base, activityRevision: s.activities.selection.Revision, isolatedActivity: s.trainingActive()}
	if base != nil && base.general && p.capabilityAccess() {
		s.input.clock = p.deviceClock()
	}
	p.characterState("listening")
	s.sendBaseAdmission(base, s.input.token, s.input.utterance)
	if capture := s.config.turnPolicy.Capture; captured == nil && capture != nil && s.config.mode == "general" && s.input.base == nil {
		s.input.preference = capture()
	}
	waiting := s.operation.interrupt.waiting
	if waiting != nil && waiting.origin == p && waiting.command.num("request_id") == c.num("request_id") {
		s.input.dcsStart = waiting.dcsStart
		s.input.sharedFlightStart = waiting.sharedFlightStart
	} else {
		if current := s.operation.dcsCurrent; current != nil && current.Usable() {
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
	if reply != nil {
		reply.owner = s.input.request
		s.programRequest = reply
		s.input.programReply = reply
	}
	return true
}

func (s *voiceService) requiresActivityCaptureEvidence() bool {
	a := s.activities.client
	return s.trainingActive() || a != nil && a.definition.driven && a.incarnation != ""
}

func (s *voiceService) stageInput(pcm []byte) {
	in := s.input
	if s.requiresActivityCaptureEvidence() {
		in.captureBytes += len(pcm)
		for i := 0; i+1 < len(pcm); i += 2 {
			sample := int16(binary.LittleEndian.Uint16(pcm[i:]))
			if sample > 32 || sample < -32 {
				in.captureAudible = true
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
	action := providerAction{providerActionID: id, pcm: pcm, dispatch: &providerDispatch{}}
	if in.request != nil {
		action.dispatch.delivery.Bind(in.request.Request)
	}
	if in.base != nil {
		action.baseAuthor = in.base.author
	}
	writes <- action
}

func (s *voiceService) queueTransition(kind providerActionKind) {
	in := s.input
	if in.stop != nil {
		in.stop()
	}
	in.transition = kind
	in.transitionDispatch = &providerDispatch{}
	if kind == providerCommit && in.request != nil {
		in.transitionDispatch.delivery.Bind(in.request.Request)
	}
	now := s.config.inputNow
	if now == nil {
		now = time.Now
	}
	in.cutoff = inputCutoff{at: now().Add(inputTimeout), now: now}
	in.deadline, in.stop = s.deadline(time.Until(in.cutoff.at))
	id := providerActionID{kind: kind, turn: in.token}
	var dcs *dcsTurn
	if kind == providerCommit {
		in.origin.characterState("thinking")
		if in.base == nil {
			in.clientTurn = s.clientActivityTurn(in.origin)
			if s.config.clientPolicy && (s.activities.unavailableClient != "" ||
				s.activities.client != nil && in.clientTurn == nil) {
				s.loseReason("activity_unavailable")
				return
			}
		}
		if owner := s.operation.activityOwner; owner != nil && (in.clientTurn == nil || in.clientTurn.activity != owner) {
			s.loseReason("activity_owner_required")
			return
		}
	}
	if kind == providerCommit {
		if in.activityRevision != s.activities.selection.Revision && s.guidance != nil {
			s.rejectUnsentCommit(in)
			return
		}
		if in.origin != nil && in.origin.attachment != nil && s.baseTurnApplies(in.origin) && !s.ensureGeneralInstructions() {
			if s.input == in {
				s.rejectUnsentCommit(in)
			}
			return
		}
		dcs = s.composeVoiceTurn(in)
		if dcs != nil && in.request != nil {
			dcs.dispatch.delivery.Bind(in.request.Request)
		}
		if s.guidance != nil && s.guidance.activity == "dcs" && (dcs == nil || dcs.catalog == nil || !dcs.catalog.registered || dcs.catalog.definitionRevision == "") {
			if dcs != nil {
				dcs.retire()
			}
			s.rejectUnsentCommit(in)
			return
		}
		if s.guidance != nil && in.clientTurn == nil {
			if !s.guidance.valid() {
				s.rejectInstructionWrite(in.token)
				return
			}
			if dcs != nil {
				dcs.guidance = s.guidance
				if observe := s.config.observeSelectedRelay; observe != nil {
					for peer := range s.peers {
						if relay := peer.coreRelay; peer.corePublicationReady() && relay.binding == s.activities.selection.Core {
							observe(relay)
						}
					}
				}
			}
		}
		if in.activityRevision == s.activities.selection.Revision {
			s.operation.bindPreviousTimer(in, dcs)
		} else {
			s.operation.previousTimer = timerReference{}
		}
		in.dcs = dcs
		in.memory = s.admitMemory(in)
		if s.guidance != nil && dcs == nil && in.memory == nil {
			s.rejectUnsentCommit(in)
			return
		}
		if s.guidance != nil && in.memory != nil {
			s.operation.memoryContext = in.memory.scope
		}
		in.commitContext = s.operation.memoryContext
		if s.config.mode == "general" && in.origin.shared && s.activities.selection.ID == "" && in.clientTurn == nil && s.activities.unavailableClient == "" {
			in.generalExchange = in.token
		}
	}
	if kind == providerClear {
		in.memory = nil
	}
	route := dcs.providerRoute()
	if in.clientTurn != nil {
		route = in.clientTurn
	}
	s.operation.writes <- providerAction{
		general:          in.general,
		providerActionID: id, dispatch: in.transitionDispatch, cutoff: in.cutoff, route: route, memory: in.memory, memoryEnabled: in.memory != nil,
		timerTools: dcs != nil && dcs.base == nil && s.config.respondsOnCommit,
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
	if in.request != nil {
		in.request.Cancel()
	}
	// The Grok writer can already be preparing session.update. Retire
	// captured facts before waiting for the staged audio clear receipt.
	if in.dcs != nil && in.dcs.catalog != nil && in.dcs.catalog.observations {
		in.dcs.retire()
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
	if s.current == p && p.epoch == in.epoch {
		p.characterState("idle")
	}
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
	// The ordered provider lane owns one committed input across its continuations.
	var pinned *general.Snapshot
	var turn uint64
	for {
		select {
		case <-op.ctx.Done():
			return
		case action := <-op.writes:
			if action.kind == providerClearInstructions {
				if err := stream.writeAction(op.ctx, action); err != nil {
					s.post(op.ctx, providerFailure{operation: op})
					return
				}
				continue
			}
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
				if id.kind == providerProgramReceipt {
					s.post(op.ctx, receiptWritten{op, action.dispatch})
				}
				action.dispatch.cancel()
				if observe := s.config.afterProviderWrite; observe != nil {
					observe(id, action.dispatch.started())
				}
				if action.isInterruption() {
					s.post(op.ctx, interruptionWriteResult{op: op, action: action, err: context.Canceled})
				} else {
					s.post(op.ctx, providerWriteFailure{op: op, id: id, unsent: true, expiredAdmission: action.deliveryInstructions()})
				}
				continue
			}
			if !op.activityAuthorized() {
				action.dispatch.cancel()
				if observe := s.config.afterProviderWrite; observe != nil {
					observe(id, action.dispatch.started())
				}
				s.post(s.ctx, providerFailure{operation: op})
				return
			}
			dcs, _ := action.route.(*dcsTurn)
			author := action.baseAuthor
			if dcs != nil && dcs.base != nil && (action.kind == providerCommit || action.kind == providerCreate) {
				author = dcs.base.author
			}
			if author != nil {
				action.dispatch.requireAuthorization(func() bool { return op.activityAuthorized() && author.active() })
			} else if op.activityOwner != nil {
				action.dispatch.requireAuthorization(op.activityAuthorized)
			}
			if action.tool != nil && dcs != nil && dcs.actionAuthorityRevoked() {
				return
			}
			if action.kind == providerCreate || action.kind == providerCommit {
				if action.kind == providerCommit {
					turn, pinned = action.turn, action.general
				}
				if action.turn == turn {
					action.general = pinned
				}
				action = s.providerInteraction(op, action)
			}
			err := stream.writeAction(op.ctx, action)
			if id.kind == providerProgramReceipt {
				s.post(op.ctx, receiptWritten{op, action.dispatch})
			}
			if observe := s.config.afterProviderWrite; observe != nil {
				observe(id, action.dispatch.started())
			}
			if err != nil && (id.kind == providerCommit || id.kind == providerCreate) {
				if scope := action.dispatch.inherited; scope != nil && scope.guidance == nil && !scope.registry.IsCurrent() {
					s.post(op.ctx, providerFailure{operation: op})
					return
				}
			}
			if !op.activityAuthorized() {
				s.post(s.ctx, providerFailure{operation: op})
				return
			}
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
				unsent := !action.dispatch.started()
				baseRetired := id.kind == providerCreate && author != nil && (!author.active() || !action.baseResultAuthorized()) &&
					(errors.Is(err, errBaseContinuationRetired) || unsent && errors.Is(err, context.Canceled))
				var expired *instructionSet
				if errors.Is(err, context.Canceled) {
					expired = action.deliveryInstructions()
				}
				s.post(op.ctx, providerWriteFailure{op: op, id: id, expiredAdmission: expired, unsent: unsent, baseRetired: baseRetired, dispatch: action.dispatch, memoryRetired: action.memory != nil && action.memory.scope.expired.Load() && errors.Is(err, context.Canceled)})
			}
		}
	}
}

func (s *voiceService) beginProviderWrite(action providerAction) bool {
	id := action.providerActionID
	if id.kind == providerCommit || id.kind == providerCreate {
		if !s.guidance.valid() {
			s.retainUnsentReminder(id.turn)
			s.rejectInstructionWrite(id.turn)
			return false
		}
		action.dispatch.inherited = s.operation.memoryContext
	}
	if action.isInterruption() {
		return s.beginInterruptionWrite(action)
	}
	if id.kind == providerProgramReceipt {
		if !action.dispatch.delivery.Eligible() {
			return false
		}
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
		if !g.tools.BindDelivery(s.requestScope(g), &action.dispatch.delivery) {
			action.dispatch.cancel()
			if !g.retired && !s.currentRequest(g) {
				s.settleRetiredBaseResponse(g, true)
			}
			return false
		}
		if provider, ok := s.operation.provider.(*realtimeProvider); ok {
			g.outsideConversation = provider.outsideConversation(action)
		}
		// An independent announcement takes its delivery context at the
		// same point as the writer, after any completed registry refresh.
		if action.announcement {
			g.announcement = true
			g.memoryContext = action.dispatch.inherited
		}
		// All continuations inherit the admitting turn even if they do not
		// offer Memory tools or use a registered route.
		if g.memory != nil && g.memory.scope != nil {
			action.dispatch.origin = g.memory.scope.guidance
			if s.settleInstructionTurn(action.dispatch.origin, id.turn) {
				return false
			}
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
	if e.unsent && e.expiredAdmission != nil && !e.expiredAdmission.valid() {
		s.retainUnsentReminder(e.id.turn)
	}
	if s.settleInstructionTurn(e.expiredAdmission, e.id.turn) {
		return
	}
	if !s.guidance.valid() {
		s.rejectInstructionWrite(e.id.turn)
		return
	}
	if e.baseRetired {
		if g := s.generation; g != nil && g.token == e.id.turn {
			unsentInitial := e.unsent && e.dispatch != nil && e.dispatch == g.baseInitialCreate
			s.settleRetiredBaseResponse(g, unsentInitial)
		}
		return
	}
	if g := s.generation; g != nil && g.token == e.id.turn && g.retired && g.memory != nil && g.memory.scope.expired.Load() && e.id.kind == providerCreate && e.memoryRetired {
		s.finishGeneration()
		return
	}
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
	// Transcription still commits input to the provider conversation. Keep
	// the item on the original Activity lifetime even if End races its ACK.
	if in.isolatedActivity {
		if in.memory != nil && in.memory.scope.lifetime != nil && in.memory.scope.lifetime == s.memoryScope {
			s.rememberScopedItem(in.memory.scope.lifetime, f.item)
		} else {
			s.discardRejectedItem(f.item)
		}
	}
	// A matching commit receipt retires the input deadline. A superseded
	// commit can still produce a reply, but cannot authorize delivery.
	if in.request == nil {
		s.settleInputReply("not_ready", "media_not_ready")
		s.finishDiscard(in)
		return
	}
	expiredGuidance := in.commitContext != nil && !in.commitContext.guidance.valid()
	obsolete := expiredGuidance || !s.ownsInput(in.request, in.origin)
	if expiredGuidance {
		s.settleInputReply("not_ready", "activity_unavailable")
	} else if obsolete {
		s.settleInputReply("not_ready", "media_not_ready")
	}
	// Sending the rejection can detach the peer and end its operation.
	// Only a surviving provider can generate an automatic response.
	if s.input != in {
		return
	}
	dcs, clientTurn := in.dcs, in.clientTurn
	in.dcs, in.clientTurn = nil, nil
	if obsolete {
		in.request.Cancel()
		s.finishDiscard(in)
	} else {
		s.finishInput()
	}
	if s.operation == nil || s.operation != in.request.operation {
		if clientTurn != nil {
			clientTurn.cancel()
		}
		if dcs != nil {
			dcs.retire()
		}
		return
	}
	p := in.origin
	var g *generation
	if s.config.respondsOnCommit {
		// This commit can generate a reply even if the client has detached.
		// Retain the original delivery epoch so the reply can be cancelled.
		g = s.generationFor(in.request)
		g.epoch = in.epoch
		g.memoryContext = in.commitContext
		g.clientTurn = clientTurn
	}
	keepInputID := dcs != nil && (!dcs.commonOnly || in.base != nil && !s.config.respondsOnCommit)
	retireTurn := func() {
		if clientTurn != nil {
			clientTurn.cancel()
		}
		if dcs != nil {
			dcs.retire()
		}
		if obsolete {
			// A rejected commit is not an accepted part of the conversation.
			// An automatic reply may still arrive on the original connection.
			s.discardRejectedItem(f.item)
			if g != nil {
				g.rejectedCommit = true
			}
		} else if keepInputID {
			s.rememberRetiredDCSItem(f.item)
		}
	}
	if s.current != p || p.epoch != in.epoch || !p.ready || in.reply == nil || dcs != nil && dcs.ctx.Err() != nil {
		if g != nil {
			g.retire()
		}
		retireTurn()
		if expiredGuidance && !s.guidance.valid() {
			s.rejectInstructionWrite(in.token)
		}
		return
	}
	if in.base != nil && !in.base.author.active() && !s.config.respondsOnCommit {
		retireTurn()
		if p.reply(*in.reply, "not_ready", "definition_required") != nil {
			s.detach(p)
		}
		return
	}
	if err := p.reply(*in.reply, "ok", "output_active"); err != nil {
		retireTurn()
		s.detach(p)
		return
	}
	if g == nil {
		g = s.generationFor(in.request)
	}
	g.spatialUtterance, g.spatialOperation = in.utterance, s.state.id
	if dcs != nil && dcs.catalog != nil {
		g.activityBound = true
		g.activityRevision, g.activityCore, g.activityPublication = dcs.catalog.revision, dcs.catalog.core, dcs.catalog.publication
	}
	g.dcs = dcs
	g.memory = in.memory
	if in.generalExchange != 0 {
		s.rememberMemoryItem(g, f.item)
	}
	g.maintenanceRef = memory.PrimaryReference(in.memoryPins)
	g.generalExchange = in.generalExchange
	// A commit-driven response already has its provider context. Never
	// relabel it with the restored General scope on a delayed acknowledgement.
	if s.config.respondsOnCommit && !g.memoryContext.valid() {
		g.retire()
		retireTurn()
		return
	}
	g.base = in.base
	if g.base != nil {
		g.activityRevision, g.clock = in.activityRevision, in.clock
		g.baseInitialCreate = g.createDispatch
	}
	g.clientTurn = clientTurn
	if in.programReply != nil {
		g.program.beginReply(in.programReply)
		g.stop()
		g.deadline, g.stop = s.deadline(5 * time.Second)
	}
	if keepInputID {
		g.dcsInputItem = f.item
	}
	op := s.operation
	pilot := &pilotTurn{owner: in.request.Request, generalExchange: in.generalExchange, origin: p, epoch: in.epoch, delivery: &deliveryEpoch{}, item: f.item}
	s.pilot = pilot
	if text, ok := in.provisional[f.item]; ok {
		s.receivePilotFinal(providerFact{item: f.item, text: text, reliableASR: in.provisionalASR[f.item]})
	}
	// A queued final can detach the peer and retire its operation.
	if op == nil || s.operation != op || s.current != p || p.epoch != in.epoch ||
		s.generation != g || g.retired || s.pilot != pilot || g.createDispatch == nil {
		return
	}
	if s.trainingActive() || g.clientTurn != nil && g.clientTurn.activity.definition.driven {
		return // The owner handles the committed turn after the final transcript.
	}
	if in.programReply != nil {
		return // Confirmation turns never request a model response.
	}
	action := providerAction{providerActionID: providerActionID{kind: providerCreate, turn: in.token}, dispatch: g.createDispatch, route: g.dcs.providerRoute(), memory: g.memory, memoryEnabled: g.memory != nil}
	if g.clientTurn != nil {
		action.route = g.clientTurn
		op.writes <- action
		return
	}
	if realtime, ok := op.provider.(*realtimeProvider); ok && !realtime.grok && s.config.mode == "general" && p.capabilityAccess() {
		if g.base == nil {
			g.clock = p.deviceClock()
			if g.clock.publication != nil {
				action.clockTool = deviceClockTool
				if p.activityAccess() && (g.activityCore == nil || !g.activityCore.available) {
					action.clockTool = deviceClockFallbackTool
				}
			}
		}
		if p.programAccess() {
			action.programTool = s.offerSavedPrograms(g)
		}
	}
	if realtime, ok := op.provider.(*realtimeProvider); ok && !realtime.grok && g.base == nil {
		mode := s.config.mode
		action.timerTools = mode == "general" || mode == "dcs"
	}
	if offers := s.config.turnPolicy.ConversationTools; g.base == nil && offers != nil && p.activityAccess() &&
		p.capabilityEnrollment.active() && s.config.mode == "general" {
		if realtime, ok := op.provider.(*realtimeProvider); ok && !realtime.grok {
			action.rioTools = offers
		}
	}
	if action.route == nil && in.preference.Observe != nil {
		action.preference = in.preference
		in.preference.Observe()
	}
	op.writes <- action
}

func (s *voiceService) discardRejectedItem(id string) {
	if s.operation == nil || id == "" {
		return
	}
	if provider, ok := s.operation.provider.(*realtimeProvider); ok {
		provider.rememberDCSHistory(id)
		provider.retiredInputPending.Store(true)
	}
}

func (s *voiceService) rememberRetiredDCSItem(item string) {
	if s.generation != nil && s.generation.dcs != nil && s.generation.dcs.commonOnly && s.generation.base == nil {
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
	return &dcsOutputHistory{owner: owner, pilotItem: g.dcsInputItem, items: items, part: g.progress.part,
		observation: g.dcs.currentObservation(), actionSent: actionSent}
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
	// A protected relay read carries its own publication even in General mode.
	if (s.config.dcs == nil && c.delivery.coreRelaySpeech.relay == nil && c.delivery.observationSpeech.relay == nil) || c.epoch.dcsRetirement != nil {
		return
	}
	history := c.delivery.dcsHistory
	owner := dcsOutputOwner{operation: s.operation, peer: c.origin, epoch: c.epoch}
	g := s.generation
	ownedGeneration := g != nil && g.dcs != nil && g.origin == c.origin && g.epoch == c.epoch &&
		g.token == c.delivery.token && g.response == c.delivery.response && g.progress.part == c.delivery.part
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
	history := r.history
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
	if report, ok := r.takeRecoveredStop(); ok {
		s.rememberDCSStopEdit(history.part, report)
	}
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
		if r.delivery.complete.Load() && r.delivery.coreRelaySpeech == (coreRelayReadSpeech{}) && r.delivery.observationSpeech == (coreRelayReadSpeech{}) {
			return
		}
		played = r.delivery.confirmedPlayback(r.reported)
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
		if pending, retained := op.handoffPilotFinals[f.item]; retained {
			if !pending.published && op.sharedID == s.shared.ID() {
				pending.published = true
				op.handoffPilotFinals[f.item] = pending
				s.recordExchange(object{"type": "transcript", "operation_id": op.state.id, "speaker": "pilot", "text": f.text, "final": true}, nil, pending.generalExchange)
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
	if g := s.generation; g != nil && g.origin == pilot.origin && g.epoch == pilot.epoch && s.handleSavedProgramReply(g, pilot, m) {
		return
	}
	if !pilot.origin.shared {
		if err := pilot.origin.enqueue(deliveryItem{message: m, epoch: pilot.epoch, turn: pilot.delivery}); err != nil {
			s.detach(pilot.origin)
		}
	}
	s.recordExchange(m, nil, pilot.generalExchange)
	if selection := pilot.selection; selection != nil && s.current == pilot.origin && !pilot.epoch.revoked.Load() && !pilot.delivery.revoked.Load() {
		pilot.selection = nil
		s.checkSelection(pilot, *selection)
	}
	if s.current != pilot.origin {
		return
	}
	if g := s.generation; g != nil && g.tools.AfterPilot() != nil {
		s.resumeDeviceRead(g)
		return
	}
	if g := s.generation; g != nil && g.program.pending() {
		s.settleSavedProgramProposal(g)
		return
	}
	if s.trainingActive() {
		s.routeTraining(s.generation, f.text)
		return
	}
	if s.ownerTurnFinal(s.generation, f.text) {
		return
	}
}

// Retiring the author can discard a response while another peer still owns voice.
func (s *voiceService) settleRetiredBaseResponse(g *generation, abandonedProposal bool) {
	if s.retireResponse(g, abandonedProposal) && g.origin.status("response_completed") != nil {
		s.detach(g.origin)
	}
}

// retireResponse reports whether the current peer can receive completion.
func (s *voiceService) retireResponse(g *generation, abandonedProposal bool) bool {
	p := g.origin
	current := s.current == p && p.epoch == g.epoch && !g.retired
	if current && p.output != 0 && p.delivery != nil && p.delivery.token == g.token {
		g.progress.terminal = true
		s.withdrawDCSOutput(p)
		return false
	}
	if abandonedProposal {
		s.rememberRetiredDCSItem(g.dcsInputItem)
		for _, item := range g.dcsTerminalItems {
			s.rememberRetiredDCSItem(item)
		}
	}
	s.finishGeneration()
	return current
}

func (s *voiceService) finishGeneration() {
	if s.generation != nil {
		s.generation.memory.stopLookup()
		s.retireQueuedClockReads(s.generation)
		if s.generation.clientTurn != nil {
			s.generation.clientTurn.cancel()
		}
		if s.generation.dcs != nil {
			s.generation.dcs.retire()
		}
		if s.generation.deviceReadTimer != nil {
			s.generation.deviceReadTimer.Stop()
		}
		if s.generation.cancelActivitySpeech != nil {
			s.generation.cancelActivitySpeech()
		}
		if s.generation.createDispatch != nil {
			unsent := s.generation.createDispatch.cancel()
			s.operation.settleMissionSpeech(s.generation.missionSpeech, unsent)
			s.operation.settleReminder(s.generation, false)
		}
		if s.generation.cancelWrite != nil {
			s.generation.cancelWrite.cancel()
		}
		s.generation.retireTools()
		s.generation.stop()
		s.generation = nil
	}
}

func (op *voiceOperation) activityPlaybackFailureReason() string {
	if op != nil && op.activityOwner != nil {
		return "activity_playback_unavailable"
	}
	return "provider_lost"
}

func (s *voiceService) lose() { s.loseReason("provider_lost") }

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
		if staged {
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

func (s *voiceService) recordProviderHistory(f providerFact) {
	scope := f.historyOwner
	if g := s.generation; scope == nil && g != nil && g.token == f.token && g.response != "" && g.response == f.response {
		scope = g.historyScope()
	}
	if scope != nil && (scope.activity != "" || scope.guidance != nil) && f.kind != factInvalid {
		for _, id := range f.terminalIDs {
			s.rememberScopedItem(scope, id)
		}
		if f.kind == factAssistantItem {
			s.rememberScopedItem(scope, f.item)
		}
		s.rememberScopedItem(scope, f.part.item)
		if f.tool != nil {
			s.rememberScopedItem(scope, f.tool.ItemID)
		}
	}
}

// Input and edit receipts settle an existing write. Their handlers check
// the original dispatch even when no new delivery is authorized.
func (s *voiceService) acceptProviderFact(f providerFact) bool {
	// Disposal follows the original response even after withdrawal has
	// fenced delivery and discarded its generation.
	if f.historyDone != nil {
		defer f.historyDone()
	}
	s.recordProviderHistory(f)
	switch f.kind {
	case factCommitted, factCleared, factInputError, factHistoryEdited, factHistoryRejected:
		return true
	}
	if s.guidance.valid() {
		return true
	}
	if !s.recordPendingNoticeIdentity(f) {
		s.rejectInstructionWrite(f.token)
	}
	// After applying the withdrawal, keep only receipts needed to drain
	// the rejected automatic response on the surviving operation.
	if g := s.generation; g != nil && g.rejectedCommit && g.retired && f.token == g.token {
		switch f.kind {
		case factCreated:
			return g.response == ""
		case factAssistantItem, factPCM, factPartDone, factTerminal, factEndConversation, factScopedTool, factDeviceClock, factSavedProgram, factRioConversationTool:
			return g.response != "" && g.response == f.response
		}
	}
	return false
}

// Metadata can identify a submitted notice without authorizing playback.
// Payload and terminal events must still take the rejection path during
// refresh. Never retain their contents to replay after installation.
func (s *voiceService) recordPendingNoticeIdentity(f providerFact) bool {
	g := s.generation
	if g == nil || g.token != f.token || g.retired || !s.submittedGeneralNotice() ||
		!s.operation.activityAuthorized() || !s.awaitingInstructionRefresh() {
		return false
	}
	switch f.kind {
	case factCreated:
		s.identifyResponse(g, f.response)
		return true
	case factAssistantItem:
		// The item ID was already recorded for cleanup above.
		return true
	}
	return false
}

func (s *voiceService) identifyResponse(g *generation, id string) {
	if g.response == "" {
		g.response = id
		s.cancelRetiredGeneration(g)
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
	if !g.retired && !g.memoryContext.valid() {
		if s.settleInstructionTurn(g.memoryContext.guidance, g.token) {
			return
		}
		s.lose()
		return
	}
	// Provider history includes text-only and cancelled items even when
	// there is no audio part. Capture them before any terminal early return.
	if g.response != "" && g.response == f.response && f.kind != factInvalid {
		for _, id := range f.terminalIDs {
			s.rememberMemoryItem(g, id)
		}
		if f.kind == factTerminal {
			s.rememberMemoryItem(g, f.part.item)
		}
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
		if !g.retired && g.program.clarifying() {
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
		s.identifyResponse(g, f.response)
		return
	}
	if g.response == "" || g.response != f.response {
		return
	}
	p := s.current
	if !g.retired && p == g.origin && p.epoch == g.epoch && g.base != nil && !g.base.author.active() &&
		(f.kind == factEndConversation || f.kind == factSavedProgram || f.kind == factRioConversationTool) {
		g.dcsTerminalItems = f.terminalIDs
		s.settleRetiredBaseResponse(g, true)
		return
	}
	if g.retired || p != g.origin || p.epoch != g.epoch {
		if g.rejectedCommit {
			for _, id := range f.terminalIDs {
				s.discardRejectedItem(id)
			}
			s.discardRejectedItem(f.part.item)
		}
		if f.kind == factEndConversation {
			s.completeRetiredHistory(g, f.part)
			s.finishGeneration()
			return
		}
		if f.kind == factTerminal || f.kind == factScopedTool || f.kind == factDeviceClock ||
			f.kind == factSavedProgram || f.kind == factRioConversationTool {
			if g.progress.part.item != "" && g.progress.part != f.part && (!f.cancelled || f.part.item != "") {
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
	if g.program.clarifying() && f.kind != factSavedProgram {
		if f.kind == factTerminal {
			s.retrySavedProgramClarification(g)
		}
		return
	}
	switch f.kind {
	case factSavedProgram:
		if !g.progress.terminal && g.progress.part.item == "" && f.part.item == "" && g.program.propose(f.program) {
			if s.pilot != nil && s.pilot.published {
				s.settleSavedProgramProposal(g)
			} else {
				g.dcsTerminalItems = f.terminalIDs
				g.progress.terminal = true
			}
		} else if !g.progress.terminal {
			s.lose()
		}
		return
	case factEndConversation:
		if g.progress.terminal {
			return
		}
		// End uses the delivered playback state, even if the provider
		// omits already streamed audio from the terminal.
		g.progress.terminal = true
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
	case factObservationWithdrawn:
		s.withdrawDCSOutput(p)
	case factPCM:
		s.rememberMemoryItem(g, f.part.item)
		if len(f.pcm)/2 > maxID-p.outputSamples || !g.progress.acceptPCM(f.part) {
			s.lose()
			return
		}
		if err := s.outputPCM(p, g, f.pcm); err != nil {
			s.detach(p)
		}
	case factPartDone:
		if !g.progress.finishPart(f.part) {
			return
		}
	case factRioConversationTool, factDeviceClock, factScopedTool:
		if !g.tools.Accepts(f.tool, g.response) {
			return
		}
		if !s.currentRequest(g) {
			g.dcsTerminalItems = f.terminalIDs
			s.settleRetiredBaseResponse(g, true)
			return
		}
		if f.kind == factScopedTool && g.clientTurn != nil {
			s.admitClientActivityTool(g, f.tool)
			return
		}
		if f.kind == factRioConversationTool {
			if g.progress.terminal || g.progress.part != f.part {
				s.lose()
				return
			}
			if !f.memoryCall {
				registeredClock := g.base != nil && g.base.general && g.base.primitives[f.tool.Name] == "device_clock" && g.allowsSaveRead()
				if f.part.item != "" || (g.memory != nil && g.memory.calls > 0 && !registeredClock) {
					s.lose()
					return
				}
				s.dispatchRioConversationTool(g, f.tool)
				return
			}
			if f.part.item == "" {
				s.startMemory(g, f.tool)
				return
			}
			if !g.tools.QueueMemory(f.tool) {
				s.lose()
				return
			}
		} else if f.kind == factDeviceClock {
			if g.progress.terminal {
				return
			}
			if g.progress.part.item == "" {
				s.dispatchDeviceClock(g, f.tool)
				return
			}
			if !g.tools.QueueClock(f.tool) {
				return
			}
		} else {
			if g.progress.terminal {
				return
			}
			if g.dcs == nil || (g.progress.part.item != "" && g.progress.part != f.part) ||
				!g.tools.Admit(f.tool, g.dcs.allowsFollowupRead, g.progress.part.item != "") {
				s.lose()
				return
			}
			if g.progress.part.item == "" {
				// The terminal identifies the item but supplies no PCM.
				s.rememberRetiredDCSItem(f.part.item)
				s.dispatchDCSTool(g, f.tool)
				return
			}
		}
		fallthrough
	case factTerminal:
		if g.progress.terminal {
			return
		}
		if f.cancelled || g.progress.part != f.part {
			s.lose()
			return
		}
		if f.part.item == "" {
			if !g.program.verifyReadBack(s.programRequest, nil, "") {
				s.programRequest = nil
			}
			s.finishGeneration()
			p.characterState("idle")
			if p.status("response_completed") != nil {
				s.detach(p)
			}
			return
		}
		if p.delivery != nil {
			p.delivery.itemVerified = true
			if !g.program.verifyReadBack(s.programRequest, p.delivery, f.text) {
				s.programRequest = nil
			}
		}
		g.progress.finish(f.part, f.text)
		g.dcsTerminalItems = f.terminalIDs
	}
	if s.current == p && g.progress.takeCompletion() {
		if g.dcs != nil && p.delivery != nil {
			p.delivery.dcsHistory = g.outputHistory(s.operation, g.dcsTerminalItems)
		}
		completion := deliveryItem{
			epoch: g.epoch, completed: p.delivery, memory: g.memoryContext,
			message: object{"type": "output_done", "operation_id": p.id(), "output_id": p.output, "final_samples": p.outputSamples},
		}
		if d := p.delivery; !g.program.readingBack() && g.progress.finalTranscript != "" && p.ready && p.output != 0 &&
			d != nil && d.token == g.token && d.response == g.response && d.part == g.progress.terminalPart {
			completion.transcript = object{"type": "transcript", "operation_id": p.id(),
				"speaker": "rio", "text": g.progress.finalTranscript, "final": true}
			if output := g.activityOutput; output != nil && output.role != "" {
				completion.transcript["speaker_role"] = output.role
				if output.modelAudio != nil {
					output.transcript, completion.transcript = completion.transcript, nil
				}
			}
		}
		if p.delivery != nil && p.delivery.character != nil {
			done := object{"type": "output_done", "operation_id": p.id(), "output_id": p.output, "final_samples": p.outputSamples}
			if completion.transcript != nil {
				done["transcript"] = completion.transcript["text"]
			}
			completion.characterDone = done
		}
		// Shared peers display the ordered record, while the existing media
		// queue still delivers completion independently.
		if observe := s.config.observePreamble; observe != nil {
			observe(g.tools.WaitingForAudio())
		}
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
			s.recordExchange(transcript, s.completedMemory(g.memoryContext), g.generalExchange)
			// A transcript does not establish that a memory conflict was resolved.
		}
		if !g.tools.WaitingForAudio() {
			s.finishGeneration()
		}
	}
}

func (s *voiceService) dispatchDCSTool(g *generation, call *calls.Call) {
	if !g.dcs.readOnly(call.Name) && !g.dcs.isTurnLocalRead(call) {
		g.dcsActionItem = call.ItemID
	}
	g.response = ""
	g.createDispatch = g.newDispatch()
	op := s.operation
	reserved := g.dcs.reservesOutcome(call)
	s.expireOutcomes(time.Now())
	if reserved && s.pendingOutcomes+len(s.outcomes) >= maxDCSOutcomes {
		g.tools.Settle(call)
		s.operation.writes <- providerAction{
			providerActionID: providerActionID{kind: providerCreate, turn: g.token},
			dispatch:         g.createDispatch, route: g.dcs.providerRoute(), tool: call, toolResult: dcsOutcome("rejected", "outcomes_capacity"),
		}
		return
	}
	if reserved {
		s.pendingOutcomes++
	}
	if op.application != nil {
		g.applicationCall = g.dcs.applicationCall(call)
		op.application.StartTool(g.applicationCall)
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
	if g == nil || g.origin != p || g.epoch != p.epoch || !g.tools.WaitingForAudio() {
		return
	}
	if !s.currentRequest(g) || !s.operation.activityAuthorized() || g.dcs != nil && g.dcs.actionAuthorityRevoked() {
		s.finishGeneration()
		return
	}
	// The registered author can leave while a different peer plays the preamble.
	if g.tools.MemoryWaiting() && g.base != nil && !g.base.author.active() {
		s.settleRetiredBaseResponse(g, true)
		return
	}
	// The continuation owns a new output. Wait for the previous output to drain
	// so its response and part remain available for interruption and retirement.
	call, clockCall, memory := g.tools.DrainAudio()
	// The pilot item belongs to the discussion already heard in the first output.
	g.dcsInputItem = ""
	g.progress = responseProgress{}
	g.dcsTerminalItems = nil
	p.delivery = nil
	if memory != nil {
		s.startMemory(g, memory)
	} else if call != nil {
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

func (s *voiceService) retireMemoryOutput(e memoryOutputExpired) {
	p := e.peer
	if s.current == p && s.operation != nil && p.output != 0 && p.delivery == e.state && p.epoch == e.state.mediaEpoch {
		s.withdrawDCSOutput(p)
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
		// The peer still owns the playback slot after output_done until
		// it reports completion or receives the original output abort.
		d := p.delivery
		retired := d.owner != nil && !d.owner.Live()
		if p.enqueue(deliveryItem{message: abort, abort: d, abortAfterDone: retired || d.memory != nil || d.coreRelaySpeech != (coreRelayReadSpeech{}) || d.observationSpeech != (coreRelayReadSpeech{}) || d.dcsHistory != nil}) != nil {
			s.detach(p)
			return
		}
		// The allocated output is retired even if its first write has not yet
		// recorded publication. An in-flight frame can still reach playback.
		s.operation.interrupt.rememberRetiredPlayback(p.output)
		// Preserve the original lane and confirmed position until settlement,
		// including when output_done has already retired the generation.
		s.retireActivityDelivery(p)
		p.retirePlayback()
	}
	if s.revokeDelivery(p) != nil || p.status("context_changed") != nil {
		s.detach(p)
	}
}

func (s *voiceService) outputPCM(p *voiceAttachment, g *generation, pcm []byte) error {
	if len(pcm) == 0 || len(pcm)%2 != 0 || len(pcm)/2 > maxID-p.outputSamples {
		return errWire
	}
	if g.memoryContext != nil && g.memoryContext.activity != "" && !g.memoryContext.audience[p] {
		return errWire
	}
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
		_, verified := g.assistantItems[g.progress.part.item]
		p.delivery = &deliveryState{owner: g.tools.Owner, memory: g.memoryContext, mediaEpoch: g.epoch, token: g.token,
			response: g.response, part: g.progress.part, itemVerified: verified, coreRelaySpeech: g.coreRelaySpeech, observationSpeech: g.observationSpeech(), relayProofs: g.relayProofs}
		if g.clientTurn != nil {
			p.delivery.clientActivity = g.clientTurn.activity
		}
		p.delivery.activityOutput = g.activityOutput
		if c := p.epoch.character; c != nil && c.phase == "ready" && g.characterEligible() {
			p.delivery.character = c
			c.phase = "busy"
			c.output = p.output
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
	if ws, ok := conn.(*voiceSocket); ok {
		return ws.writeText(message, timeout)
	}
	if err := conn.SetWriteDeadline(time.Now().Add(timeout)); err != nil {
		return err
	}
	return encode(conn, message)
}

// startRole accepts a caller-authorized cue on the serialized service owner.
// The caller owns current-turn authorization; this checks operation and epoch.
func (s *voiceService) startActivityPlaybackDeadline(op *voiceOperation) {
	now := time.Now
	if s.config.activityPlaybackNow != nil {
		now = s.config.activityPlaybackNow
	}
	op.activityPlaybackCutoff = now().Add(60 * time.Second)
	if s.config.activityPlaybackTimer != nil {
		op.activityPlaybackDeadline, op.stopActivityPlaybackDeadline = s.config.activityPlaybackTimer(60 * time.Second)
	} else {
		timer := time.NewTimer(60 * time.Second)
		op.activityPlaybackDeadline, op.stopActivityPlaybackDeadline = timer.C, func() { timer.Stop() }
	}
}

func (s *voiceService) activityPlaybackNow() time.Time {
	if s.config.activityPlaybackNow != nil {
		return s.config.activityPlaybackNow()
	}
	return time.Now()
}
func (s *voiceService) stopActivityPlaybackTimer(op *voiceOperation) {
	if op.stopActivityPlaybackDeadline != nil {
		op.stopActivityPlaybackDeadline()
		op.stopActivityPlaybackDeadline = nil
	}
	op.activityPlaybackDeadline = nil

}

func (s *voiceService) activityPlaybackTimedOut() bool {
	op := s.operation
	if op == nil || op.activityPlaybackDeadline == nil {
		return false
	}
	if !s.activityPlaybackNow().Before(op.activityPlaybackCutoff) {
		return true
	}
	select {
	case <-op.activityPlaybackDeadline:
		return true
	default:
		return false
	}
}
