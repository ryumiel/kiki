package runloop

import (
	"context"
	"errors"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
)

func TestOriginalRequestOnly(t *testing.T) {
	scope := Scope{Operation: "op", Generation: 1, Conversation: "chat", Activity: 4}
	registry := calls.NewRegistry(scope.Operation, 2)
	first, second := &calls.Call{CallID: "same"}, &calls.Call{CallID: "same"}
	if !registry.Register(1, "a", first, false) || !registry.Register(2, "b", second, false) {
		t.Fatal("register")
	}
	r := Start(scope)
	replacement := Start(scope)
	if !r.Accepts(first, "a") || r.Accepts(second, "b") || !r.Admit(first, nil, false) {
		t.Fatal("wrong model correlation")
	}
	if !r.Current(&r, scope) || r.Current(&replacement, scope) {
		t.Fatal("replacement inherited request")
	}
	scope.Activity++
	if r.Current(&r, scope) {
		t.Fatal("continued in next Activity")
	}
	scope.Activity--
	scope.Conversation = "new"
	if r.Current(&r, scope) {
		t.Fatal("continued in next conversation")
	}
	r.Retire()
	if r.Settle(second) || !r.Settle(first) || r.Settle(first) || r.Accepts(first, "a") {
		t.Fatal("late settlement")
	}
}

func TestRetireBeforeAudio(t *testing.T) {
	for _, kind := range []string{"clock", "memory", "scoped"} {
		t.Run(kind, func(t *testing.T) {
			var r Request
			call := &calls.Call{CallID: "a"}
			switch kind {
			case "clock":
				r.QueueClock(call)
			case "memory":
				r.QueueMemory(call)
			case "scoped":
				r.Admit(call, nil, true)
			}
			if !r.WaitingForAudio() {
				t.Fatal("missing pending work")
			}
			r.Retire()
			scoped, clock, memory := r.DrainAudio()
			if scoped != nil || clock != nil || memory != nil || r.Settle(call) || r.StartMemory(call) {
				t.Fatal("late playback started work")
			}
		})
	}
}

func TestPermitOrdering(t *testing.T) {
	for _, event := range []string{"cancel", "grant", "citation", "sent"} {
		t.Run(event, func(t *testing.T) {
			var d Delivery
			grant, citation := true, true
			d.Require(func() bool { return grant })
			writes := 0
			send := d.Prepare(func() bool { return citation }, func() error { writes++; return nil })
			copyOfSend := send
			switch event {
			case "cancel":
				d.Cancel()
			case "grant":
				grant = false
			case "citation":
				citation = false
			}
			err := send()
			if event == "sent" {
				if err != nil || writes != 1 {
					t.Fatal("send failed")
				}
			} else if !errors.Is(err, context.Canceled) || writes != 0 {
				t.Fatal("revoked payload sent")
			}
			grant, citation = true, true
			if !errors.Is(copyOfSend(), context.Canceled) {
				t.Fatal("replayed permit")
			}
		})
	}
}

func TestCancellationDuringConfiguration(t *testing.T) {
	var d Delivery
	entered, release := make(chan struct{}), make(chan struct{})
	config := d.Prepare(nil, func() error { close(entered); <-release; return nil })
	result := d.Prepare(nil, func() error { t.Fatal("result sent"); return nil })
	done := make(chan error, 1)
	go func() { done <- config() }()
	<-entered
	d.Cancel()
	close(release)
	if err := <-done; err != nil {
		t.Fatal(err)
	}
	if !errors.Is(result(), context.Canceled) {
		t.Fatal("unfenced result")
	}
}

func TestScopeChangeFencesPendingDelivery(t *testing.T) {
	scope := Scope{Operation: "op", Conversation: "original", Activity: 1}
	r := Start(scope)
	var d Delivery
	if !r.BindResult(scope, &d) || !d.Begin() {
		t.Fatal("missing writer")
	}
	if ok, _ := d.Claim(func() bool { return false }, nil); !ok {
		t.Fatal("missing initial claim")
	}
	result := d.Prepare(nil, func() error { t.Fatal("sent to replacement"); return nil })
	scope.Activity++
	r.ScopeChanged(scope)
	if !errors.Is(result(), ErrRevoked) || r.BindResult(scope, &Delivery{}) || !d.Started() {
		t.Fatal("changed scope retained delivery or lost prior claim")
	}
}

func TestCancellationDuringSourceValidation(t *testing.T) {
	var d Delivery
	send := d.Prepare(func() bool {
		if !d.mu.TryLock() {
			t.Error("source verification holds cancellation lock")
			return false
		}
		d.mu.Unlock()
		return d.Cancel()
	}, func() error { t.Fatal("sent after cancellation"); return nil })
	if !errors.Is(send(), ErrRevoked) {
		t.Fatal("validation ignored cancellation")
	}
}

func TestClaimChecksAfterSourceValidation(t *testing.T) {
	for _, event := range []string{"cancel", "authority", "deadline"} {
		t.Run(event, func(t *testing.T) {
			var d Delivery
			authorized, expired := true, false
			d.Require(func() bool { return authorized })
			ok, err := d.Claim(func() bool { return expired }, func() bool {
				switch event {
				case "cancel":
					return d.Cancel()
				case "authority":
					authorized = false
				case "deadline":
					expired = true
				}
				return true
			})
			if ok || d.Started() || event == "authority" && !errors.Is(err, context.Canceled) || event == "deadline" && !errors.Is(err, context.DeadlineExceeded) {
				t.Fatalf("invalid claim: %v %v", ok, err)
			}
		})
	}
}
