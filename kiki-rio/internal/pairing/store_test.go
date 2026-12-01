package pairing

import (
	"bytes"
	"crypto/sha256"
	"encoding/gob"
	"encoding/json"
	"errors"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"sync"
	"testing"
	"time"

	bolt "go.etcd.io/bbolt"
)

type fixtureDB struct {
	path string
	db   *bolt.DB
}

func newFixtureDB(t *testing.T) *fixtureDB {
	t.Helper()
	file := &fixtureDB{path: filepath.Join(t.TempDir(), "pairing.db")}
	db, err := bolt.Open(file.path, 0600, nil)
	if err != nil {
		t.Fatal(err)
	}
	file.db = db
	t.Cleanup(func() { _ = file.db.Close() })
	if err := db.Update(func(tx *bolt.Tx) error {
		bucket, err := tx.CreateBucket([]byte(snapshotBucket))
		if err != nil {
			return err
		}
		return putSnapshot(bucket, snapshot{Installations: make(map[string]installation)})
	}); err != nil {
		t.Fatal(err)
	}
	return file
}

func (file *fixtureDB) reopen(t *testing.T) boltBackend {
	t.Helper()
	if err := file.db.Close(); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(file.path); err != nil {
		t.Fatal(err)
	}
	db, err := bolt.Open(file.path, 0600, nil)
	if err != nil {
		t.Fatal(err)
	}
	file.db = db
	return boltBackend{db}
}

type rollbackBackend struct {
	snapshotBackend
}

func (b rollbackBackend) commit(previous, next snapshot, check func() error) error {
	return b.snapshotBackend.commit(previous, next, func() error {
		if check != nil {
			if err := check(); err != nil {
				return err
			}
		}
		return errCommitNotApplied
	})
}

// Models the caller receiving an indeterminate outcome. The actual DB contains
// either the previous snapshot or the committed candidate when reopened.
type ambiguousBackend struct {
	snapshotBackend
	applied bool
}

func (b ambiguousBackend) commit(previous, next snapshot, check func() error) error {
	if b.applied {
		if err := b.snapshotBackend.commit(previous, next, check); err != nil {
			return err
		}
	}
	return errCommitUnknown
}

func fixtureVerifier(label string) verifier {
	return sha256.Sum256([]byte("test fixture " + label))
}

func fixtureInstallation(id string) installation {
	return installation{DeviceName: "Shared computer", AppName: "Fixture app " + id, Verifier: fixtureVerifier("installation " + id)}
}

func requireError(t *testing.T, got, want error) {
	t.Helper()
	if !errors.Is(got, want) {
		t.Fatalf("error = %v, want %v", got, want)
	}
}

func openFixtureStore(t *testing.T, backend snapshotBackend, now func() time.Time) *store {
	t.Helper()
	s, err := openStore(backend, now)
	if err != nil {
		t.Fatal(err)
	}
	return s
}

func assertStoredSnapshot(t *testing.T, backend boltBackend, expected snapshot) {
	t.Helper()
	persisted, err := backend.load()
	if err != nil {
		t.Fatal(err)
	}
	if !persisted.equal(expected) {
		t.Fatal("stored snapshot differs from expected state")
	}
}

type fixtureStep struct {
	AtMS             int
	Action           string
	Code             string
	Installation     string
	VerifierAccepted bool
	FailCommit       bool
	Result           string
	ActiveCode       *string
	Installations    []string
}

