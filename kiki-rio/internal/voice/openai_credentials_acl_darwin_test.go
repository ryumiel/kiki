//go:build darwin && cgo

package voice

import (
	"context"
	"testing"
	"testing/synctest"
	"time"
)

func TestPersonalSourceDarwinNativeACLDeadline(t *testing.T) {
	for _, mode := range []string{"canceled", "timeout"} {
		t.Run(mode, func(t *testing.T) {
			synctest.Test(t, func(t *testing.T) {
				slot := make(chan struct{}, 1)
				started := make(chan struct{})
				release := make(chan struct{})
				defer close(release)
				ctx, cancel := context.WithCancel(t.Context())
				defer cancel()
				result := make(chan bool, 1)
				go func() {
					result <- waitForDarwinACL(ctx, slot, func() bool {
						close(started)
						<-release
						return true
					})
				}()
				select {
				case <-started:
				case <-time.After(2 * time.Second):
					t.Fatal("synthetic ACL lookup did not start")
				}
				if mode == "canceled" {
					cancel()
				}
				select {
				case private := <-result:
					if private {
						t.Fatal("a stalled lookup established ACL safety")
					}
				case <-time.After(2 * time.Second):
					t.Fatal("the caller waited for a stalled ACL lookup")
				}
				called := make(chan struct{}, 1)
				if waitForDarwinACL(t.Context(), slot, func() bool {
					called <- struct{}{}
					return true
				}) {
					t.Fatal("a second ACL lookup acquired the occupied slot")
				}
				select {
				case <-called:
					t.Fatal("a second ACL lookup started while the first was stalled")
				default:
				}
			})
		})
	}
}
