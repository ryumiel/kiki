package pairing

import (
	"context"
	"net"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/general"
	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
	bolt "go.etcd.io/bbolt"
)

func TestGeneralPersistenceAndEnrollment(t *testing.T) {
	host, a, b := managementFixture(t)
	if err := initializeGeneral(host.db); err != nil {
		t.Fatal(err)
	}
	attach := func(req request) *installationConn {
		c, _ := managementPeer(t, host)
		c.shared = true
		if host.admit(req, c) != "ok" || !c.ClaimPairingAttachment() {
			t.Fatal("attachment failed")
		}
		return c
	}
	left, right := attach(a), attach(b)
	first, result := left.GeneralSettings(nil)
	if result != "ok" || !first.Valid() || first.Settings != (general.Settings{Detail: "brief"}) {
		t.Fatal(first, result)
	}
	next := first
	next.Settings = general.Settings{Profile: strings.Repeat("가", 682) + "ok", Persona: "one", Detail: "detailed"}
	saved, result := right.GeneralSettings(&next)
	if result != "ok" || saved.Revision == first.Revision || saved.Settings != next.Settings {
		t.Fatal(saved, result)
	}
	if _, result = left.GeneralSettings(&next); result != "conflict" {
		t.Fatal(result)
	}
	invalid := saved
	invalid.Settings.Profile += "!"
	if _, result = left.GeneralSettings(&invalid); result != "invalid" {
		t.Fatal(result)
	}
	if err := recoverGeneral(host.db, func() error { return ErrUnavailable }); err != ErrUnavailable {
		t.Fatal("failed sync must suspend recovery", err)
	}
	host.generalWriteUnknown = true
	if current, result := left.GeneralSettings(nil); current != saved || result != "ok" || host.generalWriteUnknown {
		t.Fatal(current, result)
	}
	if err := initializeGeneral(host.db); err != nil {
		t.Fatal(err)
	}
	if current, result := right.GeneralSettings(nil); current != saved || result != "ok" {
		t.Fatal(current, result)
	}
	left.revoked.Store(true)
	if _, result = left.GeneralSettings(&saved); result != "forbidden" {
		t.Fatal(result)
	}
	if _, result = left.GeneralSettings(nil); result != "forbidden" {
		t.Fatal(result)
	}
	other, _, _ := managementFixture(t)
	if err := initializeGeneral(other.db); err != nil {
		t.Fatal(err)
	}
	if err := other.db.View(func(tx *bolt.Tx) error {
		value, err := readGeneral(tx.Bucket([]byte(snapshotBucket)))
		if value.Settings != first.Settings || value.Revision == first.Revision {
			t.Fatal(value)
		}
		return err
	}); err != nil {
		t.Fatal(err)
	}
	if err := host.db.Update(func(tx *bolt.Tx) error { return tx.Bucket([]byte(snapshotBucket)).Put(generalKey, []byte("{}")) }); err != nil {
		t.Fatal(err)
	}
	if initializeGeneral(host.db) == nil {
		t.Fatal("reset corrupt record")
	}
	if _, result = right.GeneralSettings(&saved); result != "unavailable" {
		t.Fatal(result)
	}
	host.generalWriteUnknown = true
	if host.available() || !host.generalWriteUnknown {
		t.Fatal("uncertain recovery accepted corrupt General record")
	}
}

// Neither editor claims voice or publishes a definition.
func TestProtectedGeneralEditors(t *testing.T) {
	host, a, b := managementFixture(t)
	if err := initializeGeneral(host.db); err != nil {
		t.Fatal(err)
	}
	cert, pin, err := hostCertificate(make([]byte, 32))
	if err != nil {
		t.Fatal(err)
	}
	host.tls, host.pin = hostTLSConfig(cert), pin
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	listeners, stop := serveConversationFixture(t, ctx, host, voice.Lifecycle{Admit: func(_ net.Conn, reply func() error) (func(), error) { return nil, reply() }})
	defer stop()
	connect := func(req request) protectedConversationPeer {
		t.Helper()
		p, _, err := connectConversationFixture(t, ctx, listeners.local, pin, req, deviceConversationProtocol)
		if err != nil {
			t.Fatal(err)
		}
		p.conn.SetDeadline(time.Now().Add(4 * time.Second))
		p.send(map[string]any{"type": "hello", "request_id": 1, "version": 3, "optional_features": []string{"general-settings/1"}})
		hello := p.read("hello_reply")
		if !slices.Contains(hello["optional_features"].([]any), any("general-settings/1")) {
			t.Fatal(hello)
		}
		p.read("status")
		p.read("conversation_snapshot")
		p.read("conversation_ready")
		return p
	}
	read := func(p protectedConversationPeer, id int) map[string]any {
		t.Helper()
		p.send(map[string]any{"type": "general_settings_get", "request_id": id})
		m := p.read("general_settings_reply")
		if m["result"] != "ok" || len(m) != 5 {
			t.Fatal(m)
		}
		return m
	}
	left, right := connect(a), connect(b)
	before := read(left, 2)
	if before["settings"].(map[string]any)["response_detail"] != "brief" {
		t.Fatal(before)
	}
	settings := map[string]any{"user_profile": "Min", "ai_persona": "Warm", "response_detail": "detailed"}
	put := map[string]any{"type": "general_settings_put", "request_id": 2, "settings": settings, "expected_revision": before["revision"]}
	right.send(put)
	after := right.read("general_settings_reply")
	if after["result"] != "ok" || after["revision"] == before["revision"] {
		t.Fatal(after)
	}
	// Discard the next update reply and reconcile by reading the same host.
	settings["ai_persona"] = "Updated"
	put["request_id"] = 3
	put["expected_revision"] = after["revision"]
	right.send(put)
	// A heartbeat follows the update on the same stream. Discard its predecessor.
	right.send(map[string]any{"type": "heartbeat"})
	if _, err := right.reader.ReadBytes('\n'); err != nil {
		t.Fatal(err)
	}
	right.read("heartbeat")
	right.conn.Close()
	rejoined := connect(b)
	m := read(rejoined, 2)
	if m["revision"] == after["revision"] || m["settings"].(map[string]any)["ai_persona"] != "Updated" {
		t.Fatal(m)
	}
	put["request_id"] = 3
	left.send(put)
	if stale := left.read("general_settings_reply"); stale["result"] != "conflict" || len(stale) != 3 {
		t.Fatal(stale)
	}
	after = m
	settings["extra"] = true
	put["request_id"] = 4
	put["expected_revision"] = after["revision"]
	left.send(put)
	if invalid := left.read("general_settings_reply"); invalid["result"] != "invalid" {
		t.Fatal(invalid)
	}
	if current := read(left, 5); current["revision"] != after["revision"] {
		t.Fatal(current)
	}
}