func TestPairingStateFixtures(t *testing.T) {
	raw, err := os.ReadFile("../../testdata/pairing/state-transitions.json")
	if err != nil {
		t.Fatal(err)
	}
	var vectors struct {
		Scenarios []struct {
			Name  string
			Steps []fixtureStep
		}
	}
	if err := json.Unmarshal(raw, &vectors); err != nil {
		t.Fatal(err)
	}
	if len(vectors.Scenarios) != 5 {
		t.Fatalf("got %d fixture scenarios, want 5", len(vectors.Scenarios))
	}
	for _, scenario := range vectors.Scenarios {
		t.Run(scenario.Name, func(t *testing.T) {
			file := newFixtureDB(t)
			backend := boltBackend{file.db}
			start := time.Date(2026, 11, 29, 0, 0, 0, 0, time.UTC)
			now := start
			clock := func() time.Time { return now }
			s := openFixtureStore(t, backend, clock)
			sequences := make(map[string]uint64)
			deadlines := make(map[string]time.Time)
			for i, step := range scenario.Steps {
				t.Logf("step %d: %s at %d ms", i+1, step.Action, step.AtMS)
				now = start.Add(time.Duration(step.AtMS) * time.Millisecond)
				s.backend = backend
				if step.FailCommit {
					s.backend = rollbackBackend{backend}
				}
				err := runFixtureStep(t, file, &backend, &s, step, sequences, deadlines)
				switch step.Result {
				case "rejected":
					requireError(t, err, errRejected)
				case "commitFailed":
					requireError(t, err, errCommitNotApplied)
				case "issued", "paired", "revoked", "restarted":
					requireError(t, err, nil)
				default:
					t.Fatalf("unknown fixture result %q", step.Result)
				}
				assertFixtureState(t, s.state, now, step, sequences, deadlines)
				assertStoredSnapshot(t, backend, s.state)
			}
			assertStoredSnapshot(t, file.reopen(t), s.state)
		})
	}
}

func runFixtureStep(t *testing.T, file *fixtureDB, backend *boltBackend, s **store, step fixtureStep, sequences map[string]uint64, deadlines map[string]time.Time) error {
	t.Helper()
	switch step.Action {
	case "issue":
		sequence, err := (*s).issue(fixtureVerifier(step.Code))
		if err == nil {
			sequences[step.Code] = sequence
			deadlines[step.Code] = (*s).now().Add(5 * time.Minute)
		}
		return err
	case "redeem":
		proof := fixtureVerifier(step.Code)
		if !step.VerifierAccepted {
			proof = fixtureVerifier("rejected")
		}
		return (*s).redeem(sequences[step.Code], proof, step.Installation, fixtureInstallation(step.Installation))
	case "revoke":
		return (*s).revoke(step.Installation, (*s).state.Installations[step.Installation].Generation)
	case "restart":
		*backend = file.reopen(t)
		assertStoredSnapshot(t, *backend, (*s).state)
		*s = openFixtureStore(t, *backend, (*s).now)
		return nil
	default:
		t.Fatalf("unknown fixture action %q", step.Action)
		return nil
	}
}

func assertFixtureState(t *testing.T, state snapshot, now time.Time, step fixtureStep, sequences map[string]uint64, deadlines map[string]time.Time) {
	t.Helper()
	redeemable := state.Active != nil && now.Before(state.Active.ExpiresAt)
	if step.ActiveCode == nil {
		if redeemable {
			t.Fatal("unexpected redeemable code")
		}
	} else {
		label := *step.ActiveCode
		if !redeemable || state.Sequence != sequences[label] ||
			state.Active.Verifier != fixtureVerifier(label) || !state.Active.ExpiresAt.Equal(deadlines[label]) {
			t.Fatal("wrong redeemable code or deadline")
		}
	}
	if !slices.Equal(slices.Sorted(maps.Keys(state.Installations)), step.Installations) {
		t.Fatal("wrong installation set")
	}
	for _, id := range step.Installations {
		record := state.Installations[id]
		if record.Generation == 0 {
			t.Fatal("new installation has no enrollment generation")
		}
		record.Generation = 0
		if record != fixtureInstallation(id) {
			t.Fatal("wrong installation metadata or verifier")
		}
	}
}

