package voice

import (
	"context"
	"encoding/json"
	"os"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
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
		memoryWrite(t, r.config, string(raw))
		if s.admitInput(&voiceAttachment{attachment: &attachment{}}, command{}) {
			t.Fatal("admitted during reload")
		}
		next, err := reloadMemory(ctx, r.config, r)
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
	ref := instructionRef{"other", "guide.md", "assistant"}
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
		memoryWrite(t, r.config, string(raw))
		ticks <- time.Time{}
	}
	if err := os.Mkdir(r.config+".lock", 0700); err != nil {
		t.Fatal(err)
	}
	change(false)
	denial := awaitTestValue(t, ctx, s.events).(instructionPolicyObserved)
	if r.current() {
		t.Fatal("old registry still current")
	}
	if err := os.Remove(r.config + ".lock"); err != nil {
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
