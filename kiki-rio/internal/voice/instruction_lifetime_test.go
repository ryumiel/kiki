package voice

import (
	"context"
	"encoding/json"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

func TestInstructionsConversationTransitions(t *testing.T) {
	r := memoryFixture(t, memoryStation(t, "station", "guide"))
	s := &voiceService{ctx: t.Context(), memory: r}
	s.shared.Open()
	before := s.shared.ID()
	s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "owner"})
	dcs := &instructionSet{activity: "dcs"}
	s.guidance = dcs
	general := &instructionSet{refs: []instructionRef{guideRef}}
	s.generalAdmitted, s.generalVersion = true, general
	s.recordExchange(object{"type": "transcript", "speaker": "rio", "text": "old", "final": true}, nil, 1)
	// Removing the suspended declaration renews General immediately.
	s.refreshInstructions()
	if s.shared.ID() == before || len(s.shared.Snapshot()) != 0 || general.valid() || s.activities.selection.ID != "dcs" || !dcs.valid() {
		t.Fatal("suspended withdrawal changed wrong scope")
	}
	kept := s.guidance
	s.transitionConversation(explicitRestart)
	if kept.valid() || s.activities.selection.ID != "" || s.guidance != nil {
		t.Fatal("explicit restart retained DCS")
	}
}

func TestInstructionsReloadOrdering(t *testing.T) {
	src := memoryStation(t, "station", "guide")
	grantInstructions(t, src, "", guideRef)
	refs := []instructionRef{guideRef}
	for _, paused := range []bool{false, true} {
		r := memoryFixture(t, src)
		r.GeneralInstructions = refs
		ctx, cancel := context.WithCancel(t.Context())
		defer cancel()
		timer := time.NewTimer(time.Hour)
		defer timer.Stop()
		op := &voiceOperation{ctx: ctx, cancel: cancel, realTimers: map[string]*time.Timer{"independent": timer}}
		s := &voiceService{ctx: ctx, memory: r, operation: op}
		if !s.ensureGeneralInstructions() {
			t.Fatal("admission")
		}
		old := &memoryScope{registry: r, guidance: s.guidance}
		op.memoryContext = old
		if paused {
			old.retainReference(r.snapshot(ctx, "")[r.Sources[0]])
			op.generalMemory = old
			s.replaceInstructions(&instructionSet{activity: "dcs"})
			s.memoryScope = &memoryScope{registry: r, guidance: s.guidance, activity: "dcs"}
			op.memoryContext = s.memoryScope
		}
		raw, err := json.Marshal(object{"sources": []*memorySource{src}, "general_instructions": refs, "revision": "unrelated"})
		if err != nil {
			t.Fatal(err)
		}
		memoryWrite(t, r.Path(), string(raw))
		if s.admitInput(&voiceAttachment{attachment: &attachment{}}, command{}) {
			t.Fatal("admitted during reload")
		}
		next, err := reloadMemory(ctx, r.Path(), r)
		if err != nil {
			t.Fatal(err)
		}
		s.installMemoryRegistry(next)
		s.generation = &generation{token: 11, memoryContext: old, stop: func() {}}
		s.onProvider(providerFact{kind: factTerminal, token: 11})
		if s.generation != nil {
			t.Fatal("obsolete provider event remained active")
		}
		if s.operation != op || !timer.Stop() || ctx.Err() != nil || old.valid() || !op.memoryContext.valid() || !s.guidance.valid() {
			t.Fatal("wrong lifetime after reload", paused)
		}
		if paused && (op.generalMemory == nil || op.generalMemory.references.Load() == nil || !op.generalMemory.reusable(next.snapshot(ctx, ""))) {
			t.Fatal("lost General dependencies")
		}
	}
}

