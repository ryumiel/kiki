package runloop

import (
	"context"
	"fmt"
	"sync"
)

// Delivery belongs to one queued action. Started records that its primary
// effect may have escaped. Cancellation still fences every subsequent send.
type Delivery struct {
	mu                       sync.Mutex
	begun, started, canceled bool
	authorize                func() bool
}

func (d *Delivery) Require(authorize func() bool) {
	d.mu.Lock()
	defer d.mu.Unlock()
	d.authorize = authorize
}

func (d *Delivery) Claim(expired, valid func() bool) (bool, error) {
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.started || d.canceled {
		return false, nil
	}
	if expired() {
		return false, context.DeadlineExceeded
	}
	if !d.allowed(valid) {
		d.canceled = true
		return false, context.Canceled
	}
	d.started = true
	return true, nil
}

func (d *Delivery) allowed(valid func() bool) bool {
	return !d.canceled && (d.authorize == nil || d.authorize()) && (valid == nil || valid())
}

func (d *Delivery) Cancel() bool {
	d.mu.Lock()
	defer d.mu.Unlock()
	d.canceled = true
	return !d.started
}

func (d *Delivery) Started() bool {
	d.mu.Lock()
	defer d.mu.Unlock()
	return d.started
}

// Begin reserves the sole writer for this sequence, including auxiliary
// messages sent before the primary response is claimed.
func (d *Delivery) Begin() bool {
	d.mu.Lock()
	defer d.mu.Unlock()
	// A canceled first attempt still needs to report why it was unsent.
	if d.begun || d.started {
		return false
	}
	d.begun = true
	return true
}

// ErrRevoked means the transport callback was never entered.
var ErrRevoked = fmt.Errorf("delivery revoked: %w", context.Canceled)

// Permit binds a destination and an immutable prepared payload in send.
// Copies share one claim. Only bounded authority checks run under the lock.
// Never hold the session's cancellation path behind transport I/O.
type Permit func() error

func (d *Delivery) Prepare(valid func() bool, send func() error) Permit {
	used := false
	return func() error {
		d.mu.Lock()
		allowed := !used && d.allowed(valid)
		used = true
		d.mu.Unlock()
		if !allowed {
			return ErrRevoked
		}
		return send()
	}
}
