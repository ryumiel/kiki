//go:build windows || (darwin && cgo && !rio_pairing_verification)

package main

import (
	"bufio"
	"bytes"
	"context"
	"crypto/rand"
	"crypto/tls"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/lifecycle"
	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
)

const testPairingRole = "KIKI_TEST_PAIRING_ROLE"

// The same test executable runs the actual CLI entry point and the normal
// protected client. Only the process selector and test profile names are argv.
func TestPairingSubprocess(t *testing.T) {
	mode := os.Getenv(testPairingRole)
	if mode == "" {
		return
	}
	args := os.Args[3:]
	if mode == "rio" {
		os.Args = append([]string{os.Args[0]}, args...)
		main()
		os.Exit(0)
	}
	if len(args) != 1 || !pairing.ValidProfile(args[0]) {
		os.Exit(20)
	}
	profile, err := pairing.OpenProfile(args[0])
	if err != nil {
		os.Exit(21)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	switch mode {
	case "enroll":
		var invitation lifecycle.Invitation
		err = json.NewDecoder(io.LimitReader(os.Stdin, 1024)).Decode(&invitation)
		if err == nil {
			err = profile.Enroll(ctx, invitation.Address, invitation.Code, "Fixture device", "Fixture client")
		}
		if errors.Is(err, pairing.ErrInvalidCode) {
			os.Exit(22)
		}
		if err != nil {
			os.Exit(23)
		}
	case "connect":
		conn, err := profile.Connect(ctx)
		if errors.Is(err, pairing.ErrIdentityChanged) {
			os.Exit(24)
		}
		if err != nil {
			os.Exit(25)
		}
		defer conn.Close()
		_ = conn.SetDeadline(time.Now().Add(5 * time.Second))
		_, err = io.WriteString(conn, "{\"type\":\"hello\",\"request_id\":1,\"version\":3}\n")
		if err != nil {
			os.Exit(26)
		}
		var message struct{ Type string }
		line, err := bufio.NewReaderSize(conn, 4096).ReadSlice('\n')
		if err != nil || json.Unmarshal(line, &message) != nil || message.Type != "hello_reply" {
			os.Exit(27)
		}
	default:
		os.Exit(28)
	}
	os.Exit(0)
}

func TestProtectedPairingThroughCLI(t *testing.T) {
	executable, err := os.Executable()
	if err != nil {
		t.Fatal("test executable unavailable")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Second)
	defer cancel()
	// Each successful race-instrumented child otherwise waits one second at exit.
	// Omit that delay for fixture children while retaining race detection.
	fixtureRaceOptions := strings.TrimSpace(os.Getenv("GORACE") + " atexit_sleep_ms=0")
	command := func(mode string, args ...string) *exec.Cmd {
		if product := os.Getenv("KIKI_TEST_RIO_PRODUCT"); mode == "rio" && product != "" {
			cmd := exec.CommandContext(ctx, product, args...)
			cmd.Stderr = io.Discard
			return cmd
		}
		cmd := exec.CommandContext(ctx, executable, append([]string{"-test.run=^TestPairingSubprocess$", "--"}, args...)...)
		cmd.Env = append(os.Environ(), testPairingRole+"="+mode, "GORACE="+fixtureRaceOptions)
		cmd.Stderr = io.Discard
		return cmd
	}
	if _, err := command("rio", "status").Output(); err == nil {
		t.Fatal("protected pairing acceptance requires an OS user without a managed Rio instance")
	}
	var nonce [7]byte
	if _, err := rand.Read(nonce[:]); err != nil {
		t.Fatal("test profile entropy unavailable")
	}
	prefix := "fixture-" + hex.EncodeToString(nonce[:])
	hostA, hostB, clientA, clientB, clientC := prefix+"-a", prefix+"-b", prefix+"-c", prefix+"-d", prefix+"-e"
	t.Cleanup(func() { removeFixtureProfiles(t, []string{hostA, hostB, clientA, clientB, clientC}) })

	var process *exec.Cmd
	start := func(name, address string) lifecycle.Status {
		t.Helper()
		process = command("rio", "-pairing-profile", name, "-listen", address)
		process.Stdout = io.Discard
		if err := process.Start(); err != nil {
			t.Fatal("start test Rio failed")
		}
		child := process
		t.Cleanup(func() {
			if child.ProcessState == nil {
				_ = child.Process.Kill()
				_ = child.Wait()
			}
		})
		deadline := time.Now().Add(10 * time.Second)
		for time.Now().Before(deadline) {
			body, err := command("rio", "status").Output()
			var status lifecycle.Status
			if err == nil && json.Unmarshal(body, &status) == nil && status.State == "ready" {
				if status.PairingProfile != name {
					t.Fatal("unexpected Rio instance")
				}
				return status
			}
			time.Sleep(25 * time.Millisecond)
		}
		t.Fatal("protected Rio never published readiness")
		return lifecycle.Status{}
	}
	stop := func(expected lifecycle.Status) {
		t.Helper()
		deadline := time.Now().Add(3 * time.Second)
		for time.Now().Before(deadline) {
			raw, err := command("rio", "status").Output()
			var status lifecycle.Status
			if err == nil && json.Unmarshal(raw, &status) == nil && status.Clients != nil && len(*status.Clients) == 0 {
				break
			}
			time.Sleep(25 * time.Millisecond)
		}
		if err := lifecycle.Stop(ctx, func(_ context.Context, actual lifecycle.Status) (bool, error) {
			if actual.Instance != expected.Instance || actual.PairingProfile != expected.PairingProfile {
				return false, errors.New("refusing to stop an unexpected Rio")
			}
			return true, nil
		}); err != nil {
			t.Fatalf("test Rio Stop failed: %v", err)
		}
		if err := process.Wait(); err != nil {
			t.Fatalf("test Rio process did not retire cleanly: %v", err)
		}
	}
	checkClient := func(mode, name string, input []byte, want int) {
		t.Helper()
		cmd := command(mode, name)
		cmd.Stdin = bytes.NewReader(input)
		err := cmd.Run()
		code := 0
		if err != nil {
			var result *exec.ExitError
			if !errors.As(err, &result) {
				t.Fatal("test client subprocess did not run")
			}
			code = result.ExitCode()
		}
		if code != want {
			t.Fatalf("test client %s yielded status %d, want %d (process: %v, harness context: %v)", mode, code, want, err, ctx.Err())
		}
	}
	list := func(want int) []pairing.Installation {
		t.Helper()
		body, err := command("rio", "pair-list").Output()
		var reply lifecycle.PairingList
		if err != nil || json.Unmarshal(body, &reply) != nil || reply.Result != "listed" ||
			reply.Installations == nil || len(*reply.Installations) != want {
			t.Fatalf("pair-list did not return %d installations", want)
		}
		return *reply.Installations
	}
	enrollFresh := func(client string) {
		t.Helper()
		invite, err := command("rio", "pair-code").Output()
		if err != nil {
			t.Fatal("issue-code CLI failed")
		}
		defer clear(invite)
		checkClient("enroll", client, invite, 0)
	}
	revoke := func(id string) {
		t.Helper()
		raw, err := command("rio", "pair-revoke", id).Output()
		var reply lifecycle.PairingRevocation
		if err != nil || json.Unmarshal(raw, &reply) != nil || reply.Result != "revoked" || reply.ID != id {
			t.Fatal("same-user pair-revoke did not confirm the selected installation")
		}
	}
	coreGrant := func(commandName, id, want string) {
		t.Helper()
		raw, err := command("rio", commandName, id).Output()
		var reply lifecycle.PairingRevocation
		if err != nil || json.Unmarshal(raw, &reply) != nil || reply.Result != want || reply.ID != id {
			t.Fatalf("%s did not confirm %s: %v", commandName, want, err)
		}
	}
	connectCore := func(profile pairing.Profile) (net.Conn, *json.Encoder, *json.Decoder) {
		t.Helper()
		conn, err := profile.ConnectSharedConversation(ctx)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = conn.Close() })
		if err := conn.SetDeadline(time.Now().Add(10 * time.Second)); err != nil {
			t.Fatal(err)
		}
		return conn, json.NewEncoder(conn), json.NewDecoder(conn)
	}
	send := func(w *json.Encoder, frame map[string]any) {
		t.Helper()
		if err := w.Encode(frame); err != nil {
			t.Fatal(err)
		}
	}
	readFrame := func(r *json.Decoder, kind string) map[string]any {
		t.Helper()
		for {
			var result map[string]any
			if err := r.Decode(&result); err != nil {
				t.Fatalf("did not receive %s: %v", kind, err)
			}
			if result["type"] == kind {
				return result
			}
		}
	}
	negotiateCore := func(w *json.Encoder, r *json.Decoder, want bool) {
		t.Helper()
		send(w, map[string]any{"type": "hello", "request_id": 1, "version": 3, "optional_features": []string{"activity-selection/1", "dcs-core-relay/2"}})
		features, _ := readFrame(r, "hello_reply")["optional_features"].([]any)
		if !slices.Contains(features, "activity-selection/1") || slices.Contains(features, "dcs-core-relay/2") != want {
			t.Fatalf("unexpected Core feature negotiation: %v", features)
		}
	}

	checkConfirmation := func(want bool, setting ...string) {
		t.Helper()
		args := append([]string{"command-confirmation-default"}, setting...)
		raw, err := command("rio", args...).Output()
		var got *bool
		if err != nil || json.Unmarshal(raw, &got) != nil || got == nil || *got != want {
			t.Fatalf("CLI command confirmation %v: %s (%v), want %t", setting, raw, err, want)
		}
	}

	original := start(hostA, "127.0.0.1:0")
	checkConfirmation(true)
	list(0)
	invite, err := command("rio", "pair-code").Output()
	if err != nil {
		t.Fatal("same-user issue-code CLI failed")
	}
	defer clear(invite)
	checkClient("enroll", clientA, invite, 0)
	firstID := list(1)[0].ID
	checkClient("enroll", clientB, invite, 22)
	checkClient("connect", clientA, nil, 0)
	if output, err := command("rio", "command-confirmation-default", "false", "--remote").Output(); err == nil || len(output) != 0 {
		t.Fatal("CLI accepted an unexpected target argument")
	}
	checkConfirmation(false, "false")
	appProfile, err := pairing.OpenProfile(clientA)
	if err != nil {
		t.Fatal(err)
	}
	beforeGrant, beforeWrite, beforeRead := connectCore(appProfile)
	coreGrant("pair-core-grant", firstID, "granted")
	negotiateCore(beforeWrite, beforeRead, false)
	_ = beforeGrant.Close()
	// Each reconnect negotiates its publication families and saved-action prerequisites afresh.
	for _, offer := range []struct{ core, device bool }{{true, true}, {false, false}, {true, false}, {false, true}, {true, true}} {
		conn, w, r := connectCore(appProfile)
		offered := []string{"dcs-core-relay/1", "device-capabilities/1", "activity-selection/1", "saved-programs/1", "saved-shortcuts/1", "saved-catalog-refresh/1"}
		if offer.core {
			offered = append(offered, "dcs-core-relay/2")
		}
		if offer.device {
			offered = append(offered, "device-capabilities/2")
		}
		send(w, map[string]any{"type": "hello", "version": 3, "request_id": 1, "optional_features": offered})
		selected, _ := readFrame(r, "hello_reply")["optional_features"].([]any)
		for _, feature := range offered {
			want := feature == "activity-selection/1" || (feature == "dcs-core-relay/2" && offer.core) ||
				(offer.device && (feature == "device-capabilities/2" || strings.HasPrefix(feature, "saved-")))
			if slices.Contains(selected, any(feature)) != want {
				t.Fatalf("hello selected %v for offer %v", selected, offered)
			}
		}
		readFrame(r, "conversation_ready")
		send(w, map[string]any{"type": "heartbeat"})
		readFrame(r, "heartbeat")
		conn.Close()
	}
	granted, grantWrite, grantRead := connectCore(appProfile)
	negotiateCore(grantWrite, grantRead, true)
	publish := map[string]any{"type": "core_relay_publish_v2", "context": map[string]any{}, "request_id": 2, "core_instance_id": "isolated-core",
		"capabilities": []any{}, "mission_state": map[string]any{"status": "current", "binding": map[string]any{
			"core_instance_id": "isolated-core", "mission_id": "fixture-mission", "generation": 1, "player_revision": 1,
		}}}
	send(grantWrite, publish)
	if reply := readFrame(grantRead, "core_relay_publish_reply"); reply["result"] != "ok" {
		t.Fatal(reply)
	}
	coreGrant("pair-core-revoke", firstID, "revoked")
	publish["request_id"] = 3
	send(grantWrite, publish)
	if reply := readFrame(grantRead, "core_relay_publish_reply"); reply["result"] != "unavailable" {
		t.Fatal(reply)
	}
	send(grantWrite, map[string]any{"type": "heartbeat"})
	readFrame(grantRead, "heartbeat")
	send(grantWrite, map[string]any{"type": "media_ready", "request_id": 4, "ready": true})
	if reply := readFrame(grantRead, "reply"); reply["request_id"] != float64(4) || reply["result"] != "ok" {
		t.Fatal("revoking the Core grant interrupted media readiness", reply)
	}
	send(grantWrite, map[string]any{"type": "start", "request_id": 5})
	started := readFrame(grantRead, "reply")
	if started["request_id"] != float64(5) || started["result"] != "ok" || started["operation_id"] == nil {
		t.Fatal("revoking the Core grant interrupted voice start", started)
	}
	send(grantWrite, map[string]any{"type": "end", "request_id": 6, "operation_id": started["operation_id"]})
	if reply := readFrame(grantRead, "reply"); reply["request_id"] != float64(6) || reply["result"] != "ok" {
		t.Fatal("revoking the Core grant interrupted voice end", reply)
	}
	_ = granted.Close()
	coreGrant("pair-core-grant", firstID, "granted")
	appConn, err := appProfile.ConnectSharedConversation(ctx)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = appConn.Close() })
	if err := appConn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	appSend := json.NewEncoder(appConn)
	appReceive := json.NewDecoder(appConn)
	if err := appSend.Encode(map[string]any{
		"type": "hello", "request_id": 1, "version": 3,
		"optional_features": []string{"command-confirmation-default/1"},
	}); err != nil {
		t.Fatal(err)
	}
	var hello struct {
		Type     string
		Features []string `json:"optional_features"`
	}
	if err := appReceive.Decode(&hello); err != nil || hello.Type != "hello_reply" ||
		len(hello.Features) != 1 || hello.Features[0] != "command-confirmation-default/1" {
		t.Fatalf("app did not negotiate the setting: %v, %+v", err, hello)
	}
	appRequest := func(id int, operation string, value *bool, want bool) {
		t.Helper()
		request := map[string]any{"type": "command_confirmation_default_" + operation, "request_id": id}
		if value != nil {
			request["value"] = *value
		}
		if err := appSend.Encode(request); err != nil {
			t.Fatal(err)
		}
		for {
			var reply struct {
				Type      string
				RequestID int `json:"request_id"`
				Result    string
				Value     *bool
			}
			if err := appReceive.Decode(&reply); err != nil {
				t.Fatal(err)
			}
			if reply.Type != "command_confirmation_default_reply" {
				continue
			}
			if reply.RequestID != id || reply.Result != "ok" || reply.Value == nil || *reply.Value != want {
				t.Fatalf("app %s did not read back %t: %+v", operation, want, reply)
			}
			return
		}
	}
	appRequest(2, "get", nil, false)
	enable, disable := true, false
	appRequest(3, "set", &enable, true)
	checkConfirmation(true)
	appRequest(4, "set", &disable, false)
	if err := appConn.Close(); err != nil {
		t.Fatal(err)
	}
	stop(original)

	restarted := start(hostA, original.Address)
	if restarted.Instance == original.Instance || restarted.Address != original.Address {
		t.Fatal("expected a fresh Rio process at the saved address")
	}
	checkClient("connect", clientA, nil, 0)
	checkConfirmation(false)
	persisted, persistedWrite, persistedRead := connectCore(appProfile)
	negotiateCore(persistedWrite, persistedRead, true)
	_ = persisted.Close()
	stop(restarted)

	replacement := start(hostB, original.Address)
	if replacement.Instance == restarted.Instance || replacement.Address != original.Address {
		t.Fatal("expected a replacement Rio at the saved address")
	}
	checkClient("connect", clientA, nil, 24)
	stop(replacement)

	assertNoPairingBytes(t, original.Address, func() { checkClient("connect", clientA, nil, 24) })
	restored := start(hostA, original.Address)
	checkClient("connect", clientA, nil, 0)
	enrollFresh(clientB)
	var secondID string
	for _, installation := range list(2) {
		if installation.Device != "Fixture device" || installation.App != "Fixture client" {
			t.Fatal("pair-list returned incorrect installation labels")
		}
		if installation.ID != firstID {
			secondID = installation.ID
		}
	}
	if secondID == "" {
		t.Fatal("pair-list did not distinguish identically labeled installations")
	}
	otherProfile, err := pairing.OpenProfile(clientB)
	if err != nil {
		t.Fatal(err)
	}
	other, otherWrite, otherRead := connectCore(otherProfile)
	negotiateCore(otherWrite, otherRead, false)
	_ = other.Close()
	enrollFresh(clientC)
	var thirdID string
	for _, installation := range list(3) {
		if installation.ID != firstID && installation.ID != secondID {
			thirdID = installation.ID
		}
	}
	if thirdID == "" {
		t.Fatal("third installation ID is missing")
	}

	profile, err := pairing.OpenProfile(clientA)
	if err != nil {
		t.Fatal("open enrolled profile")
	}
	conn, err := profile.Connect(ctx)
	if err != nil {
		t.Fatal("connect selected installation")
	}
	defer conn.Close()
	if err := conn.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal("set fixture peer deadline")
	}
	if _, err := io.WriteString(conn, "{\"type\":\"hello\",\"request_id\":1,\"version\":3}\n"); err != nil {
		t.Fatal("send fixture hello")
	}
	reader := bufio.NewReaderSize(conn, 4096)
	readType := func(want string) {
		t.Helper()
		for {
			var message struct{ Type string }
			line, err := reader.ReadSlice('\n')
			if err != nil || json.Unmarshal(line, &message) != nil {
				t.Fatalf("fixture peer did not receive %s", want)
			}
			if message.Type == want {
				return
			}
		}
	}
	readType("hello_reply")
	revoke(secondID)
	if _, err := io.WriteString(conn, "{\"type\":\"heartbeat\"}\n"); err != nil {
		t.Fatal("revoking the inactive installation closed the fixture peer")
	}
	readType("heartbeat")
	revoke(firstID)
	statusBody, err := command("rio", "status").Output()
	var afterReceipt lifecycle.Status
	if err != nil || json.Unmarshal(statusBody, &afterReceipt) != nil ||
		afterReceipt.Instance != restored.Instance || afterReceipt.Clients == nil || len(*afterReceipt.Clients) != 0 {
		t.Fatal("successful revocation preceded voice attachment retirement")
	}
	if _, err := io.Copy(io.Discard, reader); err != nil && !errors.Is(err, io.ErrUnexpectedEOF) {
		t.Fatalf("selected attachment did not disconnect cleanly on revoke: %v", err)
	}
	if raw, err := command("rio", "pair-revoke", firstID).Output(); err == nil || len(raw) != 0 {
		t.Fatal("already absent installation returned a success receipt")
	}
	if record := list(1)[0]; record.ID != thirdID {
		t.Fatal("pair-revoke removed the wrong installation")
	}
	checkClient("connect", clientC, nil, 0)
	stop(restored)
	afterRevoke := start(hostA, original.Address)
	if record := list(1)[0]; record.ID != thirdID {
		t.Fatal("final installation list changed after restart")
	}
	if stale, err := profile.Connect(ctx); !errors.Is(err, pairing.ErrCredentialRejected) {
		if stale != nil {
			_ = stale.Close()
		}
		t.Fatal("revoked credential was not rejected after restart")
	}
	checkClient("connect", clientC, nil, 0)
	enrollFresh(clientA)
	if output, err := command("rio", "pair-core-grant", firstID).Output(); err == nil || len(output) != 0 {
		t.Fatal("stale enrollment handle granted Core access")
	}
	reenrolled, newWrite, newRead := connectCore(profile)
	negotiateCore(newWrite, newRead, false)
	_ = reenrolled.Close()
	t.Run("ClientActivity", func(t *testing.T) { runClientActivityJourney(t, ctx, profile) })
	if frontend := os.Getenv("KIKI_TEST_BASE_DEFINITION_FRONTEND"); frontend != "" {
		t.Run("NativeBaseDefinition", func(t *testing.T) {
			if os.Getenv("KIKI_TEST_RIO_PRODUCT") == "" {
				t.Fatal("native base definition qualification requires the built Rio product")
			}
			var invitation lifecycle.Invitation
			raw, err := command("rio", "pair-code").Output()
			defer clear(raw)
			if err != nil || json.Unmarshal(raw, &invitation) != nil {
				t.Fatal("could not issue Native Frontend fixture invitation")
			}
			runNativeConversationJourney(t, frontend, invitation, "", true)
		})
	}
	if frontend := os.Getenv("KIKI_TEST_CLIENT_ACTIVITY_FRONTEND"); frontend != "" {
		t.Run("NativeClientActivity", func(t *testing.T) {
			if os.Getenv("KIKI_TEST_RIO_PRODUCT") == "" {
				t.Fatal("native activity qualification requires the built Rio product")
			}
			var invitation lifecycle.Invitation
			raw, err := command("rio", "pair-code").Output()
			if err != nil || json.Unmarshal(raw, &invitation) != nil {
				t.Fatal("could not issue Native Frontend fixture invitation")
			}
			defer clear(raw)
			runNativeClientActivityJourney(t, frontend, invitation, "")
		})
	}
	stop(afterRevoke)
	if trainingProduct := os.Getenv("KIKI_TEST_RIO_TRAINING_PRODUCT"); trainingProduct != "" {
		t.Run("StandaloneTrainingOwner", func(t *testing.T) {
			frontend := os.Getenv("KIKI_TEST_CLIENT_ACTIVITY_FRONTEND")
			if frontend == "" {
				t.Fatal("set KIKI_TEST_CLIENT_ACTIVITY_FRONTEND to the built native test worker")
			}
			process = exec.CommandContext(ctx, trainingProduct, "-provider", "openai", "-mode", "training",
				"-pairing-profile", hostA, "-listen", original.Address)
			process.Env = append(process.Environ(), "RIO_CODEX_AUTH_PATH="+filepath.Join(t.TempDir(), "absent.json"))
			process.Stdout, process.Stderr = io.Discard, os.Stderr
			if err := process.Start(); err != nil {
				t.Fatal(err)
			}
			defer func() {
				if process.ProcessState == nil {
					_ = process.Process.Kill()
					_ = process.Wait()
				}
			}()
			var ready lifecycle.Status
			for deadline := time.Now().Add(8 * time.Second); time.Now().Before(deadline); {
				if status, err := lifecycle.Inspect(ctx); err == nil && status.State == "ready" {
					ready = status
					break
				}
				time.Sleep(25 * time.Millisecond)
			}
			if ready.PairingProfile != hostA || ready.Provider != "openai" {
				t.Fatal("standalone Training did not report protected OpenAI readiness")
			}
			if legacy := os.Getenv("KIKI_TEST_RIO_LEGACY_PRODUCT"); legacy != "" {
				raw, err := exec.CommandContext(ctx, legacy, "status").Output()
				var status lifecycle.Status
				if err != nil || json.Unmarshal(raw, &status) != nil || status.Instance != ready.Instance {
					t.Fatalf("legacy CLI could not identify the Training instance: %v", err)
				}
			}
			general := command("rio", "-provider", "openai", "-pairing-profile", hostA, "-listen", ready.Address)
			general.Stderr = nil
			if _, err := general.Output(); err == nil {
				t.Fatal("General launch reused the owner-required listener")
			}
			raw, err := net.DialTimeout("tcp", ready.Address, time.Second)
			if err != nil {
				t.Fatal(err)
			}
			_ = raw.SetDeadline(time.Now().Add(time.Second))
			_, _ = raw.Write([]byte("{\"type\":\"hello\",\"request_id\":1,\"version\":3}\n"))
			var response map[string]any
			err = json.NewDecoder(raw).Decode(&response)
			_ = raw.Close()
			if err == nil {
				t.Fatal("plaintext peer reached the protected application protocol")
			}
			withoutOwner, mediaWrite, mediaRead := connectCore(profile)
			send(mediaWrite, map[string]any{"type": "hello", "request_id": 1, "version": 3})
			readFrame(mediaRead, "hello_reply")
			send(mediaWrite, map[string]any{"type": "media_ready", "request_id": 2, "ready": true})
			if media := readFrame(mediaRead, "reply"); media["request_id"] != float64(2) || media["result"] != "ok" {
				t.Fatalf("media fixture failed to become ready: %v", media)
			}
			send(mediaWrite, map[string]any{"type": "start", "request_id": 3})
			if start := readFrame(mediaRead, "reply"); start["request_id"] != float64(3) ||
				start["result"] != "not_ready" || start["reason"] != "activity_owner_required" || start["operation_id"] != nil {
				t.Fatalf("protected voice started before owner admission: %v", start)
			}
			_ = withoutOwner.Close()
			observer, write, read := connectCore(profile)
			defer observer.Close()
			send(write, map[string]any{"type": "hello", "request_id": 1, "version": 3,
				"optional_features": []string{"activity-selection/1", "device-capabilities/2",
					"client-activity/1", "client-activity-owner/1", "client-activity-observer/1"}})
			if initial := readFrame(read, "activity_state"); initial["selection"] != nil {
				t.Fatal("Training started before owner admission")
			}
			invitation, err := lifecycle.PairCode(ctx)
			if err != nil {
				t.Fatal(err)
			}
			ownerProfile := filepath.Join(t.TempDir(), "A")
			first := runNativeClientActivityJourney(t, frontend, invitation, ownerProfile)
			assertRetired := func() {
				t.Helper()
				selected := readFrame(read, "activity_state")
				for selected["selection"] == nil {
					selected = readFrame(read, "activity_state")
				}
				for selected["selection"] != nil {
					selected = readFrame(read, "activity_state")
				}
				if selected["unavailable_client_activity"] != "flight_training" {
					t.Fatalf("owner loss did not report unavailability: %v", selected)
				}
			}
			assertRetired()
			fresh := runNativeClientActivityJourney(t, frontend, lifecycle.Invitation{Address: ready.Address}, ownerProfile)
			if fresh == first {
				t.Fatal("reconnected native Training owner reused the retired drill")
			}
			assertRetired()
			stop(ready)
		})
	}
}