func TestConcurrentRedemption(t *testing.T) {
	file := newFixtureDB(t)
	now := time.Now()
	s := openFixtureStore(t, boltBackend{file.db}, func() time.Time { return now })
	proof := fixtureVerifier("code")
	sequence, err := s.issue(proof)
	requireError(t, err, nil)

	type result struct {
		id  string
		err error
	}
	results := make(chan result, 2)
	start := make(chan struct{})
	var ready sync.WaitGroup
	for _, id := range []string{"one", "other"} {
		ready.Add(1)
		go func() {
			ready.Done()
			<-start
			results <- result{id, s.redeem(sequence, proof, id, fixtureInstallation(id))}
		}()
	}
	ready.Wait()
	close(start)
	first, second := <-results, <-results
	if first.err != nil {
		first, second = second, first
	}
	requireError(t, first.err, nil)
	requireError(t, second.err, errRejected)
	expected := fixtureInstallation(first.id)
	expected.Generation = sequence
	if s.state.Active != nil || len(s.state.Installations) != 1 || s.state.Installations[first.id] != expected {
		t.Fatal("the concurrent winner must be the sole stored installation")
	}
	assertStoredSnapshot(t, file.reopen(t), s.state)
}

func TestOldRevocationCannotRemoveReplacementEnrollment(t *testing.T) {
	file := newFixtureDB(t)
	s := openFixtureStore(t, boltBackend{file.db}, time.Now)
	const id = "same installation"
	code := fixtureVerifier("code")
	record := fixtureInstallation(id)

	first, err := s.issue(code)
	requireError(t, err, nil)
	requireError(t, s.redeem(first, code, id, record), nil)
	requireError(t, s.revoke(id, first), nil)

	second, err := s.issue(code)
	requireError(t, err, nil)
	requireError(t, s.redeem(second, code, id, record), nil)
	s = openFixtureStore(t, file.reopen(t), time.Now)

	requireError(t, s.revoke(id, 0), errRejected)
	requireError(t, s.revoke(id, first), errRejected)
	if current := s.state.Installations[id]; current.Generation != second || current.Verifier != record.Verifier {
		t.Fatal("the replacement enrollment was changed by an older revocation")
	}
	requireError(t, s.revoke(id, second), nil)
}

func TestLegacySnapshotAndDeviceAssociationPersistTogether(t *testing.T) {
	file := newFixtureDB(t)
	type legacyInstallation struct {
		DeviceName string
		AppName    string
		Verifier   verifier
	}
	legacy := struct {
		Sequence      uint64
		Installations map[string]legacyInstallation
	}{
		Sequence: 4,
		Installations: map[string]legacyInstallation{
			"legacy": {"Shared computer", "Legacy app", fixtureVerifier("legacy")},
		},
	}
	var encoded bytes.Buffer
	requireError(t, gob.NewEncoder(&encoded).Encode(legacy), nil)
	requireError(t, file.db.Update(func(tx *bolt.Tx) error {
		return tx.Bucket([]byte(snapshotBucket)).Put([]byte(snapshotKey), encoded.Bytes())
	}), nil)
	s := openFixtureStore(t, boltBackend{file.db}, time.Now)
	device := routingDeviceID{Value: [16]byte{42}, Present: true}
	for _, id := range []string{"frontend", "integration"} {
		code := fixtureVerifier(id + " code")
		sequence, err := s.issue(code)
		requireError(t, err, nil)
		record := fixtureInstallation(id)
		record.RoutingDevice = device
		requireError(t, s.redeem(sequence, code, id, record), nil)
	}
	s = openFixtureStore(t, file.reopen(t), time.Now)
	if old := s.state.Installations["legacy"]; old.Generation != 0 || old.RoutingDevice.Present {
		t.Fatal("loading or updating a legacy snapshot assigned an identity to its existing enrollment")
	}
	frontend, integration := s.state.Installations["frontend"], s.state.Installations["integration"]
	if frontend.RoutingDevice != device || integration.RoutingDevice != device ||
		frontend.Generation == integration.Generation || frontend.Verifier == integration.Verifier {
		t.Fatal("shared routing identity did not preserve distinct enrollments")
	}
	requireError(t, s.revoke("frontend", frontend.Generation), nil)
	if s.state.Installations["integration"] != integration {
		t.Fatal("revoking one installation changed another on the same device")
	}
}

