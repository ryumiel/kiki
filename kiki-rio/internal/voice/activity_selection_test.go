package voice

import "testing"

func TestActivitySelectionCorePreference(t *testing.T) {
	localDevice, remoteDevice := [16]byte{1}, [16]byte{2}
	local := activityCoreCandidate{
		binding: activityCoreBinding{make(chan struct{}), "local"}, device: localDevice,
		name: "Tomcat", host: "Cockpit PC", ready: true,
	}
	remote := activityCoreCandidate{
		binding: activityCoreBinding{make(chan struct{}), "remote"}, device: remoteDevice,
		name: "Hornet", host: "Other PC", ready: true, missionReady: true,
	}
	otherLocal := local
	otherLocal.binding.logicalID = "other local"
	otherRemote := remote
	otherRemote.binding.logicalID = "other remote"
	unready := remote
	unready.ready = false
	unenrolled := remote
	unenrolled.binding.enrollment = nil
	revoked := remote
	revokedEnrollment := make(chan struct{})
	close(revokedEnrollment)
	revoked.binding.enrollment = revokedEnrollment

	for _, tt := range []struct {
		name       string
		target     string
		candidates []activityCoreCandidate
		result     activityStartResult
		binding    activityCoreBinding
	}{
		{"named Core wins", "Hornet", []activityCoreCandidate{local, remote}, activityStarted, remote.binding},
		{"named host wins", "Other PC", []activityCoreCandidate{local, remote}, activityStarted, remote.binding},
		{"named Core unavailable", "Hornet", []activityCoreCandidate{local, unready}, activityCoreUnavailable, activityCoreBinding{}},
		{"named Core unenrolled", "Hornet", []activityCoreCandidate{local, unenrolled}, activityCoreUnavailable, activityCoreBinding{}},
		{"named Core revoked", "Hornet", []activityCoreCandidate{local, revoked}, activityCoreUnavailable, activityCoreBinding{}},
		{"named Core ambiguous", "Hornet", []activityCoreCandidate{local, remote, otherRemote}, activityCoreAmbiguous, activityCoreBinding{}},
		{"local without mission wins", "", []activityCoreCandidate{remote, local}, activityStarted, local.binding},
		{"local ambiguous", "", []activityCoreCandidate{local, remote, otherLocal}, activityCoreAmbiguous, activityCoreBinding{}},
		{"sole remote", "", []activityCoreCandidate{remote}, activityStarted, remote.binding},
		{"remote ambiguous", "", []activityCoreCandidate{remote, otherRemote}, activityCoreAmbiguous, activityCoreBinding{}},
		{"no eligible Core", "", []activityCoreCandidate{unready, unenrolled, revoked}, activityCoreUnavailable, activityCoreBinding{}},
	} {
		t.Run(tt.name, func(t *testing.T) {
			var selection activitySelection
			if got := selectTestCore(&selection, tt.target, localDevice, tt.candidates); got != tt.result {
				t.Fatalf("start result = %v, want %v", got, tt.result)
			}
			want := activitySelection{}
			if tt.result == activityStarted {
				want = activitySelection{ID: reservedCoreActivity, Core: tt.binding, Revision: 1}
			}
			if selection != want {
				t.Fatalf("selection = %+v, want %+v", selection, want)
			}
		})
	}
}

func TestActivitySelectionExclusiveStartAndExplicitEnd(t *testing.T) {
	core := activityCoreCandidate{binding: activityCoreBinding{make(chan struct{}), "Core"}, ready: true}
	candidates := []activityCoreCandidate{core}
	var selection activitySelection
	if startSelection(&selection, ReservedTrainingActivity, activityCoreBinding{}) != activityStarted || selectTestCore(&selection, "", [16]byte{}, candidates) != activityAlreadySelected {
		t.Fatal("a DCS Start replaced Flight Training")
	}
	if selection.End(reservedCoreActivity) || selection.ID != ReservedTrainingActivity {
		t.Fatal("End DCS changed Flight Training")
	}
	if !selection.End(ReservedTrainingActivity) || selectTestCore(&selection, "", [16]byte{}, candidates) != activityStarted {
		t.Fatal("explicit End did not allow a separate DCS Start")
	}
	if startSelection(&selection, ReservedTrainingActivity, activityCoreBinding{}) != activityAlreadySelected || selectTestCore(&selection, "", [16]byte{}, candidates) != activityAlreadySelected {
		t.Fatal("a second Start changed a selected DCS activity")
	}
}