func TestInstructionsDeniedBeforeExclusionSave(t *testing.T) {
	src := memoryStation(t, "station", "DCS")
	grantInstructions(t, src, "dcs", guideRef)
	general := memoryStation(t, "other", "general")
	ref := instructionRef{Source: "other", Path: "guide.md", Role: "assistant"}
	grantInstructions(t, general, "", ref)
	r := memoryFixture(t, src, general)
	if err := r.designate("", []instructionRef{ref}); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	set, err := r.loadInstructions(ctx, "dcs", []instructionRef{guideRef})
	if err != nil {
		cancel()
		t.Fatal(err)
	}
	s := &voiceService{ctx: ctx, events: make(chan any), memory: r, guidance: set}
	s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "owner"})
	ticks := make(chan time.Time, 2)
	done := make(chan struct{})
	go func() { defer close(done); s.watchMemoryTicks(r, ticks) }()
	defer func() { cancel(); <-done }()
	change := func(allow bool) {
		src.AllowInstructions = allow
		raw, err := json.Marshal(object{"sources": []*memorySource{src, general}, "revision": "changed"})
		if err != nil {
			t.Fatal(err)
		}
		memoryWrite(t, r.Path(), string(raw))
		ticks <- time.Time{}
	}
	if err := os.Mkdir(r.Path()+".lock", 0700); err != nil {
		t.Fatal(err)
	}
	change(false)
	denial := awaitTestValue(t, ctx, s.events).(instructionPolicyObserved)
	if r.current() {
		t.Fatal("old registry still current")
	}
	if err := os.Remove(r.Path() + ".lock"); err != nil {
		t.Fatal(err)
	}
	change(true)
	current := awaitTestValue(t, ctx, s.events).(*memoryRegistry)
	s.applyInstructionDenials(denial.registry)
	s.installMemoryRegistry(current)
	if s.guidance != nil || s.activities.selection.ID != "" || !set.retired.Load() {
		t.Fatal("regrant resurrected old selection")
	}
}

func TestInstructionsQuietWithdrawal(t *testing.T) {
	ctx := t.Context()
	client, remote := instructionSocket(t, ctx)
	p := &realtimeProvider{conn: client}
	set := &instructionSet{activity: "dcs"}
	op := &voiceOperation{writes: make(chan providerAction, 1)}
	g := &generation{token: 1, origin: &voiceAttachment{attachment: &attachment{statusHeld: func() bool { return true }}}, stop: func() {}, dcs: &dcsTurn{guidance: set, cancelCtx: func() {}}}
	s := &voiceService{ctx: ctx, operation: op, generation: g}
	if !s.finishQuietConversationTool(g, &calls.Call{}, object{"quiet": true, "result": "ok"}) {
		t.Fatal("receipt not queued")
	}
	a := <-op.writes
	set.retire()
	if err := p.writeAction(ctx, a); err != errTurnRetired {
		t.Fatal("quiet output", err)
	}
	client.CloseNow()
	if _, _, err := remote.Read(ctx); err == nil {
		t.Fatal("quiet result escaped")
	}
}

func TestInstructionsRejectedInputCleanup(t *testing.T) {
	for _, activity := range []string{"", "dcs"} {
		t.Run("activity-"+activity, func(t *testing.T) {
			ctx, cancel := context.WithCancel(t.Context())
			defer cancel()
			timer := time.NewTimer(time.Hour)
			defer timer.Stop()
			p := &voiceAttachment{attachment: &attachment{shared: true}}
			op := &voiceOperation{ctx: ctx, cancel: cancel, writes: make(chan providerAction, 2), realTimers: map[string]*time.Timer{"independent": timer}}
			in := &inputLease{origin: p, token: 1, startedAppends: 1}
			s := &voiceService{ctx: ctx, operation: op, current: p, input: in, config: serviceConfig{mode: "general"}}
			if activity == "dcs" {
				s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "retired"})
				in.activityRevision = s.activities.selection.Revision
				s.guidance = &instructionSet{activity: "dcs"}
			} else {
				src := memoryStation(t, "station", "guide")
				grantInstructions(t, src, "", guideRef)
				s.memory = memoryFixture(t, src)
				s.memory.GeneralInstructions = []instructionRef{guideRef}
				if !s.ensureGeneralInstructions() {
					t.Fatal("initial admission")
				}
				s.memory.Retire()
			}
			s.queueTransition(providerCommit)
			if s.operation != op || len(op.writes) != 1 {
				t.Fatal("rejected commit ended operation")
			}
			clear := <-op.writes
			if clear.kind != providerClear || !s.beginProviderWrite(clear) || !clear.dispatch.start() {
				t.Fatal("clear not authorized")
			}
			f := providerFact{kind: factCleared, action: clear.providerActionID}
			if !s.acceptProviderFact(f) {
				t.Fatal("dropped clear acknowledgement")
			}
			s.onProvider(f)
			if s.input != nil || s.operation != op || !timer.Stop() || ctx.Err() != nil {
				t.Fatal("stale input or timer loss")
			}
		})
	}
}

