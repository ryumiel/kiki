package main

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"net"
	"os"
	"os/signal"
	"syscall"

	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

func run() error {
	address := flag.String("listen", "127.0.0.1:0", "loopback TCP address")
	provider := flag.String("provider", "deterministic", "test provider")
	flag.Parse()
	if *provider != "deterministic" {
		return errors.New("supported provider: deterministic")
	}
	host, _, err := net.SplitHostPort(*address)
	if err != nil {
		return err
	}
	if !net.ParseIP(host).IsLoopback() {
		return errors.New("listen address must use a loopback IP")
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	ln, err := net.Listen("tcp", *address)
	if err != nil {
		return err
	}
	fmt.Printf("Kiki Rio v3 listening on %s\n", ln.Addr())
	return voice.Serve(ctx, ln, voice.DeterministicReply)
}
func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
