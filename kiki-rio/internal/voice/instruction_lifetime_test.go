package voice

import (
	"context"
	"encoding/json"
	"fmt"
	"os"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

func TestInstructionsConversationTransitions(t *testing.T) {
	r := memoryFixture(t)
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
	g := newGitRequests(t)
	src := stationFiles(t, "station", "guide")
	gitDirectory(t, src)
	grantInstructions(t, src, "", guideRef)
	refs := []instructionRef{guideRef}
	for _, paused := range []bool{false, true} {
		r := g.openSources(memoryConfig(t, src), map[string]string{src.ID: noticePin})
		g.instructionGuide(src.Root, noticePin, "guide")
		r.GeneralInstructions = refs
		ctx, cancel := context.WithCancel(g.context())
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
			g.Expect(src.Root, 2, "commit\n", "cat-file", "-t", noticePin)
			old.retainReference(r.Snapshot(ctx, "")[r.Sources[0]])
			op.generalMemory = old
			s.replaceInstructions(&instructionSet{activity: "dcs"})
			s.memoryScope = &memoryScope{registry: r, guidance: s.guidance, activity: "dcs"}
			op.memoryContext = s.memoryScope
		}
		raw, err := json.Marshal(object{"sources": []*memory.Source{src}, "general_instructions": refs, "revision": "unrelated"})
		if err != nil {
			t.Fatal(err)
		}
		memoryWrite(t, r.Path(), string(raw))
		if s.admitInput(&voiceAttachment{attachment: &attachment{}}, command{}) {
			t.Fatal("admitted during reload")
		}
		g.Bind(src.Root, "main")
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
		if paused && (op.generalMemory == nil || op.generalMemory.references.Load() == nil || !op.generalMemory.reusable(next.Snapshot(ctx, ""))) {
			t.Fatal("lost General dependencies")
		}
	}
}

