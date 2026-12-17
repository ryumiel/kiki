package runloop

import (
	"context"
	"fmt"
	"sync"
)

// Delivery belongs to one queued action. Started records that its primary
// effect may have escaped. Cancellation still fences every subsequent send.
type Delivery struct {
	owner                    *Request
	mu                       sync.Mutex
	begun, started, canceled bool
	authorize                func() bool
}

// Bind is called by the event loop before releasing the ordered writer.
func (d *Delivery) Bind(owner *Request) bool {
	if d.owner != nil && d.owner != owner {
		return false
	}
	d.owner = owner
	return true
}

// RequestDone wakes workers waiting for a resource before their claim.
// After the claim the adapter keeps its original execution context.
func (d *Delivery) RequestDone() <-chan struct{} {
	if d.owner == nil {
		return nil
	}
	return d.owner.done
}

func (d *Delivery) Eligible() bool { return d.owner.Live() }

func (d *Delivery) Require(authorize func() bool) {
	d.mu.Lock()
	defer d.mu.Unlock()
	d.authorize = authorize
}

// Start is the single-use claim for a local worker without a transport deadline.
func (d *Delivery) Start() bool {
	ok, _ := d.Claim(func() bool { return false }, nil)
	return ok
}

// Claim is the single-use permit for the primary write. Only the final
// decision shares the cancellation lock. Source checks may block on storage.
func (d *Delivery) Claim(expired, valid func() bool) (bool, error) {
	d.mu.Lock()
	if d.started || d.canceled {
		d.mu.Unlock()
		return false, nil
	}
	authorize := d.authorize
	d.mu.Unlock()
	// Announcement authorization can itself invalidate the source. Check
	// that source outside the lock, then recheck the live grant at claim.
	allowed := valid == nil || (authorize == nil || authorize()) && valid()
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.started || d.canceled {
		return false, nil
	}
	if expired() {
		return false, context.DeadlineExceeded
	}
	if !allowed || d.authorize != nil && !d.authorize() {
		d.canceled = true
		return false, context.Canceled
	}
	if !d.owner.Claim(func() bool { d.started = true; return true }) {
		return false, context.Canceled
	}
	return true, nil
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
// Copies share one claim. Check the live grant after source validation.
// Never hold the session's cancellation path behind transport I/O.
type Permit func() error

func (d *Delivery) Prepare(valid func() bool, send func() error) Permit {
	used := false
	return func() error {
		d.mu.Lock()
		if used || d.canceled {
			d.mu.Unlock()
			return ErrRevoked
		}
		used = true
		d.mu.Unlock()
		if valid != nil && !valid() {
			return ErrRevoked
		}
		d.mu.Lock()
		allowed := !d.canceled && (d.authorize == nil || d.authorize()) && d.owner.Live()
		d.mu.Unlock()
		if !allowed {
			return ErrRevoked
		}
		return send()
	}
}