func TestInstructionsFollowupAdmission(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	r := memoryFixture(t, memoryStation(t, "station", "guide"))
	set := &instructionSet{text: map[string]string{"assistant": "general-marker"}}
	scope := &memoryScope{registry: r, guidance: set}
	p := &voiceAttachment{attachment: &attachment{ready: true}}
	op := &voiceOperation{writes: make(chan providerAction, 2), memoryContext: scope}
	g := &generation{token: 4, origin: p, memory: &memoryTurn{scope: scope}, memoryContext: scope, stop: func() {}}
	s := &voiceService{ctx: ctx, operation: op, current: p, generation: g, guidance: set}
	s.replyRioConversationTool(g, &calls.Call{}, object{"result": "ok"})
	a := <-op.writes
	if !s.beginProviderWrite(a) {
		t.Fatal("rejected followup")
	}
	client, remote := instructionSocket(t, ctx)
	provider := &realtimeProvider{conn: client}
	if err := provider.writeAction(ctx, a); err != nil {
		t.Fatal(err)
	}
	for _, want := range []int{0, 1} {
		_, msg, err := remote.Read(ctx)
		if err != nil || strings.Count(string(msg), "general-marker") != want {
			t.Fatal(err, string(msg))
		}
	}
	receipt := providerAction{providerActionID: providerActionID{kind: providerProgramReceipt, turn: 4}, dispatch: g.receiptDispatch(), programReceipt: "proposal"}
	s.replyRioConversationTool(g, &calls.Call{}, object{"result": "ok"})
	delayed := <-op.writes
	s.replaceInstructions(&instructionSet{activity: "dcs"})
	if s.beginProviderWrite(delayed) || s.generation != nil {
		t.Fatal("delayed followup authorized")
	}
	if err := provider.writeAction(ctx, receipt); err != errTurnRetired {
		t.Fatal("late receipt", err)
	}
}

func TestInstructionsPausedGeneralCleanup(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	client, remote := instructionSocket(t, ctx)
	provider := &realtimeProvider{conn: client}
	timer := time.NewTimer(time.Hour)
	defer timer.Stop()
	op := &voiceOperation{ctx: ctx, cancel: cancel, provider: provider, realTimers: map[string]*time.Timer{"elapsed": timer}}
	s := &voiceService{ctx: ctx, operation: op, guidance: &instructionSet{activity: "dcs"}, generalVersion: &instructionSet{refs: []instructionRef{guideRef}}, generalAdmitted: true}
	s.shared.Open()
	op.sharedID = s.shared.ID()
	s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "owner"})
	provider.rememberGeneralItem("timer-call")
	provider.rememberDCSHistory("timer-call")
	cleared := make(chan error, 1)
	go func() { cleared <- provider.clearDCSHistory(ctx) }()
	_, first, err := remote.Read(ctx)
	if err != nil || !strings.Contains(string(first), "timer-call") {
		t.Fatal(err, string(first))
	}
	provider.dcsEditing.Load().ack <- struct{}{}
	if err := awaitTestValue(t, ctx, cleared); err != nil {
		t.Fatal(err)
	}
	s.rememberMemoryItem(&generation{memoryContext: &memoryScope{guidance: s.generalVersion}}, "general-answer")
	s.applyInstructionDenials(memoryBindings(&sources.Registry{}))
	if s.operation != op || op.sharedID != s.shared.ID() || ctx.Err() != nil || !timer.Stop() {
		t.Fatal("lost DCS or independent timer")
	}
	done := make(chan error, 1)
	go func() {
		done <- provider.writeAction(ctx, providerAction{providerActionID: providerActionID{kind: providerCreate, turn: 2}, dispatch: &providerDispatch{}})
	}()
	_, msg, err := remote.Read(ctx)
	if err != nil || !strings.Contains(string(msg), "conversation.item.delete") || !strings.Contains(string(msg), "general-answer") {
		t.Fatal(err, string(msg))
	}
	provider.dcsEditing.Load().ack <- struct{}{}
	if err := awaitTestValue(t, ctx, done); err != nil {
		t.Fatal(err)
	}
	_, msg, err = remote.Read(ctx)
	if err != nil || !strings.Contains(string(msg), "response.create") {
		t.Fatal(err, string(msg))
	}
}

func TestInstructionsRenewWhileClientSelected(t *testing.T) {
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	owner := &voiceAttachment{capabilityEnrollment: capabilityEnrollment{revoked: make(chan struct{})}}
	def := &clientActivityDefinition{activityDefinition: activityDefinition{id: "flight_training"}, publication: &capabilityPublication{peer: owner}, driven: true}
	client := &clientActivity{definition: def, incarnation: newConversationID(), ctx: ctx, cancel: cancel}
	op := &voiceOperation{ctx: ctx, cancel: cancel, activityOwner: client}
	s := &voiceService{ctx: ctx, operation: op, generalVersion: &instructionSet{refs: []instructionRef{guideRef}}, generalAdmitted: true}
	s.shared.Open()
	op.sharedID = s.shared.ID()
	s.activities.client = client
	sel := &s.activities.selection
	if !sel.Start(def.id, activityCoreBinding{}) || !sel.Activate(def.id) {
		t.Fatal("selection")
	}
	before := *sel
	old := op.sharedID
	s.applyInstructionDenials(memoryBindings(&sources.Registry{}))
	if s.activities.client != client || *sel != before || s.operation != op || !op.activityAuthorized() || op.sharedID == old || op.sharedID != s.shared.ID() {
		t.Fatal("General withdrawal disturbed client ownership")
	}
}

