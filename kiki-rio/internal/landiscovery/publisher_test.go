package landiscovery

import (
	"context"
	"errors"
	"net/netip"
	"testing"
	"testing/synctest"
	"time"
)

func TestPublisherWithdrawTimeoutKeepsRegistrationOwned(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		type registration struct {
			address netip.AddrPort
			release chan struct{}
		}
		started := make(chan registration, 2)
		publisher := &Publisher{publish: func(ctx context.Context, address netip.AddrPort) error {
			release := make(chan struct{})
			started <- registration{address, release}
			<-ctx.Done()
			<-release
			return nil
		}}
		first := netip.MustParseAddrPort("192.168.1.2:7202")
		second := netip.MustParseAddrPort("192.168.1.3:7202")
		publisher.Set(first)
		old := <-started

		ctx, cancel := context.WithTimeout(context.Background(), time.Second)
		defer cancel()
		if err := publisher.Withdraw(ctx); !errors.Is(err, context.DeadlineExceeded) {
			t.Errorf("unconfirmed withdrawal = %v, want deadline", err)
		}

		confirmed := make(chan error, 1)
		go func() { confirmed <- publisher.Withdraw(context.Background()) }()
		synctest.Wait()
		publisher.Set(second)
		synctest.Wait()
		if len(started) != 0 || len(confirmed) != 0 {
			t.Error("unconfirmed withdrawal released the active registration")
		}
		close(old.release)
		if err := <-confirmed; err != nil {
			t.Errorf("late withdrawal confirmation = %v", err)
		}
		replacement := <-started
		if replacement.address != second {
			t.Errorf("replacement address = %v, want %v", replacement.address, second)
		}
		close(replacement.release)
		if err := publisher.Withdraw(context.Background()); err != nil {
			t.Errorf("replacement withdrawal = %v", err)
		}
	})
}

func TestPublisherWithdrawsBeforeReplacement(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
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
		synctest.Wait()
		select {
		case extra := <-started:
			close(extra.finish)
			t.Fatal("replacement started before withdrawal completed")
		default:
		}
		initial.finish <- struct{}{}
		replacement := next()
		if replacement.address != second {
			t.Errorf("replacement bound %v, want %v", replacement.address, second)
		}
		publisher.Set(netip.AddrPort{})
		withdrawn(replacement)
	})
}
