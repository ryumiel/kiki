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

type providerServer func(context.Context, net.Listener, string) error

func run(ctx context.Context, args []string, stdout, stderr io.Writer, lookup func(string) string, openAI, grok providerServer) error {
	flags := flag.NewFlagSet("kiki-rio", flag.ContinueOnError)
	flags.SetOutput(stderr)
	dcs := flags.Bool("dcs", false, "enable the explicitly configured DCS route")
	address := flags.String("listen", "127.0.0.1:0", "loopback TCP address")
	mode := flags.String("mode", "general", "voice mode (general or training)")
	provider := flags.String("provider", "deterministic", "voice provider (deterministic, openai, or grok)")
	if err := flags.Parse(args); err != nil {
		return err
	}
	if *mode != "general" && *mode != "training" {
		return errors.New("supported modes: general, training")
	}
	if *mode == "training" && (*provider != "openai" || *dcs) {
		return errors.New("training mode requires openai provider without DCS")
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
	if *dcs {
		if *provider != "openai" {
			return errors.New("DCS mode requires -provider openai")
		}
		route, err = voice.NewDCSRoute(lookup("CORE_WS_URL"), lookup("CORE_HTTP_URL"), lookup("KIKI_IPC_TOKEN"))
		if err != nil {
			return err
		}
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
	if *mode == "training" {
		return voice.ServeOpenAITraining(ctx, ln, credential)
	}
	if route != nil {
		return voice.ServeDCSOpenAI(ctx, ln, credential, route)
	}
	if serve != nil {
		return serve(ctx, ln, credential)
	}
	return voice.Serve(ctx, ln, voice.DeterministicReply)
}

func main() {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if err := run(ctx, os.Args[1:], os.Stdout, os.Stderr, os.Getenv, voice.ServeOpenAI, voice.ServeGrok); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return
		}
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