func TestInstructionsDeniedBeforeExclusionSave(t *testing.T) {
	g := newGitRequests(t)
	src := stationFiles(t, "station", "DCS")
	gitDirectory(t, src)
	grantInstructions(t, src, "dcs", guideRef)
	general := stationFiles(t, "other", "general")
	gitDirectory(t, general)
	ref := instructionRef{Source: "other", Path: "guide.md", Role: "assistant"}
	grantInstructions(t, general, "", ref)
	r := g.openSources(memoryConfig(t, src, general), map[string]string{src.ID: noticePin, general.ID: strings.Repeat("c", 40)})
	g.instructionGuide(src.Root, noticePin, "DCS")
	if err := r.DesignateFor("", "", []instructionRef{ref}); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(g.context(), 10*time.Second)
	set, err := loadInstructions(r, ctx, "dcs", []instructionRef{guideRef})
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
		g.Check()
		g.Bind(src.Root, "main")
		g.Bind(general.Root, "main")
		src.AllowInstructions = allow
		raw, err := json.Marshal(object{"sources": []*memory.Source{src, general}, "revision": "changed"})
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
	if r.IsCurrent() {
		t.Fatal("old registry still current")
	}
	if err := os.Remove(r.Path() + ".lock"); err != nil {
		t.Fatal(err)
	}
	change(true)
	current := awaitTestValue(t, ctx, s.events).(*memory.Registry)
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

// The following retirement tests never transmit the guide. Keep a live
// grant and pin so Retire invalidates the admitted version before cleanup.
func retirementGuide(t *testing.T, activity string) (*memory.Registry, *instructionSet) {
	t.Helper()
	src := stationFiles(t, guideRef.Source, "DCS")
	src.Activity = activity
	r := decisionRegistry(t, src)
	grantInstructions(t, r.Sources[0], activity, guideRef)
	if activity == "" {
		r.GeneralInstructions = []instructionRef{guideRef}
	}
	m, _ := guideLookup(t, r, activity, "DCS")
	set := &instructionSet{activity: activity, refs: []instructionRef{guideRef}, pins: m.Pins(), text: map[string]string{guideRef.Role: "DCS"}}
	if !set.valid() || !permitsVersion(r, set) {
		t.Fatal("missing instruction grant")
	}
	return r, set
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
				s.memory, s.generalVersion = retirementGuide(t, "")
				s.generalAdmitted = true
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
	r := memoryFixture(t)
	set := &instructionSet{text: map[string]string{"assistant": "general-marker"}}
	scope := &memoryScope{registry: r, guidance: set}
	p := &voiceAttachment{attachment: &attachment{ready: true}}
	op := &voiceOperation{writes: make(chan providerAction, 2), memoryContext: scope}
	g := &generation{token: 4, origin: p, memory: &memoryTurn{scope: scope}, memoryContext: scope, stop: func() {}}
	s := &voiceService{ctx: ctx, operation: op, current: p, generation: g, guidance: set}
	s.startRequest(g)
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
	s.applyInstructionDenials(&memory.Registry{Registry: &sources.Registry{}})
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
	s.applyInstructionDenials(&memory.Registry{Registry: &sources.Registry{}})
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
	s.applyInstructionDenials(&memory.Registry{Registry: &sources.Registry{}})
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
	r, set := retirementGuide(t, "dcs")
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

func TestInstructionsQueuedTerminalBeforeReuse(t *testing.T) {
	guide := admitNoticeGuide(t, "dcs")
	for _, order := range []string{"queued_terminal", "late_created", "late_rejection"} {
		t.Run(order, func(t *testing.T) { checkQueuedTerminal(t, guide, order) })
	}
}

func checkQueuedTerminal(t *testing.T, guide noticeGuide, order string) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	_, r, set := guide.registration(t, ctx, true)
	client, remote := instructionSocket(t, ctx)
	p := &realtimeProvider{conn: client}
	scope := &memoryScope{registry: r, guidance: set, activity: "dcs"}
	op := &voiceOperation{ctx: ctx, cancel: cancel, provider: p, memoryContext: scope}
	g := &generation{token: 1, memoryContext: scope, stop: func() {}}
	s := &voiceService{ctx: ctx, operation: op, generation: g, memory: r, memoryScope: scope, guidance: set, events: make(chan any, 4)}
	defer func() { cancel(); s.workers.Wait() }()
	s.launch(func() { _ = p.run(ctx, s.forwarder(op)) })
	a := providerAction{providerActionID: providerActionID{kind: providerCreate, turn: 1}, dispatch: &providerDispatch{origin: set, inherited: scope}, route: genericInteractionRoute{ctx: ctx, tool: object{"name": "workspace_status"}, revision: "test"}}
	if err := p.writeAction(ctx, a); err != nil {
		t.Fatal(err)
	}
	if _, _, err := remote.Read(ctx); err != nil {
		t.Fatal(err)
	}
	respond := func() {
		if err := writeJSONMessage(ctx, remote, responseCreated("old", "1")); err != nil {
			t.Fatal(err)
		}
		item := object{"type": "message", "id": "queued", "role": "assistant", "status": "completed", "content": []object{{"type": "output_text", "text": "previous"}}}
		if err := writeJSONMessage(ctx, remote, object{"type": "response.done", "response": object{"id": "old", "status": "completed", "output": []object{item}}}); err != nil {
			t.Fatal(err)
		}
	}
	var terminal providerFact
	// A pilot transcript can expose the changed policy even before response.created.
	observed := providerFact{kind: factPilotFinal}
	if order == "queued_terminal" {
		respond()
		observed = awaitTestValue(t, ctx, s.events).(providerUpdate).fact
		terminal = awaitTestValue(t, ctx, s.events).(providerUpdate).fact
		if observed.kind != factCreated || terminal.kind != factTerminal || !slices.Equal(terminal.terminalIDs, []string{"queued"}) {
			t.Fatal(observed.kind, terminal.kind, terminal.terminalIDs)
		}
	}
	// An unrelated General purge must not wait for this Activity.
	if err := p.awaitHistory(ctx, true); err != nil {
		t.Fatal(err)
	}
	r.Retire()
	if s.acceptProviderFact(observed) || s.generation != nil || !scope.expired.Load() {
		t.Fatal("expected retirement")
	}
	notice, stopNotice := context.WithTimeout(ctx, time.Second)
	defer stopNotice()
	if err := p.writeAction(notice, providerAction{providerActionID: providerActionID{kind: providerCreate, turn: 2}, announcement: true, dispatch: &providerDispatch{}}); err != nil {
		t.Fatal("independent notice blocked", err)
	}
	if _, frame, err := remote.Read(ctx); err != nil || !strings.Contains(string(frame), "none") {
		t.Fatal(err, string(frame))
	}
	if order == "late_rejection" {
		for _, id := range []string{"rio-tool-1", "rio-1"} {
			if err := writeJSONMessage(ctx, remote, object{"type": "error", "error": object{"event_id": id}}); err != nil {
				t.Fatal(err)
			}
		}
		if err := writeJSONMessage(ctx, remote, responseCreated("notice", "2")); err != nil {
			t.Fatal(err)
		}
		rejected := awaitTestValue(t, ctx, s.events).(providerUpdate).fact
		s.acceptProviderFact(rejected)
		verifyInstructionCleanup(t, ctx, p, remote)
		if rejected.kind != factInvalid || rejected.token != 1 || rejected.historyDone == nil {
			t.Fatal("missing old rejection", rejected.kind, rejected.token)
		}
		return
	}
	if order == "late_created" {
		respond()
		terminal = awaitTestValue(t, ctx, s.events).(providerUpdate).fact
		if terminal.kind != factTerminal || terminal.token != 1 || !slices.Equal(terminal.terminalIDs, []string{"queued"}) {
			t.Fatal(terminal.kind, terminal.token, terminal.terminalIDs)
		}
	}
	next, cancelNext := context.WithTimeout(ctx, 200*time.Millisecond)
	defer cancelNext()
	if err := p.writeAction(next, providerAction{providerActionID: providerActionID{kind: providerCreate, turn: 2}, dispatch: &providerDispatch{}}); err != context.DeadlineExceeded {
		t.Fatal("reused conversation before terminal accounting", err)
	}
	s.acceptProviderFact(terminal)
	verifyInstructionCleanup(t, ctx, p, remote, "queued")
}

func verifyInstructionCleanup(t *testing.T, ctx context.Context, p *realtimeProvider, remote *websocket.Conn, ids ...string) {
	t.Helper()
	done := make(chan error, 1)
	go func() {
		done <- p.writeAction(ctx, providerAction{providerActionID: providerActionID{kind: providerCreate, turn: 3}, dispatch: &providerDispatch{}, announcement: p.grok})
	}()
	for len(ids) > 0 {
		_, frame, err := remote.Read(ctx)
		var msg object
		if err != nil || json.Unmarshal(frame, &msg) != nil || msg["type"] != "conversation.item.delete" {
			t.Fatal("expected deletion before next inference", ids, err, string(frame))
		}
		id, _ := msg["item_id"].(string)
		i := slices.Index(ids, id)
		if i < 0 {
			t.Fatal("unexpected deletion", id)
		}
		ids = slices.Delete(ids, i, i+1)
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

// Exercise the OpenAI General path without a registered Activity definition.
// The next inference uses the same provider after General has been withdrawn.
func TestInstructionsGeneralProviderHistory(t *testing.T) {
	requests := newGitRequests(t)
	station := stationFiles(t, guideRef.Source, "scope-marker")
	gitDirectory(t, station)
	grantInstructions(t, station, "", guideRef)
	path := memoryConfig(t, station)
	raw, err := json.Marshal(object{"sources": []*memory.Source{station}, "general_instructions": slices.Repeat([]instructionRef{guideRef}, 17)})
	if err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, path, string(raw))
	r := requests.openSources(path, map[string]string{station.ID: noticePin})
	requests.instructionGuide(station.Root, noticePin, "scope-marker")
	// Reuse the immutable admission only while the registration is unchanged.
	// Each provider owns its own retirement flag and verifies the pin on write.
	admitted, err := loadInstructions(r, t.Context(), "", r.GeneralInstructions)
	if err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{"memory_search", "late_answer", "timer_first", "withdraw_first", "grok_timer", "grok_delayed_ack", "grok_ack_reload", "grok_cancel", "grok_function", "grok_unscoped"} {
		late := name != "memory_search"
		withTimer := late && name != "late_answer"
		t.Run(name, func(t *testing.T) {
			ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
			client, remote := instructionSocket(t, ctx)
			r := r
			var dcs *instructionSet
			var updated []byte
			if name == "grok_ack_reload" {
				general := stationFiles(t, "station", "scope-marker")
				gitDirectory(t, general)
				grantInstructions(t, general, "", guideRef)
				other := stationFiles(t, "flight", "guide")
				gitDirectory(t, other)
				ref := guideRef
				ref.Source = "flight"
				grantInstructions(t, other, "dcs", ref)
				cfg := object{"sources": []*memory.Source{general, other}, "general_instructions": []instructionRef{guideRef}}
				raw, e := json.Marshal(cfg)
				if e != nil {
					t.Fatal(e)
				}
				path := t.TempDir() + "/registry.json"
				memoryWrite(t, path, string(raw))
				flightPin := strings.Repeat("c", 40)
				r = requests.openSources(path, map[string]string{general.ID: noticePin, other.ID: flightPin})
				requests.instructionGuide(other.Root, flightPin, "guide")
				requests.instructionGuide(general.Root, noticePin, "scope-marker")
				requests.Bind(general.Root, "main")
				requests.Bind(other.Root, "main")
				dcs, e = loadInstructions(r, ctx, "dcs", []instructionRef{ref})
				if e != nil {
					t.Fatal(e)
				}
				cfg["revision"] = "updated"
				updated, e = json.Marshal(cfg)
				if e != nil {
					t.Fatal(e)
				}
			}
			defer requests.Check()
			// Admission plus the provider's write-time commit checks.
			checks := 3
			if strings.HasPrefix(name, "grok_") {
				checks = 4
			}
			if name == "memory_search" {
				requests.enumerate(station.Root, noticePin, false, gitDocument{path: guideRef.Path})
				checks = 6
			}
			requests.Expect(r.Sources[0].Root, checks, "commit\n", "cat-file", "-t", noticePin)
			p := &realtimeProvider{conn: client, operationID: "op", grok: strings.HasPrefix(name, "grok_")}
			op := &voiceOperation{ctx: ctx, cancel: cancel, state: conversation{id: "op"}, provider: p, writes: make(chan providerAction, 1)}
			origin := &voiceAttachment{attachment: &attachment{shared: true, ready: true, session: &op.state, send: func(object) error { return nil }}, epoch: &deliveryEpoch{}}
			s := &voiceService{ctx: ctx, events: make(chan any, 4), config: serviceConfig{mode: "general"}, memory: r, current: origin, operation: op}
			defer func() { cancel(); s.workers.Wait() }()
			s.shared.Open()
			op.sharedID = s.shared.ID()
			if name != "grok_ack_reload" {
				s.generalVersion, s.generalAdmitted = admitted.delivery(), true
				if !permitsVersion(r, s.generalVersion) {
					t.Fatal("lost General admission")
				}
			}
			if !s.ensureGeneralInstructions() {
				t.Fatal("admission")
			}
			turn := s.admitMemory(&inputLease{origin: origin, token: 1, utterance: 1})
			op.memoryContext = turn.scope
			g := &generation{origin: origin, epoch: origin.epoch, token: 1, memory: turn, memoryContext: turn.scope, stop: func() {}}
			s.generation = g
			s.startRequest(g)
			s.launch(func() {
				if err := p.run(ctx, s.forwarder(op)); err != nil && ctx.Err() == nil {
					s.post(ctx, err)
				}
			})
			send := func(m object) {
				t.Helper()
				if err := writeJSONMessage(ctx, remote, m); err != nil {
					t.Fatal(err)
				}
			}
			read := func(kind string) object {
				t.Helper()
				_, raw, err := remote.Read(ctx)
				var frame object
				if err != nil || json.Unmarshal(raw, &frame) != nil || frame["type"] != kind {
					t.Fatal(err, string(raw))
				}
				return frame
			}
			accept := func(kind providerFactKind) {
				t.Helper()
				e := awaitTestValue(t, ctx, s.events)
				if err, ok := e.(error); ok {
					t.Fatal("provider failed", err)
				}
				f := e.(providerUpdate).fact
				if f.kind != kind || !s.acceptProviderFact(f) {
					t.Fatal(f.kind, kind)
				}
				s.onProvider(f)
			}
			write := func(a providerAction) {
				t.Helper()
				if !s.beginProviderWrite(a) {
					t.Fatal("admission failed")
				}
				if err := p.writeAction(ctx, s.providerInteraction(op, a)); err != nil {
					t.Fatal(err)
				}
			}
			var ack providerFact
			if strings.HasPrefix(name, "grok_") {
				a := providerAction{providerActionID: providerActionID{kind: providerCommit, turn: 1}, dispatch: &providerDispatch{origin: s.guidance, inherited: turn.scope}, route: genericInteractionRoute{ctx: ctx, revision: "general", tool: object{"name": "general"}}, memory: turn, memoryEnabled: true}
				if err := p.writeAction(ctx, s.providerInteraction(op, a)); err != nil {
					t.Fatal(err)
				}
				read("session.update")
				read("input_audio_buffer.commit")
				send(object{"type": "input_audio_buffer.committed", "event_id": "server-1", "item_id": "pilot"})
				ack = awaitTestValue(t, ctx, s.events).(providerUpdate).fact
				if name == "grok_delayed_ack" || name == "grok_ack_reload" {
					s.config.respondsOnCommit = true
					s.generation = nil
					s.input = &inputLease{request: s.activeRequest, origin: origin, epoch: origin.epoch, token: 1, transition: providerCommit, transitionDispatch: a.dispatch, commitContext: turn.scope}
				}
				if ack.kind != factCommitted {
					t.Fatal("missing commit")
				}
			} else {
				write(providerAction{providerActionID: providerActionID{kind: providerCreate, turn: 1}, dispatch: &providerDispatch{}, memory: turn, memoryEnabled: true})
				request := read("response.create")["response"].(object)
				checkInstructionRequest(t, request, "memory_search")
			}
			selectDCS := func() {
				s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "owner"})
				s.replaceInstructions(dcs)
				if p.grok {
					if err := p.writeAction(ctx, awaitTestValue(t, ctx, op.writes)); err != nil {
						t.Fatal(err)
					}
					read("session.update")
				}
				s.activitySelectionChanged()
			}
			if late {
				selectDCS()
			}
			if name == "grok_delayed_ack" || name == "grok_ack_reload" {
				origin.out = make(chan deliveryItem, 8)
				s.onProvider(ack)
				if s.input != nil {
					t.Fatal("commit not settled")
				}
				if dcs != nil {
					memoryWrite(t, r.Path(), string(updated))
					if s.acceptProviderFact(providerFact{kind: factPilotFinal, item: "pilot", text: "late"}) {
						t.Fatal("stale transcript")
					}
					next, err := reloadMemory(context.WithValue(ctx, memory.GitStartKey{}, memory.GitStart(requests.start)), r.Path(), r)
					if err != nil {
						t.Fatal(err)
					}
					s.installMemoryRegistry(next)
					if !s.guidance.valid() || s.guidance == nil || s.operation != op {
						t.Fatal("same DCS scope lost")
					}
				}
				s.nextToken = 1
				op.pendingTimerSpeech = []timerExpired{{operation: op, kind: "real", timerID: "elapsed"}}
				s.advanceTimerSpeech()
				if len(op.writes) != 0 || s.generation == nil || !s.generation.rejectedCommit {
					t.Fatal("unidentified reply replaced")
				}
				send(responseCreated("original", "1"))
				accept(factCreated)
				stop := awaitTestValue(t, ctx, op.writes)
				if stop.kind != providerCancel || !s.beginProviderWrite(stop) {
					t.Fatal("missing cancellation")
				}
				if err := p.writeAction(ctx, stop); err != nil {
					t.Fatal(err)
				}
				if read("response.cancel")["response_id"] != "original" {
					t.Fatal("wrong response")
				}
				s.interruptionWritten(interruptionWriteResult{op: op, action: stop})
				audio := func(id string, sample int) {
					send(object{"type": "response.audio.delta", "response_id": id, "item_id": "assistant-" + id, "content_index": 0, "delta": testPCM(72, sample)})
				}
				audio("original", 23)
				accept(factPCM)
				send(object{"type": "response.done", "response_id": "original", "response": object{"status": "cancelled"}})
				accept(factTerminal)
				s.advanceTimerSpeech()
				notice := awaitTestValue(t, ctx, op.writes)
				if !notice.announcement || !s.beginProviderWrite(notice) {
					t.Fatal("timer not admitted")
				}
				notice = s.providerInteraction(op, notice)
				done := make(chan error, 1)
				s.launch(func() { done <- p.writeAction(ctx, notice) })
				for _, id := range []string{"pilot", "assistant-original"} {
					if m := read("conversation.item.delete"); m["item_id"] != id {
						t.Fatal(m)
					}
					send(object{"type": "conversation.item.deleted", "item_id": id})
				}
				if err := awaitTestValue(t, ctx, done); err != nil {
					t.Fatal(err)
				}
				read("response.create")
				audio("original", 23)
				send(responseCreated("notice", "2"))
				accept(factCreated)
				if origin.outputSamples != 0 {
					t.Fatal("old audio delivered as notice")
				}
				audio("notice", 42)
				accept(factPCM)
				if origin.outputSamples == 0 || origin.delivery.response != "notice" {
					t.Fatal("missing timer audio")
				}
				return
			}
			send(responseCreated("response", "1"))
			accept(factCreated)
			var ids []string
			if late {
				if s.generation != nil {
					t.Fatal("retired generation still active")
				}
				if withTimer {
					if name == "withdraw_first" {
						s.applyInstructionDenials(&memory.Registry{Registry: &sources.Registry{}})
					}
					s.nextToken = 1
					op.pendingTimerSpeech = []timerExpired{{operation: op, kind: "real", timerID: "elapsed"}}
					s.advanceTimerSpeech()
					write(awaitTestValue(t, ctx, op.writes))
					if read("response.create")["response"].(object)["conversation"] != "none" && !p.grok {
						t.Fatal("timer used conversation")
					}
					send(responseCreated("notice", "2"))
					accept(factCreated)
				}
				if name == "grok_function" || name == "grok_unscoped" {
					args := object{"type": "response.function_call_arguments.done", "name": "start_real_timer", "call_id": "late-call", "arguments": "{\"duration_seconds\":1}"}
					if name == "grok_function" {
						args["response_id"] = "response"
					}
					send(args)
					send(object{"type": "response.done", "response_id": "response", "response": object{"status": "completed", "output": []object{{"type": "function_call", "id": "late", "call_id": "late-call"}}}})
				} else {
					send(object{"type": "response.output_item.added", "response_id": "response", "item": object{"type": "message", "role": "assistant", "id": "late"}})
					if !withTimer {
						accept(factAssistantItem)
					}
					if name == "grok_cancel" {
						send(object{"type": "response.done", "response": object{"id": "response", "status": "cancelled"}})
					} else {
						send(object{"type": "response.done", "response": object{"id": "response", "status": "completed", "output": []object{{"type": "message", "id": "late", "status": "completed", "role": "assistant", "content": []object{{"type": "output_text", "text": "previous"}}}}}})
					}
				}
				if withTimer {
					send(object{"type": "response.done", "response": object{"id": "notice", "status": "completed", "output": []object{}}})
					accept(factTerminal)
					if s.generation == nil || s.generation.response != "notice" {
						t.Fatal("late item affected independent speech")
					}
					accept(factTerminal)
					if s.generation != nil {
						t.Fatal("timer still active")
					}
				} else {
					accept(factTerminal)
				}
				ids = []string{"late"}
			} else {
				send(object{"type": "response.done", "response": object{"id": "response", "status": "completed", "output": []object{{"type": "function_call", "status": "completed", "id": "search", "call_id": "call", "name": "memory_search", "arguments": `{"query":"clock"}`}}}})
				accept(factRioConversationTool)
				s.finishMemory(awaitTestValue(t, ctx, s.events).(memoryCompletion))
				write(awaitTestValue(t, ctx, op.writes))
				result := read("conversation.item.create")["item"].(object)
				if result["call_id"] != "call" {
					t.Fatal(result)
				}
				follow := read("response.create")["response"].(object)
				send(object{"type": "response.created", "response": object{"id": "answer", "metadata": follow["metadata"]}})
				accept(factCreated)
				send(object{"type": "response.done", "response": object{"id": "answer", "status": "completed", "output": []object{}}})
				accept(factTerminal)
				if s.generation != nil {
					t.Fatal("unfinished search")
				}
				ids = []string{"search", result["id"].(string)}
				selectDCS()
			}
			s.applyInstructionDenials(&memory.Registry{Registry: &sources.Registry{}})
			if s.operation != op || s.activities.selection.ID != "dcs" {
				t.Fatal("lost DCS")
			}
			verifyInstructionCleanup(t, ctx, p, remote, ids...)
		})
	}
}

