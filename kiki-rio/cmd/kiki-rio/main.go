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

func run(ctx context.Context, args []string, stdin io.Reader, stdout, stderr io.Writer, lookup func(string) string, openAI, grok providerServer, standalone standaloneLauncher) error {
	command := ""
	if len(args) != 0 {
		switch args[0] {
		case "status", "stop":
			return runManagement(ctx, args, stdin, stdout)
		case "start", "_serve":
			command, args = args[0], args[1:]
		}
	}
	flags := flag.NewFlagSet("kiki-rio", flag.ContinueOnError)
	flags.SetOutput(stderr)
	dcs := flags.Bool("dcs", false, "enable the explicitly configured DCS route")
	address := flags.String("listen", "127.0.0.1:0", "loopback TCP address")
	provider := flags.String("provider", "deterministic", "voice provider (deterministic, openai, or grok)")
	if err := flags.Parse(args); err != nil {
		return err
	}
	if command != "" && flags.NArg() != 0 {
		return errors.New("unexpected arguments")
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
	var route *voice.DCSRoute
	if *dcs && *provider != "openai" {
		return errors.New("DCS mode requires -provider openai")
	}
	if command != "" && *provider != "deterministic" {
		return errors.New("managed Rio lifecycle supports the deterministic provider")
	}
	if *dcs {
		route, err = voice.NewDCSRoute(lookup("CORE_WS_URL"), lookup("CORE_HTTP_URL"), lookup("KIKI_IPC_TOKEN"))
		if err != nil {
			return err
		}
	}
	if *provider == "deterministic" {
		listenExplicit := false
		flags.Visit(func(f *flag.Flag) { listenExplicit = listenExplicit || f.Name == "listen" })
		config := lifecycle.Config{Listen: *address, Provider: *provider, ListenExplicit: listenExplicit}
		return standalone(ctx, config, command, func(addr string) {
			fmt.Fprintf(stdout, "Kiki Rio v3 listening on %s\n", addr)
		})
	}
	var credential string
	if setting != "" {
		credential = lookup(setting)
	}
	ln, err := net.Listen("tcp", *address)
	if err != nil {
		return err
	}
	defer ln.Close()
	fmt.Fprintf(stdout, "Kiki Rio v3 listening on %s\n", ln.Addr())
	if route != nil {
		return voice.ServeDCSOpenAI(ctx, ln, credential, route)
	}
	return serve(ctx, ln, credential)
}

func launchStandalone(ctx context.Context, config lifecycle.Config, command string, onReady func(string)) error {
	executable, err := os.Executable()
	if err != nil {
		return err
	}
	childArgs := []string{"_serve", "-listen", config.Listen, "-provider", config.Provider}
	return lifecycle.Run(ctx, config, command == "start", command == "_serve", executable, childArgs, onReady)
}

func runManagement(ctx context.Context, args []string, stdin io.Reader, stdout io.Writer) error {
	if len(args) != 1 {
		return fmt.Errorf("%s takes no arguments", args[0])
	}
	if args[0] == "status" {
		status, err := lifecycle.Inspect(ctx)
		if err != nil {
			return err
		}
		return json.NewEncoder(stdout).Encode(status)
	}
	confirmed := false
	err := lifecycle.Stop(ctx, func(confirmation context.Context, status lifecycle.Status) (bool, error) {
		fmt.Fprintln(stdout, status.Impact)
		if len(*status.Clients) == 0 {
			fmt.Fprintln(stdout, "Connected clients: none")
		} else {
			fmt.Fprintln(stdout, "Connected clients:")
			for _, client := range *status.Clients {
				fmt.Fprintf(stdout, "  %s (%s)\n", client.Label, client.ID)
			}
		}
		fmt.Fprint(stdout, "Stop this Rio instance? [y/N] ")
		var err error
		confirmed, err = readConfirmation(confirmation, stdin)
		return confirmed, err
	})
	if err == nil && confirmed {
		fmt.Fprintln(stdout, "Rio stopped.")
	}
	return err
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
		os.Exit(1)
	}
}