func TestStaleChallengeAndCommitDeadline(t *testing.T) {
	file := newFixtureDB(t)
	backend := boltBackend{file.db}
	now := time.Now()
	advanceOnCheck := false
	clockCalls := 0
	s := openFixtureStore(t, backend, func() time.Time {
		if advanceOnCheck {
			clockCalls++
			if clockCalls == 2 {
				return now.Add(codeLifetime)
			}
		}
		return now
	})
	proof := fixtureVerifier("same proof")
	old, err := s.issue(proof)
	requireError(t, err, nil)
	current, err := s.issue(proof)
	requireError(t, err, nil)
	requireError(t, s.redeem(old, proof, "one", fixtureInstallation("one")), errRejected)
	requireError(t, s.redeem(current, fixtureVerifier("wrong proof"), "one", fixtureInstallation("one")), errRejected)

	before := s.state
	advanceOnCheck = true
	requireError(t, s.redeem(current, proof, "one", fixtureInstallation("one")), errRejected)
	assertStoredSnapshot(t, file.reopen(t), before)
}

func TestUncertainCommitReopen(t *testing.T) {
	for _, outcome := range []struct {
		name    string
		applied bool
	}{{"previous snapshot", false}, {"candidate snapshot", true}} {
		t.Run(outcome.name, func(t *testing.T) {
			file := newFixtureDB(t)
			backend := boltBackend{file.db}
			now := time.Now()
			s := openFixtureStore(t, backend, func() time.Time { return now })
			existingProof := fixtureVerifier("existing")
			existing, err := s.issue(existingProof)
			requireError(t, err, nil)
			requireError(t, s.redeem(existing, existingProof, "existing", fixtureInstallation("existing")), nil)
			proof := fixtureVerifier("code")
			sequence, err := s.issue(proof)
			requireError(t, err, nil)
			before := s.state
			s.backend = ambiguousBackend{backend, outcome.applied}
			requireError(t, s.redeem(sequence, proof, "one", fixtureInstallation("one")), errCommitUnknown)
			candidate := *s.pending
			requireError(t, s.redeem(sequence, proof, "other", fixtureInstallation("other")), errCommitUnknown)
			requireError(t, s.revoke("existing", existing), errCommitUnknown)
			_, err = s.issue(fixtureVerifier("blocked replacement"))
			requireError(t, err, errCommitUnknown)

			backend = file.reopen(t)
			want := before
			if outcome.applied {
				want = candidate
			}
			requireError(t, s.reopen(backend), nil)
			assertStoredSnapshot(t, backend, want)
			if !s.state.equal(want) {
				t.Fatal("reopen did not publish the checked authoritative snapshot")
			}
			if outcome.applied {
				requireError(t, s.redeem(sequence, proof, "other", fixtureInstallation("other")), errRejected)
			} else {
				requireError(t, s.redeem(sequence, proof, "other", fixtureInstallation("other")), nil)
			}
			assertStoredSnapshot(t, file.reopen(t), s.state)
		})
	}
}

