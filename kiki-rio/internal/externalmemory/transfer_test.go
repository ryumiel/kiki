package externalmemory

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/externalmemory/testfixture"
	bolt "go.etcd.io/bbolt"
)

const forwardID = "11223344556677889900aabbccddeeff"
const reverseID = "aabbccddeeff11223344556677889900"
const specialMarkdown = "# Reply preferences <>&\r\n\r\nReply detail: brief\r\n\r\nUnicode separators: \u2028\u2029\r\n"

func encodeReservation(t *testing.T, scope, id string) []byte {
	t.Helper()
	value, err := json.Marshal(reservation{Format: reservationFormat, Scope: scope, ID: id, Digest: fingerprint([]string{scope, id})})
	if err != nil {
		t.Fatal(err)
	}
	return value
}

func TestMemoryTransferCustody(t *testing.T) {
	fixture := testfixture.New(t)
	config := Config{Repository: fixture.Origin, Branch: "main", Path: testfixture.Path, StateFile: filepath.Join(t.TempDir(), "legacy.db")}
	runtime, err := New(config)
	if err != nil {
		t.Fatal(err)
	}
	stop, err := runtime.Start(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	var output bytes.Buffer
	scope := fingerprint([]string{config.Repository, config.Branch, config.Path})
	forward := encodeReservation(t, scope, forwardID)
	err = config.Release(bytes.NewReader(forward), &output)
	stop()
	if err == nil || output.Len() != 0 {
		t.Fatalf("released a live writer: %v", err)
	}
	for _, invalid := range [][]byte{
		encodeReservation(t, strings.Repeat("0", 64), forwardID),
		bytes.Replace(forward, []byte(forwardID), []byte(reverseID), 1),
	} {
		if err := config.Release(bytes.NewReader(invalid), &output); err == nil || output.Len() != 0 {
			t.Fatalf("invalid reservation froze or exported the queue: %v", err)
		}
		if _, err := config.Status(""); err != nil {
			t.Fatalf("invalid reservation changed custody: %v", err)
		}
	}
	if err := config.Release(bytes.NewReader(forward), &output); err != nil {
		t.Fatal(err)
	}
	var repeat bytes.Buffer
	if err := config.Release(bytes.NewReader(forward), &repeat); err != nil || !bytes.Equal(repeat.Bytes(), output.Bytes()) {
		t.Fatalf("release retry differs: %v", err)
	}
	if _, err := New(config); err == nil {
		t.Fatal("frozen worker restarted")
	}
	if err := config.Release(bytes.NewReader(encodeReservation(t, scope, reverseID)), &repeat); err == nil {
		t.Fatal("started another transfer from the frozen source")
	}
}

func TestMemoryReceiptGoGolden(t *testing.T) {
	fields := []string{
		strings.Repeat("a", 40), testfixture.Path, "turn-17",
		"https://github.com/example/synthetic/issues/1", specialMarkdown,
	}
	const golden = "0ac39293fa81321785cee3c2fe6b27f9ec5b4129e04884ab3dfff84795ca39f0"
	if actual := fingerprint(fields); actual != golden {
		t.Fatalf("Go candidate fingerprint = %s", actual)
	}
}

// Run with a built kiki-cli to exercise both codecs and the same isolated Git authority.
func TestLegacyMemoryNativeMigration(t *testing.T) {
	cli := os.Getenv("KIKI_NATIVE_MEMORY_CLI")
	if cli == "" {
		t.Skip("set KIKI_NATIVE_MEMORY_CLI to the built native CLI")
	}
	fixture := testfixture.New(t)
	base := fixture.Edit(specialMarkdown)
	legacy := Config{
		Repository: fixture.Origin, Branch: "main", Path: testfixture.Path,
		StateFile: filepath.Join(t.TempDir(), "legacy.db"),
		Publisher: &Publisher{Name: testfixture.WorkerName, Email: testfixture.WorkerEmail},
	}
	snapshot := Snapshot{Path: legacy.Path, Revision: base, Detail: Brief, AcceptedAt: time.Now().UTC()}
	if err := legacy.saveSnapshot("available", &snapshot); err != nil {
		t.Fatal(err)
	}
	if err := legacy.saveObservations([]Observation{{Snapshot: snapshot, ObservedAt: time.Now().UTC()}}); err != nil {
		t.Fatal(err)
	}
	proposal := Candidate{
		ID: "lost-ack", Base: base, Source: "turn-1",
		Issue: "https://github.com/example/synthetic/issues/1", Detail: Detailed,
	}
	if err := legacy.Submit(proposal); err != nil {
		t.Fatal(err)
	}
	repo, cleanup, err := openGit(t.Context(), legacy)
	if err != nil {
		t.Fatal(err)
	}
	defer cleanup()
	if _, err := repo.fetch(t.Context(), ""); err != nil {
		t.Fatal(err)
	}
	runtime, err := New(legacy)
	if err != nil {
		t.Fatal(err)
	}
	var publishedRevision string
	if err := runtime.cycle(t.Context(), repo, func(ctx context.Context, base, revision string) error {
		if err := repo.push(ctx, base, revision); err != nil {
			t.Fatal(err)
		}
		publishedRevision = revision
		return errors.New("simulate loss of acknowledgement after Git accepted the update")
	}); err != nil {
		t.Fatal(err)
	}
	legacyHead, err := legacy.Status(proposal.ID)
	if err != nil || legacyHead.Candidate.UnconfirmedRevision != publishedRevision || legacyHead.Candidate.Attempts != 1 {
		t.Fatalf("legacy state did not persist uncertainty: %+v, %v", legacyHead, err)
	}

	target := t.TempDir()
	native := legacy
	native.StateFile = filepath.Join(target, "native.json")
	file := func(name string, content []byte) string {
		t.Helper()
		path := filepath.Join(target, name)
		if err := os.WriteFile(path, content, 0600); err != nil {
			t.Fatal(err)
		}
		return path
	}
	configJSON, err := json.Marshal(native)
	if err != nil {
		t.Fatal(err)
	}
	configFile := file("config.json", configJSON)
	invoke := func(config string, success bool, args ...string) []byte {
		t.Helper()
		command := exec.CommandContext(t.Context(), cli, append([]string{"--port", "1", "memory", "--config", config}, args...)...)
		output, err := command.CombinedOutput()
		if (err == nil) != success {
			t.Fatalf("native memory %v: %s (%v)", args, output, err)
		}
		return output
	}

	call := func(success bool, args ...string) []byte {
		t.Helper()
		return invoke(configFile, success, args...)
	}
	reserved := call(true, "prepare-import")
	var selected reservation
	if err := json.Unmarshal(reserved, &selected); err != nil {
		t.Fatal(err)
	}
	if repeat := call(true, "prepare-import"); !bytes.Equal(repeat, reserved) {
		t.Fatalf("reservation retry returned different bytes: %s", repeat)
	}
	var bundle bytes.Buffer
	if err := legacy.Release(bytes.NewReader(reserved), &bundle); err != nil {
		t.Fatal(err)
	}

	var bad transfer
	if err := json.Unmarshal(bundle.Bytes(), &bad); err != nil {
		t.Fatal(err)
	}
	bad.Digest = strings.Repeat("0", 64)
	badJSON, err := json.Marshal(bad)
	if err != nil {
		t.Fatal(err)
	}
	call(false, "import", file("bad.json", badJSON))
	if _, err := os.Stat(native.StateFile); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("invalid bundle wrote destination state: %v", err)
	}
	var conflicting transferData
	if err := json.Unmarshal([]byte(bad.Payload), &conflicting); err != nil {
		t.Fatal(err)
	}
	invalidProvenance := conflicting.Records[proposal.ID]
	invalidProvenance.Base = strings.Repeat("a", 40)
	invalidProvenance.ObservedTurn.Revision = invalidProvenance.Base
	conflicting.Records[proposal.ID] = invalidProvenance
	conflictingPayload, err := json.Marshal(conflicting)
	if err != nil {
		t.Fatal(err)
	}
	bad.Payload = string(conflictingPayload)
	bad.Digest = hashPayload(bad.Payload)
	badJSON, err = json.Marshal(bad)
	if err != nil {
		t.Fatal(err)
	}
	call(false, "import", file("conflicting.json", badJSON))
	call(false, "init")
	forward := file("forward.json", bundle.Bytes())
	second := native
	second.StateFile = filepath.Join(target, "other-native.json")
	otherJSON, err := json.Marshal(second)
	if err != nil {
		t.Fatal(err)
	}
	other := file("config-other.json", otherJSON)
	invoke(other, true, "prepare-import")
	invoke(other, false, "import", forward)
	call(true, "import", forward)
	call(true, "import", forward)
	if !bytes.Contains(call(true, "status", proposal.ID), []byte(publishedRevision)) {
		t.Fatal("native import lost unconfirmed revision")
	}
	if !bytes.Contains(call(true, "observations"), []byte("turn-1")) {
		t.Fatal("native import lost source observation")
	}
	call(false, "submit", "--id", proposal.ID, "--base", base, "--source", "turn-1", "--issue", proposal.Issue, "--detail", "brief")
	if got := call(true, "reconcile-once"); !bytes.Contains(got, []byte(`"state":"published"`)) ||
		!bytes.Contains(got, []byte(publishedRevision)) || fixture.Head() != publishedRevision {
		t.Fatalf("legacy receipt was not recovered exactly: %s", got)
	}
	if err := legacy.update(func(*bolt.Tx) error { return nil }); err == nil {
		t.Fatal("legacy state became active during native custody")
	}
	call(true, "import", forward)
	if !bytes.Contains(call(true, "status", proposal.ID), []byte(`"state":"published"`)) {
		t.Fatal("idempotent import reset settled state")
	}

	typedAdmission := admission{
		Conversation: "synthetic-conversation", Incarnation: "native-owner", Revision: "definition-revision",
		Token: "source-token", Turn: "1", InputID: 42,
	}
	nativeTurn := Observation{
		ID:         typedAdmission.observationID(),
		Snapshot:   Snapshot{Path: legacy.Path, Revision: publishedRevision, Detail: Detailed, AcceptedAt: time.Now().UTC()},
		ObservedAt: time.Now().UTC(), Admission: &typedAdmission,
	}
	capture, err := json.Marshal(map[string]any{
		"scope":    fingerprint([]string{legacy.Repository, legacy.Branch, legacy.Path}),
		"snapshot": nativeTurn.Snapshot, "observations": []Observation{nativeTurn},
	})
	if err != nil {
		t.Fatal(err)
	}
	file("native.json.capture", capture)
	call(true, "submit", "--id", "native-turn", "--base", publishedRevision, "--source", nativeTurn.ID, "--issue", proposal.Issue, "--detail", "brief")
	if got := call(true, "reconcile-once"); !bytes.Contains(got, []byte(`"state":"published"`)) {
		t.Fatalf("native candidate was not published: %s", got)
	}
	nativeRevision := fixture.Head()
	fixture.Git(fixture.Human, "pull", "--ff-only", fixture.Origin, "main")
	fixture.Write("notes.md", "Human change outside the typed preference.\n")
	latestRevision := fixture.Commit()
	latest := Snapshot{Path: legacy.Path, Revision: latestRevision, Detail: Brief, AcceptedAt: time.Now().UTC()}
	capture, err = json.Marshal(map[string]any{
		"scope":    fingerprint([]string{legacy.Repository, legacy.Branch, legacy.Path}),
		"snapshot": latest, "observations": []Observation{nativeTurn},
	})
	if err != nil {
		t.Fatal(err)
	}
	file("native.json.capture", capture)

	const reverseFile = "reverse.json"
	reverse := filepath.Join(target, reverseFile)
	call(false, "release", reverse, "--transfer-id", selected.ID)
	call(false, "release", target, "--transfer-id", reverseID)
	call(false, "reconcile-once")
	call(true, "release", reverse, "--transfer-id", reverseID)
	call(true, "release", reverse, "--transfer-id", reverseID)
	invoke(other, false, "import", reverse)
	call(false, "reconcile-once")
	payload, err := os.ReadFile(reverse)
	if err != nil {
		t.Fatal(err)
	}
	if err := legacy.Restore(bytes.NewReader(payload)); err != nil {
		t.Fatal(err)
	}
	if err := legacy.Restore(bytes.NewReader(payload)); err != nil {
		t.Fatal(err)
	}
	restored, err := legacy.Status(proposal.ID)
	if err != nil || restored.Candidate.State != published || restored.Candidate.Revision != publishedRevision ||
		restored.Candidate.ObservedTurn.ID != "turn-1" || restored.Pending != 0 ||
		restored.Snapshot == nil || restored.Snapshot.Revision != latestRevision {
		t.Fatalf("rollback lost settled candidate: %+v (%v)", restored, err)
	}
	nativeRestored, err := legacy.Status("native-turn")
	if err != nil || nativeRestored.Candidate.Revision != nativeRevision || !sameObservation(nativeRestored.Candidate.ObservedTurn, nativeTurn) {
		t.Fatalf("rollback lost native admission or receipt: %+v (%v)", nativeRestored, err)
	}
	call(false, "reconcile-once")
	var replay bytes.Buffer
	if err := legacy.Release(bytes.NewReader(reserved), &replay); err == nil || replay.Len() != 0 {
		t.Fatalf("a consumed forward reservation released Go again: %v", err)
	}
	if _, err := legacy.Status(proposal.ID); err != nil {
		t.Fatalf("replaying a consumed reservation changed Go custody: %v", err)
	}
	subsequent := invoke(other, true, "prepare-import")
	var nextBundle bytes.Buffer
	if err := legacy.Release(bytes.NewReader(subsequent), &nextBundle); err != nil {
		t.Fatalf("new reservation could not transfer Go state: %v", err)
	}
	if err := legacy.Restore(bytes.NewReader(payload)); err == nil {
		t.Fatal("an older reverse receipt was accepted during a newer release")
	}
	t.Logf("Go to native to Go preserved the lost-ack receipt at %s", publishedRevision)
}