func TestActivitySelectionRecoveryAndOfflineEnd(t *testing.T) {
	core := activityCoreCandidate{binding: activityCoreBinding{make(chan struct{}), "Core"}, ready: true}
	var selection activitySelection
	if selectTestCore(&selection, "", [16]byte{}, []activityCoreCandidate{core}) != activityStarted {
		t.Fatal("a ready Core without a mission must be selectable")
	}
	check := func(candidates []activityCoreCandidate, want activityCoreAvailability) {
		t.Helper()
		if got := coreAvailability(selection, candidates); got != want {
			t.Fatalf("availability = %+v, want %+v", got, want)
		}
	}
	check([]activityCoreCandidate{core}, activityCoreAvailability{ready: true})
	check(nil, activityCoreAvailability{})
	if selection.ID != reservedCoreActivity {
		t.Fatal("Core loss cleared the selection")
	}
	core.missionReady = true
	unready := core
	unready.ready = false
	differentCore := core
	differentCore.binding.logicalID = "another Core on this enrollment"
	check([]activityCoreCandidate{unready, differentCore}, activityCoreAvailability{})
	check([]activityCoreCandidate{core, core}, activityCoreAvailability{})
	check([]activityCoreCandidate{core}, activityCoreAvailability{ready: true, missionReady: true})
	check(nil, activityCoreAvailability{})
	if !selection.End(reservedCoreActivity) {
		t.Fatal("End DCS failed while the Core was offline")
	}
	check([]activityCoreCandidate{core}, activityCoreAvailability{})
}

func TestActivitySelectionDoesNotInheritReenrolledCore(t *testing.T) {
	enrollment := make(chan struct{})
	core := activityCoreCandidate{
		binding: activityCoreBinding{enrollment, "Core"}, device: [16]byte{1},
		name: "Tomcat", host: "Cockpit PC", ready: true, missionReady: true,
	}
	var selection activitySelection
	if selectTestCore(&selection, core.name, core.device, []activityCoreCandidate{core}) != activityStarted {
		t.Fatal("initial Core was not selected")
	}
	close(enrollment)
	newCore := core
	newCore.binding.enrollment = make(chan struct{})
	if coreAvailability(selection, []activityCoreCandidate{core, newCore}).ready {
		t.Fatal("revoked or re-enrolled Core inherited availability")
	}
	selection.Revoke(enrollment)
	if selection.ID != "" {
		t.Fatal("revocation did not clear DCS selection")
	}
	if selectTestCore(&selection, newCore.name, newCore.device, []activityCoreCandidate{newCore}) != activityStarted {
		t.Fatal("the new enrollment was unavailable for an explicit Start")
	}
	selection.Revoke(enrollment)
	if !coreAvailability(selection, []activityCoreCandidate{newCore}).ready {
		t.Fatal("a late notification for the old enrollment cleared the new selection")
	}
}

func selectTestCore(selection *activitySelection, target string, device [16]byte, candidates []activityCoreCandidate) activityStartResult {
	if selection.ID != "" {
		return activityAlreadySelected
	}
	core, result := chooseActivityCore(target, device, candidates)
	if result != activityStarted {
		return result
	}
	return startSelection(selection, reservedCoreActivity, core)
}

func startSelection(s *activitySelection, id string, b activityCoreBinding) activityStartResult {
	if s.Start(id, b) {
		return activityStarted
	}
	return activityAlreadySelected
}