func TestInstructionsGrokFollowupDuringReload(t *testing.T) {
	g := newGitRequests(t)
	src := stationFiles(t, "station", "DCS")
	gitDirectory(t, src)
	grantInstructions(t, src, "dcs", guideRef)
	r := g.openSources(memoryConfig(t, src), map[string]string{src.ID: noticePin})
	g.instructionGuide(src.Root, noticePin, "DCS")
	g.Expect(src.Root, 4, "commit\n", "cat-file", "-t", noticePin)
	ctx, cancel := context.WithTimeout(g.context(), 5*time.Second)
	defer cancel()
	set, err := loadInstructions(r, ctx, "dcs", []instructionRef{guideRef})
	if err != nil {
		t.Fatal(err)
	}
	client, remote := instructionSocket(t, ctx)
	p := &realtimeProvider{conn: client, grok: true}
	scope := &memoryScope{registry: r, activity: "dcs", guidance: set}
	op := &voiceOperation{ctx: ctx, cancel: cancel, provider: p, memoryContext: scope}
	s := &voiceService{ctx: ctx, operation: op, memory: r, memoryScope: scope, guidance: set, events: make(chan any, 4), generation: &generation{token: 1, memoryContext: scope, stop: func() {}}}
	s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "owner"})
	defer func() { cancel(); s.workers.Wait() }()
	s.launch(func() { _ = p.run(ctx, s.forwarder(op)) })
	send := func(o object) {
		t.Helper()
		if err := writeJSONMessage(ctx, remote, o); err != nil {
			t.Fatal(err)
		}
	}
	p.inputDispatch.Store(&realtimeInputWrite{providerActionID: providerActionID{kind: providerCommit, turn: 1}, dcs: true})
	send(object{"type": "input_audio_buffer.committed", "event_id": "server-1", "item_id": "pilot"})
	if awaitTestValue(t, ctx, s.events).(providerUpdate).fact.kind != factCommitted {
		t.Fatal("missing commit")
	}
	route := guideResultRoute{genericInteractionRoute{ctx: ctx, revision: "registered"}}
	a := providerAction{providerActionID: providerActionID{kind: providerCreate, turn: 1}, dispatch: &providerDispatch{origin: set, inherited: scope}, route: route, tool: &calls.Call{}, toolResult: object{"ok": true}, dcsResultSequence: 1}
	if err := p.writeAction(ctx, a); err != nil {
		t.Fatal(err)
	}
	for _, kind := range []string{"session.update", "conversation.item.create", "response.create"} {
		_, data, e := remote.Read(ctx)
		var frame object
		if e != nil || json.Unmarshal(data, &frame) != nil || frame["type"] != kind || kind == "response.create" && frame["event_id"] != "rio-tool-1" {
			t.Fatal(e, string(data))
		}
	}
	raw, err := json.Marshal(object{"sources": []*memory.Source{src}, "revision": "updated"})
	if err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, r.Path(), string(raw))
	send(object{"type": "error", "error": object{"event_id": "rio-1"}})
	send(pilotFinal("pilot", "previous"))
	if f := awaitTestValue(t, ctx, s.events).(providerUpdate).fact; f.kind != factPilotFinal {
		t.Fatal("unrelated rejection", f.kind)
	}
	select {
	case <-p.expected.Load().identified:
		t.Fatal("unrelated rejection settled followup")
	default:
	}
	send(object{"type": "error", "error": object{"event_id": "rio-tool-1"}})
	send(object{"type": "error", "error": object{"event_id": "rio-tool-1"}})
	fact := awaitTestValue(t, ctx, s.events).(providerUpdate).fact
	if fact.kind != factInvalid || fact.historyDone == nil || s.acceptProviderFact(fact) {
		t.Fatal("expected retired rejection", fact.kind)
	}
	g.Check()
	g.Bind(src.Root, "main")
	next, err := reloadMemory(ctx, r.Path(), r)
	if err != nil {
		t.Fatal(err)
	}
	s.installMemoryRegistry(next)
	if s.operation != op || s.guidance == nil || !s.guidance.valid() {
		t.Fatal("lost operation")
	}
	verifyInstructionCleanup(t, ctx, p, remote, dcsResultItemID(1))
	send(object{"type": "response.created", "response": object{"id": "notice"}})
	if got := awaitTestValue(t, ctx, s.events).(providerUpdate).fact; got.kind != factCreated || got.token != 3 || got.response != "notice" {
		t.Fatal("wrong notice", got.kind, got.token, got.response)
	}
}

