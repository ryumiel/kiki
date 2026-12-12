package main

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"net"
	"os"
	"os/signal"
	"strings"
	"syscall"

	"github.com/ryumiel/kiki/kiki-rio/internal/lifecycle"
	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

type providerServer func(context.Context, net.Listener, string) error
type standaloneLauncher func(context.Context, lifecycle.Config, string, func(string)) error

const (
	legacyMemoryConfig = "KIKI_RIO_MEMORY_CONFIG"
	memoryMigration    = "typed memory moved to kiki-cli memory; use a transfer-aware pre-cutover Rio for memory release/restore (docs/tools/kiki-cli-memory.md)"
	coreMigration      = "--connect-core was retired; launch Kiki Integration with a verified Rio relay and select its Core activity"
	trainingMigration  = "--mode training was retired; connect a native Frontend to a protected Training-enabled OpenAI Rio and select Flight Training"
	realtimeMigration  = "unprotected realtime Rio was retired; use kiki-rio start --provider openai|grok --pairing-profile <profile> and pair a native Frontend, or launch Rio from Kiki Frontend or Integration"
)

func run(ctx context.Context, args []string, stdin io.Reader, stdout, stderr io.Writer, lookup func(string) string, openAI, grok providerServer, standalone standaloneLauncher) error {
	command := ""
	if len(args) != 0 {
		switch args[0] {
		case "flight-notes":
			return errors.New("flight notes moved to kiki-cli flight-notes; use a transfer-aware pre-cutover Rio for legacy export and rollback (docs/tools/integration-flight-notes.md)")
		case "sources":
			return voice.ManageSources(ctx, lookup("KIKI_RIO_MEMORY_SOURCES"), args[1:], stdin, stdout)
		case "memory":
			return errors.New(memoryMigration)
		case "status", "stop", "pair-code", "pair-list", "pair-revoke", "pair-core-grant", "pair-core-revoke", "lan-status", "lan-enable", "lan-disable", "command-confirmation-default":
			return runManagement(ctx, args, stdin, stdout)
		case "start", "_serve":
			command, args = args[0], args[1:]
		}
	}
	// The supervisor appends this private transport selector after the normal
	// provider options.
	supervisedRelay := len(args) != 0 && args[len(args)-1] == "--integration-supervised-relay"
	if supervisedRelay {
		args = args[:len(args)-1]
	}
	flags := flag.NewFlagSet("kiki-rio", flag.ContinueOnError)
	flags.SetOutput(stderr)
	connectCore := flags.Bool("connect-core", false, "retired; launch Kiki Integration for verified Core access")
	frontend := flags.Bool("frontend-supervised", false, "run General Rio owned by the local Frontend")
	isolated := flags.Bool("isolated", false, "run a separate deterministic foreground Rio")
	address := flags.String("listen", "127.0.0.1:0", "loopback TCP address")
	mode := flags.String("mode", "general", "voice mode (general); select Training in the native Frontend")
	pairingProfile := flags.String("pairing-profile", "", "private profile for protected managed General Rio")
	provider := flags.String("provider", "deterministic", "voice provider (deterministic, openai, or grok)")
	if err := flags.Parse(args); err != nil {
		return err
	}
	var listenExplicit, profileExplicit bool
	flags.Visit(func(f *flag.Flag) {
		switch f.Name {
		case "listen":
			listenExplicit = true
		case "pairing-profile":
			profileExplicit = true
		}
	})
	if profileExplicit && *pairingProfile == "" {
		return errors.New("pairing profile must not be empty")
	}
	if flags.NArg() != 0 && (command != "" || !*isolated) {
		return errors.New("unexpected arguments")
	}
	if *connectCore {
		return errors.New(coreMigration)
	}
	if *mode == "training" {
		return errors.New(trainingMigration)
	}
	if *mode != "general" {
		return errors.New("supported mode: general")
	}
	var serve providerServer
	var setting string
	switch *provider {
	case "deterministic":
	case "openai":
		serve, setting = openAI, "RIO_CODEX_AUTH_PATH"
	case "grok":
		serve, setting = grok, "XAI_API_KEY"
	default:
		return errors.New("supported providers: deterministic, openai, grok")
	}
	host, _, err := net.SplitHostPort(*address)
	if err != nil {
		return err
	}
	if !net.ParseIP(host).IsLoopback() {
		return errors.New("listen address must use a loopback IP")
	}
	if *frontend && (command != "" || *isolated || supervisedRelay ||
		*pairingProfile != "" || serve == nil || *address != "127.0.0.1:0") {
		return errors.New("supervised Frontend Rio requires a General provider on a private ephemeral loopback listener")
	}
	if supervisedRelay && (*frontend || command != "" || *isolated ||
		*pairingProfile != "" || serve == nil || *address != "127.0.0.1:0") {
		return errors.New("supervised Integration Rio requires DCS on a private ephemeral loopback listener")
	}
	if *isolated {
		if command != "" || flags.NArg() != 0 || *provider != "deterministic" || *pairingProfile != "" {
			return errors.New("isolated mode requires the deterministic foreground command without DCS or pairing")
		}
		return serveIsolated(ctx, *address, stdout)
	}
	realtime := *provider != "deterministic"
	if realtime && !*frontend && !supervisedRelay && *pairingProfile == "" {
		return errors.New(realtimeMigration)
	}
	if realtime && lookup(legacyMemoryConfig) != "" {
		return fmt.Errorf("unset %s: %s", legacyMemoryConfig, memoryMigration)
	}
	if realtime {
		ctx = voice.WithClientPolicy(ctx)
	}
	managed := command != "" || !realtime || *pairingProfile != ""
	if managed {
		config := lifecycle.Config{Listen: *address, Provider: *provider, ListenExplicit: listenExplicit, PairingProfile: *pairingProfile}
		return standalone(ctx, config, command, func(addr string) {
			fmt.Fprintf(stdout, "Kiki Rio v3 listening on %s\n", addr)
		})
	}
	var credential string
	if setting != "" {
		credential = lookup(setting)
	}
	if *frontend {
		return serveFrontend(ctx, *address, credential, stdin, stdout, serve)
	}
	return serveSupervised(ctx, *address, stdin, stdout, func(ctx context.Context, ln net.Listener, _ frontendPeer) error {
		diagnostics := lookup("KIKI_RIO_OWNED_DCS") == "1"
		ctx = voice.WithSupervisedRelay(ctx)
		if *provider == "grok" {
			return voice.ServeSupervisedRelayGrok(ctx, ln, credential, diagnostics)
		}
		return voice.ServeSupervisedRelayOpenAI(ctx, ln, credential, diagnostics)
	})
}