func TestUnexpectedOrCorruptReopenKeepsFence(t *testing.T) {
	file := newFixtureDB(t)
	backend := boltBackend{file.db}
	s := openFixtureStore(t, backend, time.Now)
	proof := fixtureVerifier("code")
	sequence, err := s.issue(proof)
	requireError(t, err, nil)
	s.backend = ambiguousBackend{snapshotBackend: backend}
	requireError(t, s.redeem(sequence, proof, "one", fixtureInstallation("one")), errCommitUnknown)

	unexpected := s.state
	unexpected.Sequence++
	requireError(t, file.db.Update(func(tx *bolt.Tx) error {
		return putSnapshot(tx.Bucket([]byte(snapshotBucket)), unexpected)
	}), nil)
	backend = file.reopen(t)
	requireError(t, s.reopen(backend), errUnexpectedSnapshot)
	requireError(t, s.redeem(sequence, proof, "other", fixtureInstallation("other")), errCommitUnknown)

	for _, fault := range []struct {
		name   string
		damage func(*bolt.Tx) error
	}{
		{"corrupt record", func(tx *bolt.Tx) error {
			return tx.Bucket([]byte(snapshotBucket)).Put([]byte(snapshotKey), []byte("not a snapshot"))
		}},
		{"missing bucket", func(tx *bolt.Tx) error {
			return tx.DeleteBucket([]byte(snapshotBucket))
		}},
	} {
		t.Run(fault.name, func(t *testing.T) {
			requireError(t, file.db.Update(fault.damage), nil)
			backend := file.reopen(t)
			requireError(t, s.reopen(backend), errInvalidSnapshot)
			_, err := openStore(backend, time.Now)
			requireError(t, err, errInvalidSnapshot)
			_, err = s.issue(fixtureVerifier("new code"))
			requireError(t, err, errCommitUnknown)
		})
	}
}

// Losing the replacement response does not make the previous code valid
// again when the replacement reached the database.
func TestUncertainReplacementPreservesNewCode(t *testing.T) {
	file := newFixtureDB(t)
	backend := boltBackend{file.db}
	now := time.Now()
	s := openFixtureStore(t, backend, func() time.Time { return now })
	oldProof := fixtureVerifier("old")
	old, err := s.issue(oldProof)
	requireError(t, err, nil)
	s.backend = ambiguousBackend{backend, true}
	newProof := fixtureVerifier("replacement")
	_, err = s.issue(newProof)
	requireError(t, err, errCommitUnknown)
	requireError(t, s.redeem(old, oldProof, "one", fixtureInstallation("one")), errCommitUnknown)

	requireError(t, s.reopen(file.reopen(t)), nil)
	requireError(t, s.redeem(old, oldProof, "one", fixtureInstallation("one")), errRejected)
	if s.state.Sequence <= old || s.state.Active == nil || s.state.Active.Verifier != newProof {
		t.Fatal("replacement was not recovered")
	}
	requireError(t, s.redeem(s.state.Sequence, newProof, "one", fixtureInstallation("one")), nil)
	assertStoredSnapshot(t, file.reopen(t), s.state)
}

func TestUnexpectedDiskStateCannotBeOverwritten(t *testing.T) {
	file := newFixtureDB(t)
	backend := boltBackend{file.db}
	s := openFixtureStore(t, backend, time.Now)
	other := openFixtureStore(t, backend, time.Now)
	_, err := other.issue(fixtureVerifier("unexpected writer"))
	requireError(t, err, nil)
	_, err = s.issue(fixtureVerifier("stale owner"))
	requireError(t, err, errCommitUnknown)
	backend = file.reopen(t)
	assertStoredSnapshot(t, backend, other.state)
	requireError(t, s.reopen(backend), errUnexpectedSnapshot)
}

func TestImpossibleSnapshotCannotBeOpened(t *testing.T) {
	file := newFixtureDB(t)
	s := openFixtureStore(t, boltBackend{file.db}, time.Now)
	_, err := s.issue(fixtureVerifier("only issuance"))
	requireError(t, err, nil)
	impossible := s.state
	impossible.Installations = map[string]installation{"one": fixtureInstallation("one")}
	requireError(t, file.db.Update(func(tx *bolt.Tx) error {
		return putSnapshot(tx.Bucket([]byte(snapshotBucket)), impossible)
	}), nil)
	_, err = openStore(file.reopen(t), time.Now)
	requireError(t, err, errInvalidSnapshot)
}