func TestInstructionsInputErrorDuringRefresh(t *testing.T) {
	guide := admitNoticeGuide(t, "")
	for _, order := range []string{"stable", "replacing", "installed", "ack"} {
		t.Run(order, func(t *testing.T) {
			ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
			defer cancel()
			src, r, set := guide.registration(t, ctx, true)
			client, remote := instructionSocket(t, ctx)
			p := &realtimeProvider{conn: client, grok: true}
			op := &voiceOperation{ctx: ctx, cancel: cancel, provider: p, writes: make(chan providerAction, 2)}
			peer := &voiceAttachment{attachment: &attachment{shared: true, ready: true}}
			d := &providerDispatch{}
			s := &voiceService{ctx: ctx, events: make(chan any, 4), operation: op, config: serviceConfig{mode: "general"}, memory: r}
			s.generalVersion, s.generalAdmitted = set, true
			if !s.ensureGeneralInstructions() {
				t.Fatal("admission")
			}
			scope := &memoryScope{registry: r, guidance: s.guidance}
			op.memoryContext, op.generalMemory = scope, scope
			d.inherited = scope
			s.input = &inputLease{request: s.admitRequest(1, peer), origin: peer, token: 1, transition: providerCommit, transitionDispatch: d, commitContext: scope, utterance: 1}
			defer func() { cancel(); s.workers.Wait() }()
			s.launch(func() { _ = p.run(ctx, s.forwarder(op)) })
			a := providerAction{providerActionID: providerActionID{kind: providerCommit, turn: 1}, dispatch: d}
			if err := p.writeAction(ctx, a); err != nil {
				t.Fatal(err)
			}
			_, data, err := remote.Read(ctx)
			var frame object
			if err != nil || json.Unmarshal(data, &frame) != nil || frame["type"] != "input_audio_buffer.commit" || !d.started() {
				t.Fatal(err, string(data))
			}
			if order != "stable" {
				raw, e := json.Marshal(object{"sources": []*memory.Source{src}, "revision": "changed", "general_instructions": []instructionRef{guideRef}})
				if e != nil {
					t.Fatal(e)
				}
				memoryWrite(t, r.Path(), string(raw))
				if order == "installed" {
					next, e := reloadNotice(t, ctx, r, false)
					if e != nil {
						t.Fatal(e)
					}
					s.installMemoryRegistry(next)
				}
			}
			deliver := func(f providerFact) {
				if s.acceptProviderFact(f) {
					s.onProvider(f)
				}
			}
			deliver(providerFact{kind: factInputError, action: providerActionID{kind: providerCommit, turn: 2}})
			if s.operation != op || s.input == nil || peer.retiredInput != 0 {
				t.Fatal("unrelated input rejected")
			}
			if order == "ack" {
				if err := writeJSONMessage(ctx, remote, object{"type": "input_audio_buffer.committed", "event_id": "server-1", "item_id": "pilot"}); err != nil {
					t.Fatal(err)
				}
				ack := awaitTestValue(t, ctx, s.events).(providerUpdate).fact
				if ack.kind != factCommitted {
					t.Fatal(ack.kind)
				}
				deliver(ack)
				if s.input != nil || s.operation != op || s.generation != nil {
					t.Fatal("invalidated input survived or operation lost")
				}
				return
			}
			if err := writeJSONMessage(ctx, remote, providerCommandError(frame)); err != nil {
				t.Fatal(err)
			}
			f := awaitTestValue(t, ctx, s.events).(providerUpdate).fact
			if f.kind != factInputError || f.action != a.providerActionID {
				t.Fatal(f.kind, f.action)
			}
			deliver(f)
			if s.input != nil || s.operation != nil {
				t.Fatal("rejected commit still outstanding", s.input != nil, s.operation != nil)
			}
		})
	}
}

func TestInstructionsGrokRequestRejection(t *testing.T) {
	r := instructionRegistry(t, "", 6, 14, false)
	f := newGrokFixtureWithListener(t, func(c *serviceConfig) { c.fixtureMemory = r }, nil, settingsFixture, nil)
	p, conversation := basePeer(t, f.ln, baseGeneralFeature, generalFeature)
	baseRequest(p, conversation, 2, "register", "ok", object{"definition": baseDefinitionFixture("", "", object{"name": "set_break_timer", "description": "Start a timer", "primitive": "elapsed_timer_start"})})
	p.send(object{"type": "media_ready", "request_id": 3, "ready": true})
	readBaseFixture(p, "reply")
	var previous any
	for _, req := range []int{4, 7, 10} {
		p.send(object{"type": "start", "request_id": req})
		op := readBaseFixture(p, "reply")["operation_id"]
		if op == nil || op == previous {
			t.Fatal("operation not renewed", op)
		}
		previous = op
		f.commands = make(chan object, 32)
		f.watch(f.peers)
		if req == 10 {
			if got := f.wsCommand("conversation.item.create")["item"].(object)["id"]; got != "rio-general-restore" {
				t.Fatal(got)
			}
		}
		p.send(object{"type": "utterance_start", "request_id": req + 1, "operation_id": op, "utterance_id": 1, "interruption": object{"kind": "none"}})
		readBaseFixture(p, "base_definition_admission")
		readBaseFixture(p, "reply")
		sendInputFrame(p, op, 1, 0, testPCM(4, 1))
		endInput(p, op, req+2, 1, 4)
		f.wsCommand("input_audio_buffer.append")
		checkInstructionRequest(t, f.wsCommand("session.update")["session"].(object), "set_break_timer")
		commit := f.wsCommand("input_audio_buffer.commit")
		if req == 4 {
			f.provider(providerCommandError(commit))
			if got := readBaseFixture(p, "reply"); got["result"] != "not_ready" {
				t.Fatal(got)
			}
			f.expectClosed()
			continue
		}
		f.provider(f.committed("fresh-pilot"))
		f.provider(object{"type": "response.created", "response": object{"id": "fresh"}})
		if got := readBaseFixture(p, "reply"); got["result"] != "ok" {
			t.Fatal(got)
		}
		if req == 7 {
			const args = `{"duration_seconds":300}`
			f.provider(object{"type": "response.function_call_arguments.done", "response_id": "fresh", "name": "set_break_timer", "call_id": "timer-call", "arguments": args})
			f.provider(pilotFinal("fresh-pilot", "5분 뒤에 알려줘"))
			f.provider(object{"type": "response.done", "response_id": "fresh", "response": object{"id": "fresh", "status": "completed", "output": []object{{"id": "timer-item", "type": "function_call", "status": "completed", "call_id": "timer-call", "name": "set_break_timer", "arguments": args}}}})
			f.wsCommand("session.update")
			f.wsCommand("conversation.item.create")
			create := f.wsCommand("response.create")
			f.provider(providerCommandError(create))
			f.expectClosed()
		}
	}
}