func serveIsolated(ctx context.Context, address string, output io.Writer) error {
	var config net.ListenConfig
	listener, err := config.Listen(ctx, "tcp", address)
	if err != nil {
		return fmt.Errorf("bind isolated Rio: %w", err)
	}
	defer listener.Close()
	if _, err := fmt.Fprintf(output, "Kiki Rio v3 listening on %s\n", listener.Addr()); err != nil {
		return fmt.Errorf("announce isolated Rio: %w", err)
	}
	return voice.Serve(ctx, listener, voice.DeterministicReply)
}

func launchStandalone(ctx context.Context, config lifecycle.Config, command string, onReady func(string)) error {
	executable, err := os.Executable()
	if err != nil {
		return err
	}
	return lifecycle.Run(ctx, config, command == "start", command == "_serve", executable, onReady)
}

func runManagement(ctx context.Context, args []string, stdin io.Reader, stdout io.Writer) error {
	if args[0] == "pair-core-grant" || args[0] == "pair-core-revoke" {
		if len(args) != 2 {
			return fmt.Errorf("usage: kiki-rio %s <enrollment-handle>", args[0])
		}
		reply, err := lifecycle.PairCoreRelay(ctx, args[1], args[0] == "pair-core-grant")
		if err != nil {
			return err
		}
		return json.NewEncoder(stdout).Encode(reply)
	}
	if args[0] == "command-confirmation-default" {
		var value *bool
		if len(args) == 2 && (args[1] == "true" || args[1] == "false") {
			enabled := args[1] == "true"
			value = &enabled
		} else if len(args) != 1 {
			return errors.New("usage: kiki-rio command-confirmation-default [true|false]")
		}
		reply, err := lifecycle.CommandConfirmationDefault(ctx, value)
		if err != nil {
			return err
		}
		return json.NewEncoder(stdout).Encode(reply)
	}
	if args[0] == "pair-revoke" {
		if len(args) != 2 {
			return errors.New("usage: kiki-rio pair-revoke <enrollment-handle>")
		}
		reply, err := lifecycle.PairRevoke(ctx, args[1])
		if err != nil {
			return err
		}
		return json.NewEncoder(stdout).Encode(reply)
	}
	if args[0] == "lan-enable" {
		if len(args) != 2 {
			return errors.New("usage: kiki-rio lan-enable <private-ip:port>")
		}
		reply, err := lifecycle.ManageLAN(ctx, "lanenable", args[1])
		if err != nil {
			return err
		}
		return json.NewEncoder(stdout).Encode(reply)
	}
	if len(args) != 1 {
		return fmt.Errorf("%s takes no arguments", args[0])
	}
	switch args[0] {
	case "lan-status", "lan-disable":
		reply, err := lifecycle.ManageLAN(ctx, strings.ReplaceAll(args[0], "-", ""), "")
		if err != nil {
			return err
		}
		return json.NewEncoder(stdout).Encode(reply)
	case "pair-list":
		list, err := lifecycle.PairList(ctx)
		if err != nil {
			return err
		}
		return json.NewEncoder(stdout).Encode(list)
	case "pair-code":
		invite, err := lifecycle.PairCode(ctx)
		if err != nil {
			return err
		}
		return json.NewEncoder(stdout).Encode(invite)
	case "status":
		status, err := lifecycle.Inspect(ctx)
		if err != nil {
			return err
		}
		return json.NewEncoder(stdout).Encode(status)
	}
	confirmed := false
	err := lifecycle.Stop(ctx, func(confirmation context.Context, status lifecycle.Status) (bool, error) {
		var err error
		confirmed, err = confirmStop(confirmation, status, stdin, stdout)
		return confirmed, err
	})
	if err == nil && confirmed {
		fmt.Fprintln(stdout, "Rio stopped.")
	}
	return err
}

