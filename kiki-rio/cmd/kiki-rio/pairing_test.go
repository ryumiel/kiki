//go:build windows || (darwin && cgo && !rio_pairing_verification)

package main

import (
	"bytes"
	"context"
	"crypto/rand"
	"crypto/tls"
	"encoding/hex"
	"encoding/json"
	"errors"
	"github.com/ryumiel/kiki/kiki-rio/internal/voicetest"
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
	"github.com/ryumiel/kiki/kiki-rio/internal/memory"
	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
	"github.com/ryumiel/kiki/kiki-rio/internal/testgit"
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
		peer := voicetest.Upgrade(t, conn)
		err = peer.Encode(map[string]any{"type": "hello", "version": 4, "request_id": 1})
		if err != nil {
			os.Exit(26)
		}
		var message struct{ Type string }
		line, err := peer.Message()
		if err != nil || json.Unmarshal(line, &message) != nil || message.Type != "hello_reply" {
			os.Exit(27)
		}
	default:
		os.Exit(28)
	}
	os.Exit(0)
}

func pairingLesson(t *testing.T) string {
	t.Helper()
	root := t.TempDir()
	src := &memory.Source{SourceRef: &sources.SourceRef{ID: "fallon", Root: root, Kind: "git", Activity: "training", Branch: "main", AllowInstructions: true}}
	for _, path := range []string{"common.md", "instructor.md", "lessons/intro/guidance.md", "assessment/rubric.md", "curriculum.md", "lessons/intro/material.md"} {
		from := filepath.Join("../../training/fallon", path)
		if path == "lessons/intro/material.md" {
			from = "../../../docs/specs/radio-training-fallon-departure.md"
		}
		data, err := os.ReadFile(from)
		if err != nil {
			t.Fatal(err)
		}
		dest := filepath.Join(root, path)
		if err := os.MkdirAll(filepath.Dir(dest), 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(dest, data, 0600); err != nil {
			t.Fatal(err)
		}
	}
	testgit.Run(t, root, "init", "-q", "-b", "main")
	testgit.Run(t, root, "add", ".")
	testgit.Run(t, root, "commit", "-qm", "lesson")
	for role, paths := range map[string][]string{"instructor": {"common.md", "instructor.md", "lessons/intro/guidance.md"}, "evaluator": {"common.md", "assessment/rubric.md"}} {
		for _, path := range paths {
			id, err := memory.FixtureInstructionTarget(src, sources.InstructionRef{Source: "fallon", Role: role, Path: path})
			if err != nil {
				t.Fatal(err)
			}
			src.InstructionTargets = append(src.InstructionTargets, id)
		}
	}
	config, err := json.Marshal(map[string]any{"sources": []*memory.Source{src}})
	if err != nil {
		t.Fatal(err)
	}
	name := filepath.Join(t.TempDir(), "sources.json")
	if err := os.WriteFile(name, config, 0600); err != nil {
		t.Fatal(err)
	}
	return name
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
		announced := startAndAwaitRIO(t, process, 10*time.Second)
		body, err := command("rio", "status").Output()
		var status lifecycle.Status
		if err != nil || json.Unmarshal(body, &status) != nil || status.State != "ready" || status.PairingProfile != name || status.Address != announced {
			t.Fatal("foreground readiness did not match protected Rio status")
		}
		return status
	}
	stop := func(expected lifecycle.Status) {
		t.Helper()
		detached, cancel := context.WithTimeout(ctx, 3*time.Second)
		defer cancel()
		if _, err := lifecycle.AwaitEmptyRoster(detached, expected.Instance); err != nil {
			t.Fatalf("retire CLI clients: %v", err)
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
	connectCore := func(profile pairing.Profile) (net.Conn, *voicetest.Peer, *voicetest.Peer) {
		t.Helper()
		conn, err := profile.ConnectSharedConversation(ctx)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = conn.Close() })
		if err := conn.SetDeadline(time.Now().Add(10 * time.Second)); err != nil {
			t.Fatal(err)
		}
		peer := voicetest.Upgrade(t, conn)
		return conn, peer, peer
	}
	send := func(w *voicetest.Peer, frame map[string]any) {
		t.Helper()
		if err := w.Encode(frame); err != nil {
			t.Fatal(err)
		}
	}
	readFrame := func(r *voicetest.Peer, kind string) map[string]any {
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
	negotiateCore := func(w *voicetest.Peer, r *voicetest.Peer, want bool) {
		t.Helper()
		send(w, map[string]any{"type": "hello", "request_id": 1, "version": 4, "optional_features": []string{"activity-selection/2", "scoped-relay/1", "device-capabilities/2", "client-activity/1", "core-activity-registration/1", "core-relay-records/2", "core-relay-notices/1"}})
		features, _ := readFrame(r, "hello_reply")["optional_features"].([]any)
		if !slices.Contains(features, "activity-selection/2") || slices.Contains(features, "scoped-relay/1") != want {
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
		offered := []string{"dcs-core-relay/1", "device-capabilities/1", "activity-selection/2", "saved-programs/1", "saved-shortcuts/1", "saved-catalog-refresh/1"}
		if offer.core {
			offered = append(offered, "scoped-relay/1")
		}
		if offer.device {
			offered = append(offered, "device-capabilities/2")
		}
		send(w, map[string]any{"type": "hello", "version": 4, "request_id": 1, "optional_features": offered})
		selected, _ := readFrame(r, "hello_reply")["optional_features"].([]any)
		for _, feature := range offered {
			want := feature == "activity-selection/2" || (feature == "scoped-relay/1" && offer.core) ||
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
	publish := map[string]any{"type": "core_relay_publish_v2", "context": map[string]any{}, "request_id": 2, "source_instance_id": "isolated-core", "context_scope_id": "one", "availability": "available", "transition_revision": "1", "observation_revision": "1", "observation_validity": map[string]any{}, "capabilities": []any{}}
	publish["activity_definition"] = map[string]any{"activity_id": "fixture", "definition_revision": "00000000000000000000000000000001", "execution_profile": "scoped-relay/1", "instructions": "Use the fixture."}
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
	appSend := voicetest.Upgrade(t, appConn)
	appReceive := appSend
	if err := appSend.Encode(map[string]any{
		"type": "hello", "request_id": 1, "version": 4,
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
	reader := voicetest.Upgrade(t, conn)
	if err := reader.Encode(map[string]any{"type": "hello", "version": 4, "request_id": 1}); err != nil {
		t.Fatal("send fixture hello")
	}

	readType := func(want string) {
		t.Helper()
		for {
			var message struct{ Type string }
			line, err := reader.Message()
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
	if err := reader.Encode(map[string]any{"type": "heartbeat"}); err != nil {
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
	if _, err := io.Copy(io.Discard, conn); err != nil && !errors.Is(err, io.ErrUnexpectedEOF) {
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
	if authFixture := os.Getenv("KIKI_TEST_RIO_TRAINING_AUTH"); authFixture != "" {
		t.Run("ProtectedRioTraining", func(t *testing.T) {
			frontend := os.Getenv("KIKI_TEST_CLIENT_ACTIVITY_FRONTEND")
			product := os.Getenv("KIKI_TEST_RIO_PRODUCT")
			if frontend == "" || product == "" || !filepath.IsAbs(authFixture) {
				t.Fatal("protected Training requires built Rio and Frontend executables and an absolute synthetic credential source")
			}
			const fixture = `{"tokens":{"access_token":"kiki-inert-qualification"}}`
			if raw, err := os.ReadFile(authFixture); err != nil || string(raw) != fixture {
				t.Fatal("Training qualification requires the inert credential fixture")
			}
			t.Setenv("RIO_CODEX_AUTH_PATH", authFixture)
			t.Setenv("KIKI_RIO_MEMORY_SOURCES", pairingLesson(t))
			process = command("rio", "-provider", "openai", "-pairing-profile", hostA, "-listen", original.Address)
			var diagnostics bytes.Buffer
			process.Stderr = &diagnostics
			announced := startAndAwaitRIO(t, process, 8*time.Second)
			ready, err := lifecycle.Inspect(ctx)
			if err != nil || ready.State != "ready" || ready.Address != announced || ready.PairingProfile != hostA || ready.Provider != "openai" {
				_ = process.Process.Kill()
				_ = process.Wait()
				t.Fatalf("managed Training replacement did not report protected OpenAI readiness: %s", diagnostics.String())
			}
			observer, write, read := connectCore(profile)
			send(write, map[string]any{"type": "hello", "request_id": 1, "version": 4,
				"optional_features": []string{"activity-selection/2", "device-capabilities/2",
					"client-activity/1", "client-activity-owner/1", "client-activity-observer/1"}})
			if initial := readFrame(read, "activity_state"); initial["selection"] != nil {
				t.Fatal("Training started before selection")
			}
			invitation, err := lifecycle.PairCode(ctx)
			if err != nil {
				t.Fatal(err)
			}
			profileDir := filepath.Join(t.TempDir(), "A")
			revision := runNativeClientActivityJourney(t, frontend, invitation, profileDir)
			selected := readFrame(read, "activity_state")
			if selected["activity_revision"] != revision || selected["selection"].(map[string]any)["activity"] != "flight_training" {
				t.Fatal("starter departure lost the drill", selected)
			}
			ended := runNativeClientActivityJourney(t, frontend, lifecycle.Invitation{Address: ready.Address}, profileDir)
			cleared := readFrame(read, "activity_state")
			if ended == revision || cleared["activity_revision"] != ended || cleared["selection"] != nil || cleared["unavailable_client_activity"] != nil {
				t.Fatal("shared End did not clear Training", cleared)
			}
			if err := observer.Close(); err != nil {
				t.Fatal(err)
			}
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