func TestInstructionsConditionDuringReload(t *testing.T) {
	guide := admitNoticeGuide(t, "dcs")
	for _, order := range []string{"reload", "started", "retired", "full"} {
		t.Run(order, func(t *testing.T) {
			s, p, relay := conditionFixture(t)
			src, r, set := guide.registration(t, t.Context(), false)
			s.memory, s.guidance = r, set
			op := s.operation
			p.ready = true
			p.epoch = &deliveryEpoch{}
			op.provider = &realtimeProvider{}
			op.writes = make(chan providerAction, 2)
			relay.world = conditionStore(t, "seat", "1", true)
			conditionDelta(t, relay.world, 1, nil, conditionRow("fuel", nil, 5.0))
			s.syncConditions()
			id := s.callCondition(conditionTurn(t, s, p), setAlert, object{"kind": "fuel", "threshold": 2.0})["alert_id"]
			if id == nil {
				t.Fatal("missing watch")
			}
			conditionDelta(t, relay.world, 2, nil, conditionRow("fuel", nil, 1.0))
			relay.conditionDirty = true
			s.syncConditions()
			var held any
			if order == "full" {
				p.send = func(object) error { return nil }
				s.shared.Open()
				s.syncCoreRelayNoticeScopes()
				for i := 1; i < maxRelayNotices; i++ {
					m := object{"scope_id": relay.noticeScope.id, "provider_id": relay.state.provider, "publication_id": fmt.Sprintf("%032x", relay.state.current.id), "notice_id": fmt.Sprintf("%032x", i), "op": "queue", "sequence": fmt.Sprint(i), "text": "record"}
					if err := s.acceptRelayNotice(p, m); err != nil {
						t.Fatal(err)
					}
				}
				held = s.callCondition(conditionTurn(t, s, p), setAlert, object{"kind": "fuel", "threshold": 2.0})["alert_id"]
				if held == nil || len(op.pendingTimerSpeech) != maxRelayNotices {
					t.Fatal("not saturated", held, len(op.pendingTimerSpeech))
				}
			}
			s.advanceTimerSpeech()
			if len(op.writes) != 1 {
				t.Fatal("missing notice")
			}
			a := <-op.writes
			if order == "full" && (len(op.pendingTimerSpeech) != maxRelayNotices-1 || op.noticeRoom()) {
				t.Fatal("pending selection lost its slot")
			}
			if order == "started" && !a.dispatch.start() {
				t.Fatal("failed claim")
			}
			raw, err := json.Marshal(object{"sources": []*memory.Source{src}, "revision": "new"})
			if err != nil {
				t.Fatal(err)
			}
			memoryWrite(t, s.memory.Path(), string(raw))
			if s.beginProviderWrite(a) {
				t.Fatal("stale dispatch")
			}
			if order == "full" {
				if n := len(op.pendingTimerSpeech); n > maxRelayNotices {
					t.Errorf("after cancellation: %d slots, limit %d", n, maxRelayNotices)
				}
				if op.pendingTimerSpeech[0].conditionID != id {
					t.Fatal("changed first match")
				}
			}
			if order == "retired" {
				op.retireConditions()
			}
			next, err := reloadNotice(t, t.Context(), s.memory, false)
			if err != nil {
				t.Fatal(err)
			}
			s.installMemoryRegistry(next)
			s.advanceTimerSpeech()
			if order == "reload" || order == "full" {
				if len(op.writes) != 1 {
					t.Fatal("lost qualified notice")
				}
				retry := <-op.writes
				if retry.instructions != a.instructions || !s.beginProviderWrite(retry) || !retry.dispatch.start() {
					t.Fatal("different notice")
				}
				if order == "full" {
					s.syncConditions()
					if len(op.pendingTimerSpeech) != maxRelayNotices || op.pendingTimerSpeech[maxRelayNotices-1].conditionID != held || op.watches.selected != nil {
						t.Fatal("claim did not refill immediately")
					}
				}
				s.finishGeneration()
				if order == "full" {
					for i := 1; i < maxRelayNotices; i++ {
						e, ok := op.nextTimerSpeech()
						if !ok || e.relayNotice == nil || e.relayNotice.sequence != fmt.Sprint(i) {
							t.Fatal("record order", i)
						}
					}
					wantAlerts(t, s, held)
					return
				}
				s.advanceTimerSpeech()
			}
			if len(op.writes) != 0 || len(op.pendingTimerSpeech) != 0 {
				t.Fatal("obsolete or duplicate notice")
			}
		})
	}
}

// Only the checkout and the original admission are shared. Every ordering
// case rewrites a private registration and retires its own delivery.
type noticeGuide struct {
	registry *memory.Registry
	admitted *instructionSet
}

func (g *gitRequests) instructionGuide(root, pin, text string) {
	g.Expect(root, 1, "commit\n", "cat-file", "-t", pin)
	g.document(root, pin, gitDocument{guideRef.Path, strings.Repeat("b", 40), "# Station\n\n## Lobby\n" + text + "\n"})
}

func admitNoticeGuide(t *testing.T, activity string) noticeGuide {
	t.Helper()
	src := stationFiles(t, guideRef.Source, "DCS")
	gitDirectory(t, src)
	grantInstructions(t, src, activity, guideRef)
	g := newGitRequests(t)
	r := g.openSources(memoryConfig(t, src), map[string]string{src.ID: noticePin})
	g.instructionGuide(src.Root, noticePin, "DCS")
	set, err := loadInstructions(r, t.Context(), activity, []instructionRef{guideRef})
	if err != nil {
		t.Fatal(err)
	}
	return noticeGuide{r, set}
}

const noticePin = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"

// Keep the reload on its caller's deadline. The unchanged checkout must
// rebind the admitted revision without resolving a new tip.
func reloadNotice(t *testing.T, ctx context.Context, old *memory.Registry, verifyWrite bool) (*memory.Registry, error) {
	t.Helper()
	g := newGitRequests(t)
	g.Bind(old.Sources[0].Root, "main")
	if verifyWrite {
		g.Expect(old.Sources[0].Root, 2, "commit\n", "cat-file", "-t", noticePin)
	}
	return reloadMemory(context.WithValue(ctx, memory.GitStartKey{}, memory.GitStart(g.start)), old.Path(), old)
}

func (g noticeGuide) registration(t *testing.T, ctx context.Context, verifyWrite bool) (*memory.Source, *memory.Registry, *instructionSet) {
	t.Helper()
	// Only the read-only checkout belongs to the parent. Read the child's
	// registration back so Active observes that file, not the parent's.
	original := g.registry.Sources[0]
	src := copyInstructionSource(original)
	r, err := memory.FixtureRegistrations(memoryConfig(t, &src))
	if err != nil {
		t.Fatal(err)
	}
	requests := newGitRequests(t)
	r.StartGit = requests.start
	if verifyWrite {
		requests.Expect(src.Root, 2, "commit\n", "cat-file", "-t", noticePin)
	}
	child := r.Sources[0]
	if ctx.Err() != nil || child.Kind != "git" || child.Writable(false) || child.Permission != original.Permission ||
		!child.Active() || !original.Active() || child.Root != original.Root || child.Activity != original.Activity ||
		!child.AllowInstructions || !slices.Equal(child.InstructionTargets, original.InstructionTargets) {
		t.Fatal("unexpected guide registration")
	}
	if err := r.FixtureRebind(original, instructionPolicy); err != nil {
		t.Fatal(err)
	}
	if src.Activity == "" {
		r.GeneralInstructions = []instructionRef{guideRef}
	}
	set := (&voiceService{memory: r}).rebindInstructions(g.admitted)
	if set == nil || len(set.pins) != 1 || !permitsVersion(r, set) {
		t.Fatal("lost registered guide")
	}
	return &src, r, set
}