// Real Rio above covers a different persisted identity. This peer observes
// application reads directly, so the client's typed error cannot mask a send.
func assertNoPairingBytes(t *testing.T, address string, connect func()) {
	t.Helper()
	certificate := httptest.NewTLSServer(nil)
	serverTLS := &tls.Config{
		Certificates: certificate.TLS.Certificates,
		MinVersion:   tls.VersionTLS13, MaxVersion: tls.VersionTLS13,
		NextProtos: []string{"kiki-rio-pair/1"}, SessionTicketsDisabled: true,
	}
	certificate.Close()
	listener, err := net.Listen("tcp", address)
	if err != nil {
		t.Fatal("cannot bind pairing byte observer")
	}
	defer listener.Close()
	result := make(chan bool, 1)
	go func() {
		raw, err := listener.Accept()
		if err != nil {
			result <- false
			return
		}
		defer raw.Close()
		if raw.SetDeadline(time.Now().Add(6*time.Second)) != nil {
			result <- false
			return
		}
		server := tls.Server(raw, serverTLS)
		var sample [1]byte
		n, err := server.Read(sample[:])
		var timeout net.Error
		result <- n == 0 && err != nil && !(errors.As(err, &timeout) && timeout.Timeout())
	}()
	connect()
	select {
	case clean := <-result:
		if !clean {
			t.Fatal("substitute endpoint did not reject without application bytes")
		}
	case <-time.After(7 * time.Second):
		t.Fatal("substitute endpoint observed no connection")
	}
}

