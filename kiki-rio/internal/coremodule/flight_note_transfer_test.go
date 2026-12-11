package coremodule

import (
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"testing"

	bolt "go.etcd.io/bbolt"
)

func TestFlightNoteTransferFencesSourceAndRecovers(t *testing.T) {
	store := FlightNoteStore{Dir: t.TempDir()}
	note := NoteRecord{ID: "note-A", SortieID: "sortie-A", MissionID: "synthetic", Kind: "note", Text: "α <&>\r\n"}
	when := 7.125
	note.AtMissionSeconds = &when
	if err := store.Save(note); err != nil {
		t.Fatal(err)
	}
	original, err := os.ReadFile(filepath.Join(store.Dir, "flight-notes.db"))
	if err != nil {
		t.Fatal(err)
	}
	target := "102030405060708090a0b0c0d0e0f001"
	export, err := store.RetireAndExport(target)
	if err != nil {
		t.Fatal(err)
	}
	if err = store.Save(NoteRecord{ID: "blocked", SortieID: note.SortieID}); err == nil {
		t.Fatal("retired source wrote a record")
	}
	repeated, err := store.RetireAndExport(target)
	if err != nil || string(export) != string(repeated) {
		t.Fatalf("interrupted export recovery changed its transfer: %v", err)
	}
	if _, err = store.RetireAndExport("102030405060708090a0b0c0d0e0f002"); err == nil {
		t.Fatal("retired source changed its destination")
	}
	preserved := FlightNoteStore{Dir: t.TempDir()}
	if err = os.WriteFile(filepath.Join(preserved.Dir, "flight-notes.db"), original, 0600); err != nil {
		t.Fatal(err)
	}
	if records, err := preserved.Query(note.SortieID); err != nil || len(records) != 1 || records[0].Text != note.Text {
		t.Fatalf("original record not preserved: %+v %v", records, err)
	}
	forward, _, err := decodeFlightNoteTransfer(export)
	if err != nil || forward.Epoch != 1 || forward.Target != target {
		t.Fatalf("unexpected forward transfer: %+v %v", forward, err)
	}
	rollback := noteTransfer{Source: forward.Target, Target: forward.Source, Epoch: 2, Sorties: forward.Sorties}
	rollback.Sorties[0].Notes[0].Text = "conflict"
	if _, err = store.ImportRollback(encodeTransferFixture(t, rollback)); err == nil {
		t.Fatal("conflicting rollback overwrote a retained record")
	}
	if err = store.Save(note); err == nil {
		t.Fatal("failed import activated the source")
	}
	rollback.Sorties[0].Notes[0] = note
	added := NoteRecord{ID: "note-B", SortieID: "sortie-B", MissionID: "synthetic", Kind: "bookmark"}
	rollback.Sorties = append(rollback.Sorties, retainedSortie{ID: added.SortieID, Notes: []NoteRecord{added}})
	raw := encodeTransferFixture(t, rollback)
	if _, err = store.ImportRollback(raw[:len(raw)-4]); err == nil {
		t.Fatal("truncated transfer was accepted")
	}
	receipt, err := store.ImportRollback(raw)
	if err != nil {
		t.Fatal(err)
	}
	if report, err := store.Inspect(); err != nil || report["writer_active"] != false || report["record_count"] != 2 {
		t.Fatalf("staged rollback report: %+v %v", report, err)
	}
	if err = store.Save(added); err == nil {
		t.Fatal("staged rollback enabled writes before activation")
	}
	if _, err = store.ImportRollback(raw); err != nil {
		t.Fatalf("rollback retry was not idempotent: %v", err)
	}
	if records, err := store.Previous(added.SortieID); err != nil || len(records) != 1 || records[0].ID != note.ID {
		t.Fatalf("rollback lost previous sortie order: %+v %v", records, err)
	}
	if err = store.ActivateRollback("wrong"); err == nil {
		t.Fatal("accepted mismatched activation receipt")
	}
	if err = store.ActivateRollback(receipt.Imported); err != nil {
		t.Fatal(err)
	}
	if err = store.Save(added); err != nil {
		t.Fatalf("rollback did not reactivate the writer: %v", err)
	}
	fresh := NoteRecord{ID: "after-rollback", SortieID: "sortie-C", MissionID: "synthetic", Kind: "note"}
	if err = store.Save(fresh); err != nil {
		t.Fatalf("rollback writer cannot create a new sortie: %v", err)
	}
	forwardAgain, err := store.RetireAndExport("102030405060708090a0b0c0d0e0f002")
	if err != nil {
		t.Fatal(err)
	}
	if next, _, err := decodeFlightNoteTransfer(forwardAgain); err != nil || next.Epoch != 3 || len(next.Sorties) != 3 || next.Sorties[2].ID != fresh.SortieID {
		t.Fatalf("second rollout was unusable: %+v %v", next, err)
	}
	if _, err = store.ImportRollback(raw); err == nil {
		t.Fatal("replayed rollback overrode a later retirement")
	}
}

func TestLegacyCodecReadsFlightNoteTransferFixture(t *testing.T) {
	raw, err := os.ReadFile("../../../contracts/fixtures/flight-note-transfer-v1.json")
	if err != nil {
		t.Fatal(err)
	}
	data, digest, err := decodeFlightNoteTransfer(raw)
	if err != nil || len(digest) != 64 || len(data.Sorties) != 2 {
		t.Fatalf("portable fixture rejected: %+v %q %v", data, digest, err)
	}
}

func TestFlightNoteExportRemainsActiveAfterStorageFailure(t *testing.T) {
	store := FlightNoteStore{Dir: t.TempDir()}
	note := NoteRecord{ID: "note", SortieID: "sortie", Kind: "note"}
	if err := store.Save(note); err != nil {
		t.Fatal(err)
	}
	db, err := store.open(true)
	if err != nil {
		t.Fatal(err)
	}
	err = db.Update(func(tx *bolt.Tx) error {
		return tx.Bucket([]byte("sorties")).Put([]byte("bad key"), []byte("sortie"))
	})
	if closeErr := db.Close(); err != nil || closeErr != nil {
		t.Fatalf("prepare index failure: %v %v", err, closeErr)
	}
	if _, err = store.RetireAndExport("102030405060708090a0b0c0d0e0f001"); err == nil {
		t.Fatal("malformed data was exported")
	}
	if err = store.Save(note); err != nil {
		t.Fatalf("failed export retired the writer: %v", err)
	}
}

func encodeTransferFixture(t *testing.T, data noteTransfer) []byte {
	t.Helper()
	payload, err := json.Marshal(data)
	if err != nil {
		t.Fatal(err)
	}
	export, err := json.Marshal(noteTransferEnvelope{Version: 1, Digest: fmt.Sprintf("%x", sha256.Sum256(payload)), Payload: string(payload)})
	if err != nil {
		t.Fatal(err)
	}
	return export
}