func TestInstructionsRealTimerDuringReload(t *testing.T) {
	parallelGitTest(t)
	dcs, general := admitNoticeGuide(t, "dcs"), admitNoticeGuide(t, "")
	t.Run("before_queue", func(t *testing.T) { testRealTimerDuringReload(t, dcs, "before_queue") })
	t.Run("before_write", func(t *testing.T) { testRealTimerDuringReload(t, dcs, "before_write") })
	for _, order := range []string{"after_permit", "install_first", "during_claim", "general_transcript", "general_claimed", "general_install", "general_sent", "general_late", "general_early", "general_closed", "general_tool", "general_terminal", "general_revoked", "general_early_revoked"} {
		t.Run(order, func(t *testing.T) {
			guide := dcs
			if strings.HasPrefix(order, "general_") {
				guide = general
			}
			testRealTimerDuringReload(t, guide, order)
		})
	}
}
func testRealTimerDuringReload(t *testing.T, guide noticeGuide, order string) {
	queued := order != "before_queue"
	closed := order == "general_closed" || order == "general_tool" || order == "general_terminal"
	early := order == "general_early" || closed || order == "general_early_revoked"
	revoked := order == "general_revoked" || order == "general_early_revoked"
	sent := early || revoked || order == "general_sent" || order == "general_late"
	activity := "dcs"
	if strings.HasPrefix(order, "general_") {
		activity = ""
	}
	src, r, set := guide.registration(t, t.Context(), sent || order == "during_claim")
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	timer := time.NewTimer(time.Hour)
	defer timer.Stop()
	client, remote := instructionSocket(t, ctx)
	provider := &realtimeProvider{conn: client}
	op := &voiceOperation{ctx: ctx, cancel: cancel, provider: provider, writes: make(chan providerAction, 1), realTimers: map[string]*time.Timer{"elapsed": timer}}
	peer := &voiceAttachment{attachment: &attachment{ready: true}, epoch: &deliveryEpoch{}}
	s := &voiceService{ctx: ctx, operation: op, current: peer, memory: r, guidance: set, nextToken: 1}
	cfg := object{"sources": []*memory.Source{src}, "revision": "updated"}
	if activity != "" {
		s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "owner"})
	} else {
		s.generalVersion = set
		if order == "general_install" || sent {
			op.generalMemory = &memoryScope{registry: r, guidance: set}
			op.memoryContext = op.generalMemory
		}
		cfg["general_instructions"] = []instructionRef{guideRef}
	}
	raw, err := json.Marshal(cfg)
	if err != nil {
		t.Fatal(err)
	}
	expire := func() {
		s.onTimerExpired(timerExpired{operation: op, kind: "real", timerID: "elapsed"})
		s.advanceTimerSpeech()
	}
	writer := order == "after_permit" || order == "install_first" || order == "during_claim"
	var permit providerWriteBegin
	if writer {
		s.fences = make(map[*deliveryEpoch]*voiceAttachment)
		peer.out = make(chan deliveryItem, 6)
		peer.session = &op.state
		peer.send = func(object) error { return nil }
		s.memoryScope = &memoryScope{registry: r, guidance: set, activity: "dcs"}
		op.memoryContext = s.memoryScope
		s.events = make(chan any, 4)
		defer func() { cancel(); s.workers.Wait() }()
		s.launch(func() { s.writeProvider(op, provider) })
	}
	if queued {
		expire()
	}
	if sent {
		a := awaitTestValue(t, ctx, op.writes)
		if !s.beginProviderWrite(a) {
			t.Fatal("no admission")
		}
		if err := provider.writeAction(ctx, a); err != nil {
			t.Fatal(err)
		}
		if _, _, err := remote.Read(ctx); err != nil || !a.dispatch.started() {
			t.Fatal(err)
		}
		if revoked {
			s.fences = make(map[*deliveryEpoch]*voiceAttachment)
			peer.out = make(chan deliveryItem, 4)
			peer.session = &op.state
			peer.send = func(object) error { return nil }
			src.AllowInstructions = false
			raw, err = json.Marshal(cfg)
			if err != nil {
				t.Fatal(err)
			}
		}
		memoryWrite(t, r.Path(), string(raw))
		if order == "general_late" || early || revoked {
			if s.acceptProviderFact(providerFact{kind: factPilotFinal, item: "prior"}) {
				t.Fatal("accepted stale transcript")
			}
		}
		created := providerFact{kind: factCreated, token: a.turn, response: "timer"}
		if early {
			for _, f := range []providerFact{
				{kind: factCreated, token: 1, response: "previous"},
				created,
				{kind: factCreated, token: a.turn, response: "duplicate"},
				{kind: factAssistantItem, token: a.turn, response: "timer", item: "timer-item"},
			} {
				if s.acceptProviderFact(f) {
					t.Fatal("allowed output before refresh")
				}
			}
			if s.generation == nil || s.generation.response != "timer" {
				t.Fatal("missing or replaced notice identity")
			}
			if closed {
				blocked := []providerFact{
					{kind: factPCM, token: a.turn, response: "timer", part: assistantPart{item: "early"}, pcm: testPCM(12, 2)},
					{kind: factRioConversationTool, token: a.turn, response: "timer", tool: &calls.Call{ItemID: "tool"}},
					{kind: factTerminal, token: a.turn, response: "timer", terminalIDs: []string{"early", "tool"}},
				}
				if order == "general_tool" {
					blocked = blocked[1:]
				} else if order == "general_terminal" {
					blocked = blocked[2:]
				}
				for _, f := range blocked {
					if s.acceptProviderFact(f) {
						t.Fatal("delivered before refresh", f.kind)
					}
				}
				if s.generation != nil || peer.outputSamples != 0 {
					t.Fatal("undeliverable notice left active")
				}
			}
		}
		next, e := reloadNotice(t, ctx, r, false)
		if e != nil {
			t.Fatal(e)
		}
		s.installMemoryRegistry(next)
		if revoked && early {
			if len(op.writes) != 1 {
				t.Fatal("expected a single cancellation", len(op.writes))
			}
			cancelled := <-op.writes
			if cancelled.kind != providerCancel || cancelled.turn != a.turn || cancelled.response != "timer" {
				t.Fatal("wrong cancellation", cancelled.kind, cancelled.turn, cancelled.response)
			}
		}
		if len(op.pendingTimerSpeech) != 0 || len(op.writes) != 0 {
			t.Fatal("resent after claim")
		}
		if revoked {
			if s.operation == op {
				t.Fatal("withdrawn operation retained")
			}
			return
		}
		stale := providerFact{kind: factPCM, token: 1, response: "previous", part: assistantPart{item: "older"}, pcm: testPCM(72, 1)}
		if s.acceptProviderFact(stale) {
			s.onProvider(stale)
		}
		if peer.outputSamples != 0 {
			t.Fatal("previous output delivered", peer.outputSamples)
		}
		if closed {
			late := providerFact{kind: factPCM, token: a.turn, response: "timer", part: assistantPart{item: "early"}, pcm: testPCM(12, 2)}
			if s.acceptProviderFact(late) {
				s.onProvider(late)
			}
			s.advanceTimerSpeech()
			if s.operation != op || s.generation != nil || peer.outputSamples != 0 || len(op.writes) != 0 || len(op.pendingTimerSpeech) != 0 {
				t.Fatal("reused settled notice")
			}
			return
		}
		if !early && s.acceptProviderFact(created) {
			s.onProvider(created)
		}
		if s.generation == nil || s.generation.response != "timer" || s.generation.memoryContext != op.memoryContext || !op.memoryContext.valid() {
			t.Fatal("claimed announcement lost after unrelated refresh")
		}
		peer.session = &op.state
		peer.out = make(chan deliveryItem, 4)
		peer.send = func(object) error { return nil }
		s.onProvider(providerFact{kind: factPCM, token: a.turn, response: "timer", part: assistantPart{item: "timer-item"}, pcm: testPCM(8, 2)})
		s.advanceTimerSpeech()
		if peer.outputSamples != 8 || len(op.pendingTimerSpeech) != 0 || len(op.writes) != 0 {
			t.Fatal("wrong timer output", peer.outputSamples)
		}
		return
	}
	if writer {
		permit = awaitTestValue(t, ctx, s.events).(providerWriteBegin)
		if !s.beginProviderWrite(permit.action) {
			t.Fatal("no permit")
		}
	}
	var next *memory.Registry
	if order == "during_claim" {
		path := r.Path()
		permit.action.dispatch.requireAuthorization(func() bool { return os.WriteFile(path, raw, 0600) == nil })
	} else {
		memoryWrite(t, r.Path(), string(raw))
		if r.IsCurrent() {
			t.Fatal("expected changed registration")
		}
		if order == "install_first" || order == "general_install" {
			next, err = reloadNotice(t, ctx, r, order == "general_install")
			if err != nil {
				t.Fatal(err)
			}
			s.installMemoryRegistry(next)
		}
	}
	if order == "general_install" {
		a := awaitTestValue(t, ctx, op.writes)
		if !s.beginProviderWrite(a) {
			t.Fatal("announcement refused")
		}
		if err := provider.writeAction(ctx, a); err != nil {
			t.Fatal(err)
		}
		if _, _, err := remote.Read(ctx); err != nil {
			t.Fatal(err)
		}
		s.onProvider(providerFact{kind: factCreated, token: a.turn, response: "timer"})
		if s.generation == nil || s.generation.response != "timer" || len(op.pendingTimerSpeech) != 0 {
			t.Fatal("sent announcement lost or duplicated")
		}
		return
	}
	if activity == "" {
		if order == "general_claimed" && !s.generation.createDispatch.start() {
			t.Fatal("missing claim")
		}
		s.acceptProviderFact(providerFact{kind: factPilotFinal})
		if order == "general_claimed" {
			if len(op.pendingTimerSpeech) != 0 {
				t.Fatal("replayed unknown delivery")
			}
			return
		}
	}
	if !queued {
		expire()
	}
	if writer {
		permit.permit <- true
		f := awaitTestValue(t, ctx, s.events).(providerWriteFailure)
		if !f.unsent {
			t.Fatal("pre-socket rejection treated as sent")
		}
		s.providerWriteFailed(f)
		if len(peer.out) > 0 {
			delete(s.fences, (<-peer.out).fence)
		}
	} else if queued && s.beginProviderWrite(awaitTestValue(t, ctx, op.writes)) {
		t.Fatal("admitted before policy refresh")
	}
	if len(op.pendingTimerSpeech) != 1 || len(op.writes) != 0 {
		t.Fatal("lost timer during policy change")
	}
	if next == nil {
		next, err = reloadNotice(t, ctx, r, false)
		if err != nil {
			t.Fatal(err)
		}
		s.installMemoryRegistry(next)
	}
	s.advanceTimerSpeech()
	var a providerAction
	if writer {
		a = awaitTestValue(t, ctx, s.events).(providerWriteBegin).action
	} else {
		a = awaitTestValue(t, ctx, op.writes)
	}
	if !a.announcement || !s.beginProviderWrite(a) || s.guidance == nil || !s.guidance.valid() {
		t.Fatal("missing timer after refresh")
	}
	if err := provider.writeAction(ctx, a); err != nil {
		t.Fatal(err)
	}
	_, frame, err := remote.Read(ctx)
	if err != nil || !strings.Contains(string(frame), "Your timer is complete.") || strings.Contains(string(frame), "scope-marker") {
		t.Fatal(err, string(frame))
	}
	if !a.dispatch.started() {
		t.Fatal("unclaimed announcement")
	}
	s.memoryScope = &memoryScope{registry: next, guidance: s.guidance, activity: "dcs"}
	s.generation.memoryContext = s.memoryScope
	s.current = nil
	s.expireMemoryActivity()
	s.finishGeneration()
	s.advanceTimerSpeech()
	if len(op.writes) != 0 || len(op.pendingTimerSpeech) != 0 {
		t.Fatal("duplicate announcement")
	}
}

func TestInstructionsPlaybackOwnership(t *testing.T) {
	parallelGitTest(t)
	guide := admitNoticeGuide(t, "")
	for _, order := range []string{
		"next_pcm", "terminal", "withdraw", "complete",
		"chat_pcm", "chat_terminal", "chat_complete", "chat_queued", "chat_install",
		"other_turn", "other_epoch", "other_peer",
		"openai", "grok", "general",
	} {
		t.Run(order, func(t *testing.T) { checkInstructionPlayback(t, guide, order) })
	}
}