func removeFixtureProfiles(t *testing.T, names []string) {
	t.Helper()
	root, keychain, err := fixtureStoragePaths()
	if err != nil || !filepath.IsAbs(root) {
		t.Error("test cleanup root is unavailable")
		return
	}
	for _, name := range names {
		if !strings.HasPrefix(name, "fixture-") || !pairing.ValidProfile(name) {
			t.Error("invalid test cleanup selector")
			continue
		}
		for _, file := range []string{"pairing.db", "host.dpapi", "client.dpapi", "client-replacement.dpapi", "client-routing-device.dpapi", "client.lock"} {
			if err := os.Remove(filepath.Join(root, name, file)); err != nil && !errors.Is(err, os.ErrNotExist) {
				t.Error("test profile file cleanup failed")
			}
		}
		if err := os.Remove(filepath.Join(root, name)); err != nil && !errors.Is(err, os.ErrNotExist) {
			t.Error("test profile directory cleanup failed")
		}
		if keychain != "" {
			for _, role := range []string{"host", "client", "client-replacement", "client-routing-device"} {
				if !removeFixtureKeychainItem(keychain, role+"."+name) {
					t.Error("test Keychain item cleanup could not be verified")
				}
			}
		}
	}
}

func removeFixtureKeychainItem(keychain, account string) bool {
	ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
	defer cancel()
	security := func(action string) (bool, bool) {
		// Never request password data. Only profile-specific metadata is queried.
		cmd := exec.CommandContext(ctx, "/usr/bin/security", action+"-generic-password",
			"-s", "org.kiki.rio.pairing.v1", "-a", account, keychain)
		cmd.Env = append(os.Environ(), "LC_ALL=C")
		var stderr bytes.Buffer
		cmd.Stderr = &stderr
		err := cmd.Run()
		return err == nil, ctx.Err() == nil && strings.Contains(stderr.String(), "The specified item could not be found in the keychain")
	}
	found, absent := security("find")
	if !found {
		return absent
	}
	if deleted, _ := security("delete"); !deleted {
		return false
	}
	_, absent = security("find")
	return absent
}
