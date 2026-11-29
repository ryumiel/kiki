package main

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"io"
	"net"
	"os"
	"os/signal"
	"syscall"

	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

func run(ctx context.Context, args []string, stdout, stderr io.Writer, lookup func(string) string, openAI func(context.Context, net.Listener, string) error) error {
	flags := flag.NewFlagSet("kiki-rio", flag.ContinueOnError)
	flags.SetOutput(stderr)
	dcs := flags.Bool("dcs", false, "enable the explicitly configured DCS route")
	address := flags.String("listen", "127.0.0.1:0", "loopback TCP address")
	provider := flags.String("provider", "deterministic", "voice provider (deterministic or openai)")
	if err := flags.Parse(args); err != nil {
		return err
	}
	if *provider != "deterministic" && *provider != "openai" {
		return errors.New("supported providers: deterministic, openai")
	}
	host, _, err := net.SplitHostPort(*address)
	if err != nil {
		return err
	}
	if !net.ParseIP(host).IsLoopback() {
		return errors.New("listen address must use a loopback IP")
	}
	var route *voice.DCSRoute
	if *dcs {
		if *provider != "openai" {
			return errors.New("DCS mode requires an explicitly selected voice provider")
		}
		route, err = voice.NewDCSRoute(lookup("CORE_WS_URL"), lookup("CORE_HTTP_URL"), lookup("KIKI_IPC_TOKEN"))
		if err != nil {
			return err
		}
	}
	var authPath string
	if *provider == "openai" {
		authPath = lookup("RIO_CODEX_AUTH_PATH")
	}
	ln, err := net.Listen("tcp", *address)
	if err != nil {
		return err
	}
	defer ln.Close()
	fmt.Fprintf(stdout, "Kiki Rio v3 listening on %s\n", ln.Addr())
	if route != nil {
		return voice.ServeDCSOpenAI(ctx, ln, authPath, route)
	}
	if *provider == "openai" {
		return openAI(ctx, ln, authPath)
	}
	return voice.Serve(ctx, ln, voice.DeterministicReply)
}

func main() {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if err := run(ctx, os.Args[1:], os.Stdout, os.Stderr, os.Getenv, voice.ServeOpenAI); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return
		}
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