func instructionPlaybackFixture(t *testing.T, grok bool, guide *noticeGuide) (*voiceService, *realtimeProvider, *websocket.Conn, *memory.Source) {
	t.Helper()
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	t.Cleanup(cancel)
	var src *memory.Source
	var r *memory.Registry
	var set *instructionSet
	if guide != nil {
		src, r, set = guide.registration(t, ctx, true)
	} else {
		// Late history receives an explicit permission denial, without a reload.
		src = stationFiles(t, guideRef.Source, "DCS")
		r = decisionRegistry(t, src)
		grantInstructions(t, r.Sources[0], "", guideRef)
		r.GeneralInstructions = []instructionRef{guideRef}
		set = &instructionSet{refs: r.GeneralInstructions, text: map[string]string{guideRef.Role: "DCS"}}
		if !permitsVersion(r, set) {
			t.Fatal("missing General grant")
		}
	}
	client, remote := instructionSocket(t, ctx)
	p := &realtimeProvider{conn: client, grok: grok}
	op := &voiceOperation{ctx: ctx, cancel: cancel, provider: p, writes: make(chan providerAction, 6), state: conversation{id: "op"}}
	peer := &voiceAttachment{attachment: &attachment{shared: true, ready: true, session: &op.state, send: func(object) error { return nil }}, epoch: &deliveryEpoch{}, out: make(chan deliveryItem, 24)}
	s := &voiceService{ctx: ctx, operation: op, current: peer, memory: r, config: serviceConfig{mode: "general"}, events: make(chan any, 6), fences: make(map[*deliveryEpoch]*voiceAttachment)}
	t.Cleanup(func() { cancel(); s.workers.Wait() })
	s.shared.Open()
	op.sharedID = s.shared.ID()
	s.generalVersion, s.generalAdmitted = set, true
	if !s.ensureGeneralInstructions() {
		t.Fatal("admit")
	}
	scope := &memoryScope{registry: r, guidance: s.guidance}
	op.memoryContext, op.generalMemory = scope, scope
	s.memoryScope = scope
	return s, p, remote, src
}

func checkInstructionPlayback(t *testing.T, guide noticeGuide, order string) {
	s, p, remote, src := instructionPlaybackFixture(t, order == "grok", &guide)
	ctx, op, peer, r, scope := s.ctx, s.operation, s.current, s.memory, s.memoryScope
	notice := func(id string) {
		op.pendingTimerSpeech = append(op.pendingTimerSpeech, timerExpired{operation: op, kind: "real", timerID: id})
		s.advanceTimerSpeech()
	}
	chat := strings.HasPrefix(order, "chat_") || order == "general"
	if chat {
		s.nextToken = 1
		g := s.reserveGeneration(1, peer)
		op.writes <- providerAction{providerActionID: providerActionID{kind: providerCreate, turn: 1}, dispatch: g.createDispatch}
	} else {
		notice("first")
	}
	a := awaitTestValue(t, ctx, op.writes)
	if !s.beginProviderWrite(a) {
		t.Fatal("permit")
	}
	if err := p.writeAction(ctx, a); err != nil {
		t.Fatal(err)
	}
	_, raw, err := remote.Read(ctx)
	var request object
	if err != nil || json.Unmarshal(raw, &request) != nil || request["type"] != "response.create" {
		t.Fatal(err, string(raw))
	}
	if outside := request["response"].(object)["conversation"] == "none"; outside != (!p.grok && !chat) {
		t.Fatal(err, string(raw))
	}
	deliver := func(f providerFact) {
		f.token = a.turn
		f.response = "notice"
		if s.acceptProviderFact(f) {
			s.onProvider(f)
		}
	}
	part := assistantPart{item: "notice-item"}
	pcm := providerFact{kind: factPCM, part: part, pcm: testPCM(8, 1)}
	// Mirror the reader's response.created and terminal receipts.
	requestOwner := p.expected.Load()
	requestOwner.settleIdentity()
	end := providerFact{kind: factTerminal, part: part, terminalIDs: []string{"notice-item"}, historyOwner: requestOwner.historyOwner, historyDone: requestOwner.historyDone}
	deliver(providerFact{kind: factCreated})
	// An explicit owner on a prior response takes precedence over the
	// current response's conversation mode.
	s.recordProviderHistory(providerFact{kind: factTerminal, token: a.turn, response: "prior", historyOwner: scope, terminalIDs: []string{"real-general"}})
	deliver(providerFact{kind: factAssistantItem, item: part.item})
	deliver(pcm)
	if peer.output == 0 || peer.outputSamples != 8 {
		t.Fatal("missing first output")
	}
	d := peer.delivery
	d.published.Store(true)
	d.sent = 8
	completed := order == "complete" || order == "chat_complete"
	if order == "chat_queued" {
		s.generation.tools.QueueMemory(&calls.Call{ItemID: "pending"})
		deliver(providerFact{kind: factPartDone, part: part})
		deliver(end)
		if s.generation == nil || !s.generation.progress.completionSent {
			t.Fatal("missing queued completion")
		}
	}
	history := order == "general" || order == "openai" || order == "grok"
	if history || completed {
		deliver(providerFact{kind: factPartDone, part: part})
		deliver(end)
		if s.generation != nil {
			t.Fatal("incomplete")
		}
		peer.retirePlayback()
	}
	if history {
		s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "owner"})
		s.replaceInstructions(nil)
		if p.grok {
			if err := p.writeAction(ctx, awaitTestValue(t, ctx, op.writes)); err != nil {
				t.Fatal(err)
			}
			if _, _, err := remote.Read(ctx); err != nil {
				t.Fatal(err)
			}
		}
		s.activitySelectionChanged()
		s.applyInstructionDenials(&memory.Registry{Registry: &sources.Registry{}})
		if s.operation != op || s.activities.selection.ID != "dcs" {
			t.Fatal("lost DCS")
		}
		s.launch(func() { _ = p.run(ctx, s.forwarder(op)) })
		ids := []string{"real-general"}
		if p.grok || chat {
			ids = append(ids, part.item)
		}
		verifyInstructionCleanup(t, ctx, p, remote, ids...)
		return
	}
	if order == "withdraw" {
		src.AllowInstructions = false
	}
	data, err := json.Marshal(object{"sources": []*memory.Source{src}, "revision": "changed", "general_instructions": []instructionRef{guideRef}})
	if err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, r.Path(), string(data))
	if strings.HasPrefix(order, "other_") {
		switch order {
		case "other_turn":
			d.token++
		case "other_epoch":
			peer.epoch = &deliveryEpoch{}
			d.mediaEpoch = peer.epoch
		case "other_peer":
			s.generation.origin = &voiceAttachment{epoch: peer.epoch}
		}
		deliver(end)
		if peer.output == 0 || peer.delivery != d || peer.outputSamples != 8 || peer.epoch.revoked.Load() {
			t.Fatal("unrelated output retired")
		}
		return
	}
	if order == "next_pcm" || order == "chat_pcm" {
		deliver(pcm)
	} else if !completed && order != "chat_install" {
		deliver(end)
	}
	if order == "chat_queued" {
		if peer.output == 0 || peer.delivery != d || peer.epoch.revoked.Load() {
			t.Fatal("generation stole writer completion")
		}
		s.retireMemoryOutput(memoryOutputExpired{peer, d})
	}
	next, err := reloadNotice(t, ctx, r, false)
	if err != nil {
		t.Fatal(err)
	}
	s.installMemoryRegistry(next)
	if order == "withdraw" {
		if peer.output != 0 || s.operation == op {
			t.Fatal("still running")
		}
		return
	}
	deliver(end)
	deliver(pcm)
	aborts := 0
	for len(peer.out) > 0 {
		item := <-peer.out
		if item.abort == d {
			aborts++
		}
		if item.fence != nil {
			delete(s.fences, item.fence)
		}
	}
	if peer.output != 0 {
		t.Fatal("open playback")
	}
	s.retireMemoryOutput(memoryOutputExpired{peer, d})
	notice("second")
	wantAborts := 1
	if completed {
		wantAborts = 0
	}
	if peer.output != 0 || len(op.pendingTimerSpeech) != 0 || len(op.writes) != 1 || aborts != wantAborts {
		t.Fatal("output", peer.output, "samples", peer.outputSamples, "aborts", aborts, "queued", len(op.pendingTimerSpeech), "writes", len(op.writes))
	}
	if next := <-op.writes; !next.announcement || next.turn == a.turn {
		t.Fatal("unexpected next write", next.kind, next.turn)
	}
}

func TestInstructionsLateNoticeHistory(t *testing.T) {
	parallelGitTest(t)
	for _, order := range []string{"switch", "withdraw", "openai", "reject", "overlap", "reverse", "close"} {
		t.Run(order, func(t *testing.T) { checkLateNoticeHistory(t, order) })
	}
}