func TestInstructionsRestoreAcrossRenewal(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	client, remote := instructionSocket(t, ctx)
	p := &realtimeProvider{conn: client}
	op := &voiceOperation{ctx: ctx, cancel: cancel, origin: &voiceAttachment{attachment: &attachment{shared: true}}}
	op.setupCtx, op.stopSetup = context.WithCancel(ctx)
	s := &voiceService{ctx: ctx, operation: op, config: serviceConfig{mode: "general"}, generalVersion: &instructionSet{refs: []instructionRef{guideRef}}, generalAdmitted: true}
	defer func() { cancel(); s.workers.Wait() }()
	s.shared.Open()
	op.sharedID = s.shared.ID()
	s.recordExchange(object{"type": "transcript", "speaker": "pilot", "text": "previous", "final": true}, nil, 1)
	op.handoffPilotFinals = map[string]handoffFinal{"late": {generalExchange: 2}}
	s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "owner"})
	history := s.workingHistory(op)
	if history.scope != nil || !strings.Contains(history.text, "previous") {
		t.Fatal("missing pilot-only history")
	}
	if err := history.restore(ctx, p); err != nil {
		t.Fatal(err)
	}
	_, frame, err := remote.Read(ctx)
	if err != nil || !strings.Contains(string(frame), "rio-general-restore") {
		t.Fatal(err, string(frame))
	}
	s.applyInstructionDenials(memoryBindings(&sources.Registry{}))
	s.receivePilotFinal(providerFact{kind: factPilotFinal, item: "late", text: "old"})
	if len(s.shared.Snapshot()) != 0 {
		t.Fatal("late handoff final crossed conversation boundary")
	}
	s.setupFinished(setupResult{operation: op, provider: p})
	if op.provider != p {
		t.Fatal("provider not adopted")
	}
	verifyInstructionCleanup(t, ctx, p, remote, "rio-general-restore")
}

func TestInstructionsTerminalDuringRegistryChange(t *testing.T) {
	src := memoryStation(t, "station", "DCS")
	grantInstructions(t, src, "dcs", guideRef)
	r := memoryFixture(t, src)
	set, err := r.loadInstructions(t.Context(), "dcs", []instructionRef{guideRef})
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	client, remote := instructionSocket(t, ctx)
	p := &realtimeProvider{conn: client}
	scope := &memoryScope{registry: r, guidance: set, activity: "dcs"}
	op := &voiceOperation{ctx: ctx, cancel: cancel, provider: p, memoryContext: scope}
	g := &generation{token: 1, response: "old", memoryContext: scope, stop: func() {}}
	s := &voiceService{ctx: ctx, operation: op, generation: g, memory: r, memoryScope: scope, guidance: set}
	r.Retire()
	if s.acceptProviderFact(providerFact{kind: factTerminal, token: 1, response: "old", terminalIDs: []string{"text-only"}}) || s.generation != nil || !scope.expired.Load() {
		t.Fatal("stale response accepted")
	}
	s.acceptProviderFact(providerFact{kind: factPartDone, token: 1, response: "old", part: assistantPart{item: "late"}, historyOwner: scope})
	defer func() { cancel(); s.workers.Wait() }()
	s.launch(func() { _ = p.run(ctx, func(providerFact) bool { return true }) })
	verifyInstructionCleanup(t, ctx, p, remote, "text-only", "late")
}

func verifyInstructionCleanup(t *testing.T, ctx context.Context, p *realtimeProvider, remote *websocket.Conn, ids ...string) {
	t.Helper()
	done := make(chan error, 1)
	go func() {
		done <- p.writeAction(ctx, providerAction{providerActionID: providerActionID{kind: providerCreate, turn: 2}, dispatch: &providerDispatch{}})
	}()
	for _, id := range ids {
		_, frame, err := remote.Read(ctx)
		var msg object
		if err != nil || json.Unmarshal(frame, &msg) != nil || msg["type"] != "conversation.item.delete" || msg["item_id"] != id {
			t.Fatal(err, string(frame), id)
		}
		if err := writeJSONMessage(ctx, remote, object{"type": "conversation.item.deleted", "item_id": id}); err != nil {
			t.Fatal(err)
		}
	}
	if err := awaitTestValue(t, ctx, done); err != nil {
		t.Fatal(err)
	}
	_, frame, err := remote.Read(ctx)
	if err != nil || !strings.Contains(string(frame), "response.create") {
		t.Fatal(err, string(frame))
	}
}
