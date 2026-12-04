package landiscovery

import (
	"testing"
	"testing/synctest"
)

func TestWindowsWithdrawalRetriesOnlyCompletedAttempts(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		const failure = 13
		const instance = 100
		request := &registrationRequest{instance: instance, interfaceID: 7}
		attempts := make(chan uintptr, 4)
		done := make(chan struct{})
		go func() {
			defer close(done)
			first := true
			withdrawService(request, instance, func(req *registrationRequest) uintptr {
				if req != request || req.instance != instance || req.interfaceID != 7 {
					t.Error("withdrawal changed native ownership")
				}
				attempts <- req.context
				if first {
					first = false
					return failure
				}
				return dnsRequestPending
			}, func() {})
		}()
		syncFailure, pending := <-attempts, <-attempts
		synctest.Wait()
		if len(attempts) != 0 {
			t.Error("submitted duplicate withdrawal while a callback was pending")
		}
		registrationComplete(failure, pending, 0)
		retry := <-attempts
		if syncFailure == pending || syncFailure == retry || pending == retry {
			t.Error("withdrawal reused a callback cookie")
		}
		registrationComplete(0, pending, 0)
		synctest.Wait()
		select {
		case <-done:
			t.Error("stale callback confirmed the new request")
		default:
		}
		registrationComplete(0, retry, 0)
		<-done
	})
}