func checkLateNoticeHistory(t *testing.T, order string) {
	s, p, remote, _ := instructionPlaybackFixture(t, order != "openai", nil)
	ctx, op, peer := s.ctx, s.operation, s.current
	p.rememberGeneralItem("real-general")
	stopped := make(chan error, 1)
	s.launch(func() { stopped <- p.run(ctx, s.forwarder(op)) })
	send := func(m object) {
		t.Helper()
		if err := writeJSONMessage(ctx, remote, m); err != nil {
			t.Fatal(err)
		}
	}
	accept := func(kind providerFactKind, id string) {
		t.Helper()
		e := awaitTestValue(t, ctx, s.events)
		f := e.(providerUpdate).fact
		if f.kind != kind || f.response != id || f.tool != nil {
			t.Fatal("unexpected provider effect", f.kind, f.response, f.tool)
		}
		if s.acceptProviderFact(f) {
			s.onProvider(f)
		}
	}
	write := func(kind string) object {
		t.Helper()
		a := awaitTestValue(t, ctx, op.writes)
		if a.announcement {
			if !s.beginProviderWrite(a) {
				t.Fatal("notice rejected")
			}
			a = s.providerInteraction(op, a)
		}
		if err := p.writeAction(ctx, a); err != nil {
			t.Fatal(err)
		}
		_, raw, err := remote.Read(ctx)
		var m object
		if err != nil || json.Unmarshal(raw, &m) != nil || m["type"] != kind {
			t.Fatal(err, string(raw))
		}
		return m
	}
	notice := func(id string) object {
		op.pendingTimerSpeech = append(op.pendingTimerSpeech, timerExpired{operation: op, kind: "real", timerID: id})
		s.advanceTimerSpeech()
		return write("response.create")
	}
	pending := func() int { p.dcsHistoryMu.Lock(); defer p.dcsHistoryMu.Unlock(); return len(p.pendingHistory) }
	first := notice("first")
	s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "owner"})
	s.replaceInstructions(nil)
	if p.grok {
		write("session.update")
	}
	s.activitySelectionChanged()
	if order == "close" {
		remote.CloseNow()
		if awaitTestValue(t, ctx, stopped) == nil || pending() != 0 {
			t.Fatal("history survived disconnect")
		}
		return
	}
	revoke := func() { s.applyInstructionDenials(&memory.Registry{Registry: &sources.Registry{}}) }
	if order == "withdraw" {
		revoke()
	}
	ids := []string{"real-general"}
	if order == "reject" {
		send(object{"type": "error", "error": object{"event_id": "rio-tool-1"}})
		send(pilotFinal("marker", "unrelated"))
		if f := awaitTestValue(t, ctx, s.events).(providerUpdate).fact; f.kind != factPilotFinal || pending() != 1 {
			t.Fatal("wrong ID settled notice", f.kind)
		}
		select {
		case <-p.expected.Load().identified:
			t.Fatal("wrong ID released identity")
		default:
		}
		send(providerCommandError(first))
		accept(factInvalid, "")
	} else {
		send(responseCreated("notice", "1"))
		accept(factCreated, "notice")
		if order == "switch" {
			send(responseTerminal("unrelated"))
			send(providerCommandError(first))
			send(pilotFinal("marker", "identified"))
			if f := awaitTestValue(t, ctx, s.events).(providerUpdate).fact; f.kind != factPilotFinal || pending() != 1 {
				t.Fatal("wrong terminal or late error settled notice", f.kind)
			}
		}
		if p.grok {
			ids = append(ids, "assistant-notice")
		}
		overlap := order == "overlap" || order == "reverse"
		finishSecond := func() { send(responseTerminal("second")); accept(factTerminal, "second") }
		if overlap {
			notice("second")
			send(responseCreated("second", "2"))
			accept(factCreated, "second")
			if pending() != 2 {
				t.Fatal("prior request replaced")
			}
			send(responsePCM("second", testPCM(8, 1)))
			accept(factPCM, "second")
			send(responsePartDone("second"))
			accept(factPartDone, "second")
			ids = append(ids, "assistant-second")
			if order == "reverse" {
				finishSecond()
				// Even after the newer reply is settled, only a General purge
				// must still wait for the old notice. Cancellation probes the wait
				// without relying on scheduling or a test-only timeout.
				probe, cancel := context.WithCancel(ctx)
				cancel()
				if p.awaitHistory(probe, true) != context.Canceled || p.awaitHistory(probe, false) != nil {
					t.Fatal("incorrect purge scope")
				}
			}
		}
		send(responsePCM("notice", testPCM(8, 1)))
		if !overlap {
			accept(factPCM, "notice")
		}
		send(responsePartDone("notice"))
		if !overlap {
			accept(factPartDone, "notice")
		}
		send(responseTerminal("notice"))
		accept(factTerminal, "notice")
		if overlap {
			if order == "overlap" {
				finishSecond()
			}
			if peer.outputSamples != 8 || peer.delivery.response != "second" {
				t.Fatal("wrong playback")
			}
			peer.retirePlayback()
		} else if peer.outputSamples != 0 {
			t.Fatal("retired audio delivered")
		}
	}
	if pending() != 0 {
		t.Fatal("unsettled requests", pending())
	}
	if order != "withdraw" {
		revoke()
	}
	if s.operation != op || s.activities.selection.ID != "dcs" || len(op.writes) != 0 {
		t.Fatal("unexpected transition or replay")
	}
	verifyInstructionCleanup(t, ctx, p, remote, ids...)
}

func TestInstructionsRenewBeforeRestore(t *testing.T) {
	for _, order := range []string{"owner_first", "registry_first", "after_restore", "citation_removed"} {
		t.Run(order, func(t *testing.T) { testRenewBeforeRestore(t, order, stationFiles(t, "station", "guide")) })
	}
}

func testRenewBeforeRestore(t *testing.T, order string, src *memory.Source) {
	g := newGitRequests(t)
	gitDirectory(t, src)
	grantInstructions(t, src, "", guideRef)
	refs := []instructionRef{guideRef}
	regs := []*memory.Source{src}
	pins := map[string]string{src.ID: noticePin}
	if order == "citation_removed" {
		other := stationFiles(t, "other", "citation")
		gitDirectory(t, other)
		regs = append(regs, other)
		pins[other.ID] = strings.Repeat("c", 40)
	}
	r := g.openSources(memoryConfig(t, regs...), pins)
	g.instructionGuide(src.Root, noticePin, "guide")
	// Check the provider history snapshot, the retained citation when
	// present and the final guide verification only on an actual restore.
	g.Expect(src.Root, 1, "commit\n", "cat-file", "-t", noticePin)
	if order == "citation_removed" {
		g.Expect(src.Root, 1, "commit\n", "cat-file", "-t", noticePin)
		g.Expect(regs[1].Root, 2, "commit\n", "cat-file", "-t", pins["other"])
	}
	if order == "after_restore" || order == "citation_removed" {
		g.Expect(src.Root, 1, "commit\n", "cat-file", "-t", noticePin)
	}
	r.GeneralInstructions = refs
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	client, remote := instructionSocket(t, ctx)
	p := &realtimeProvider{conn: client}
	connected := make(chan struct{})
	op := &voiceOperation{ctx: ctx, cancel: cancel, origin: &voiceAttachment{attachment: &attachment{shared: true}}}
	op.setupCtx, op.stopSetup = context.WithCancel(ctx)
	s := &voiceService{ctx: ctx, memory: r, operation: op, events: make(chan any, 1), config: serviceConfig{mode: "general", setup: func(ctx context.Context, _ object) (streamingProvider, error) {
		select {
		case <-connected:
			return p, nil
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	}}}
	defer func() { cancel(); s.workers.Wait() }()
	s.shared.Open()
	op.sharedID = s.shared.ID()
	if !s.ensureGeneralInstructions() {
		t.Fatal("admission")
	}
	answer := s.completedMemory(&memoryScope{registry: r, guidance: s.guidance})
	if order == "citation_removed" {
		answer.retainReference(r.Snapshot(ctx, "")[r.Sources[1]])
	}
	s.recordExchange(object{"type": "transcript", "speaker": "rio", "text": "previous", "final": true}, answer, 1)
	s.activities.selection.Start("dcs", activityCoreBinding{make(chan struct{}), "owner"})
	s.replaceInstructions(nil)
	s.startProviderSetup(op)
	if op.generalMemory == nil || !op.generalMemory.valid() {
		t.Fatal("expected restorable General answer")
	}
	if order == "owner_first" {
		s.applyInstructionDenials(&memory.Registry{Registry: &sources.Registry{}})
	} else if order == "registry_first" {
		memoryWrite(t, r.Path(), "{\"sources\":[]}")
		if r.IsCurrent() || s.generalVersion.retired.Load() {
			t.Fatal("expected pending policy event")
		}
	}
	close(connected)
	result := awaitTestValue(t, ctx, s.events).(setupResult)
	if order == "after_restore" || order == "citation_removed" {
		_, frame, err := remote.Read(ctx)
		if err != nil || !strings.Contains(string(frame), "rio-general-restore") {
			t.Fatal(err, string(frame))
		}
		if order == "citation_removed" {
			raw, err := json.Marshal(object{"sources": []*memory.Source{src}, "general_instructions": refs})
			if err != nil {
				t.Fatal(err)
			}
			memoryWrite(t, r.Path(), string(raw))
			next, err := reloadNotice(t, ctx, r, false)
			if err != nil {
				t.Fatal(err)
			}
			s.installMemoryRegistry(next)
			if s.generalVersion == nil || !s.generalVersion.valid() {
				t.Fatal("lost separate guide")
			}
		} else {
			memoryWrite(t, r.Path(), "{\"sources\":[]}")
		}
	}
	s.setupFinished(result)
	if s.operation != op || op.provider != p || s.activities.selection.ID != "dcs" || ctx.Err() != nil {
		t.Fatal("lost DCS during General renewal", result.err)
	}
	if order == "after_restore" || order == "citation_removed" {
		verifyInstructionCleanup(t, ctx, p, remote, "rio-general-restore")
		return
	}
	// A skipped restore must produce neither an old item nor a spurious delete.
	verifyInstructionCleanup(t, ctx, p, remote)
}
