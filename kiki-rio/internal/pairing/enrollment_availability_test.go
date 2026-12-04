//go:build windows || (darwin && cgo)

package pairing

import "testing"

func expectEnrollmentAvailability(t *testing.T, host *Host, want bool) <-chan struct{} {
	t.Helper()
	open, changed := host.EnrollmentAvailability()
	if open != want {
		t.Fatalf("enrollment available = %v, want %v", open, want)
	}
	return changed
}

func expectEnrollmentInvalidation(t *testing.T, changed <-chan struct{}, want bool) {
	t.Helper()
	select {
	case <-changed:
		if !want {
			t.Fatal("current enrollment readiness was unexpectedly invalidated")
		}
	default:
		if want {
			t.Fatal("enrollment readiness was not invalidated")
		}
	}
}

func TestEnrollmentAvailabilityReplacementExpiryAndClose(t *testing.T) {
	host, _, _ := managementFixture(t)
	idle := expectEnrollmentAvailability(t, host, false)
	_, err := host.IssueCode()
	requireError(t, err, nil)
	expectEnrollmentInvalidation(t, idle, true)
	first := expectEnrollmentAvailability(t, host, true)
	host.mu.Lock()
	superseded := host.shortInvite
	host.mu.Unlock()

	_, err = host.IssueCode()
	requireError(t, err, nil)
	expectEnrollmentInvalidation(t, first, true)
	current := expectEnrollmentAvailability(t, host, true)

	host.expireShortInvitation(superseded)
	expectEnrollmentInvalidation(t, current, false)
	if expectEnrollmentAvailability(t, host, true) != current {
		t.Fatal("stale timer changed the current enrollment snapshot")
	}

	host.mu.Lock()
	invitation := host.shortInvite
	host.mu.Unlock()
	host.expireShortInvitation(invitation)
	expectEnrollmentInvalidation(t, current, true)
	idle = expectEnrollmentAvailability(t, host, false)

	requireError(t, host.Close(), nil)
	expectEnrollmentInvalidation(t, idle, true)
	if expectEnrollmentAvailability(t, host, false) != nil {
		t.Fatal("a closed host still provides an enrollment change channel")
	}
}

func TestEnrollmentAvailabilityOnRegistrationOutcome(t *testing.T) {
	for _, outcome := range []string{"committed", "rolled back", "unknown"} {
		t.Run(outcome, func(t *testing.T) {
			host, _, _ := managementFixture(t)
			_, err := host.IssueCode()
			requireError(t, err, nil)
			open := expectEnrollmentAvailability(t, host, true)

			host.mu.Lock()
			if outcome == "rolled back" {
				host.store.backend = rollbackBackend{host.store.backend}
			}
			if outcome == "unknown" {
				host.store.backend = ambiguousBackend{snapshotBackend: host.store.backend, applied: true}
			}
			status := host.commitShortEnrollment(host.shortInvite, syntheticShortRegistration(97))
			host.mu.Unlock()

			wantStatus := "unavailable"
			if outcome == "committed" {
				wantStatus = "ok"
			}
			if status != wantStatus {
				t.Fatalf("registration status = %q, want %q", status, wantStatus)
			}
			stillOpen := outcome == "rolled back"
			expectEnrollmentInvalidation(t, open, !stillOpen)
			expectEnrollmentAvailability(t, host, stillOpen)
		})
	}
}
