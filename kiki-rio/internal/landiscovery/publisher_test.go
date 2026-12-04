package landiscovery

import (
	"context"
	"net/netip"
	"testing"
	"time"
)

func TestPublisherWithdrawsBeforeReplacement(t *testing.T) {
	type registration struct {
		address netip.AddrPort
		ctx     context.Context
		finish  chan struct{}
	}
	started := make(chan registration, 2)
	publisher := &Publisher{publish: func(ctx context.Context, address netip.AddrPort) error {
		active := registration{address, ctx, make(chan struct{})}
		started <- active
		<-active.finish
		return nil
	}}
	next := func() registration {
		t.Helper()
		select {
		case ad := <-started:
			t.Cleanup(func() { close(ad.finish) })
			return ad
		case <-time.After(time.Second):
			t.Fatal("registration did not start")
			return registration{}
		}
	}
	withdrawn := func(ad registration) {
		t.Helper()
		select {
		case <-ad.ctx.Done():
		case <-time.After(time.Second):
			t.Fatal("registration was not canceled")
		}
	}
	first := netip.MustParseAddrPort("192.168.1.2:7202")
	second := netip.MustParseAddrPort("[fd00::1]:7202")
	publisher.Set(first)
	initial := next()
	if initial.address != first {
		t.Errorf("first registration bound %v, want %v", initial.address, first)
	}
	publisher.Set(first)
	if initial.ctx.Err() != nil {
		t.Fatal("identical state canceled the registration")
	}
	publisher.Set(netip.AddrPort{})
	withdrawn(initial)
	publisher.Set(second)
	select {
	case extra := <-started:
		close(extra.finish)
		t.Fatal("replacement started before withdrawal completed")
	case <-time.After(10 * time.Millisecond):
	}
	initial.finish <- struct{}{}
	replacement := next()
	if replacement.address != second {
		t.Errorf("replacement bound %v, want %v", replacement.address, second)
	}
	publisher.Set(netip.AddrPort{})
	withdrawn(replacement)
}