func confirmStop(ctx context.Context, status lifecycle.Status, stdin io.Reader, stdout io.Writer) (bool, error) {
	var preview strings.Builder
	fmt.Fprintln(&preview, status.Impact)
	if len(*status.Clients) == 0 {
		fmt.Fprintln(&preview, "Connected clients: none")
	} else {
		fmt.Fprintln(&preview, "Connected clients:")
		for _, client := range *status.Clients {
			fmt.Fprintf(&preview, "  %s (%s)\n", client.Label, client.ID)
		}
	}
	preview.WriteString("Stop this Rio instance? [y/N] ")
	written, err := io.WriteString(stdout, preview.String())
	if err != nil {
		return false, fmt.Errorf("show Rio Stop confirmation: %w", err)
	}
	if written != preview.Len() {
		return false, fmt.Errorf("show Rio Stop confirmation: %w", io.ErrShortWrite)
	}
	return readConfirmation(ctx, stdin)
}

func readConfirmation(ctx context.Context, input io.Reader) (bool, error) {
	type result struct {
		answer string
		err    error
	}
	read := make(chan result, 1)
	// The CLI exits on cancellation, including when its terminal read is blocked.
	go func() {
		answer, err := bufio.NewReaderSize(input, 64).ReadSlice('\n')
		read <- result{string(answer), err}
	}()
	select {
	case <-ctx.Done():
		return false, ctx.Err()
	case got := <-read:
		return got.err == nil && strings.EqualFold(strings.TrimSpace(got.answer), "y"), got.err
	}
}

func main() {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if err := run(ctx, os.Args[1:], os.Stdin, os.Stdout, os.Stderr, os.Getenv, voice.ServeOpenAI, voice.ServeGrok, launchStandalone); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return
		}
		fmt.Fprintln(os.Stderr, err)
		if errors.Is(err, lifecycle.ErrEnclosingJob) {
			os.Exit(lifecycle.EnclosingJobExitCode)
		}
		if len(os.Args) > 1 && os.Args[1] == "_serve" && errors.Is(err, lifecycle.ErrOpenAICredential) {
			os.Exit(lifecycle.OpenAICredentialExitCode)
		}
		os.Exit(1)
	}
}
