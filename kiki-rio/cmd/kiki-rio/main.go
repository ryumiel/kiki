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
)

func run() error {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	args := os.Args[1:]
	command := ""
	if len(args) != 0 {
		switch args[0] {
		case "status", "stop", "start", "_serve":
			command, args = args[0], args[1:]
		}
	}
	switch command {
	case "status", "stop":
		if len(args) != 0 {
			return fmt.Errorf("%s takes no arguments", command)
		}
		if command == "status" {
			status, err := lifecycle.Inspect(ctx)
			if err != nil {
				return err
			}
			return json.NewEncoder(os.Stdout).Encode(status)
		}
		confirmed := false
		err := lifecycle.Stop(ctx, func(confirmation context.Context, status lifecycle.Status) (bool, error) {
			fmt.Println(status.Impact)
			if len(*status.Clients) == 0 {
				fmt.Println("Connected clients: none")
			} else {
				fmt.Println("Connected clients:")
				for _, client := range *status.Clients {
					fmt.Printf("  %s (%s)\n", client.Label, client.ID)
				}
			}
			fmt.Print("Stop this Rio instance? [y/N] ")
			var err error
			confirmed, err = readConfirmation(confirmation, os.Stdin)
			return confirmed, err
		})
		if err == nil && confirmed {
			fmt.Println("Rio stopped.")
		}
		return err
	}

	flags := flag.NewFlagSet("kiki-rio", flag.ContinueOnError)
	address := flags.String("listen", "127.0.0.1:0", "loopback TCP address")
	provider := flags.String("provider", "deterministic", "test provider")
	if err := flags.Parse(args); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return nil
		}
		return err
	}
	if flags.NArg() != 0 {
		return errors.New("unexpected arguments")
	}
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
	executable, err := os.Executable()
	if err != nil {
		return err
	}
	listenExplicit := false
	flags.Visit(func(f *flag.Flag) { listenExplicit = listenExplicit || f.Name == "listen" })
	config := lifecycle.Config{Listen: *address, Provider: *provider, ListenExplicit: listenExplicit}
	childArgs := []string{"_serve", "-listen", *address, "-provider", *provider}
	return lifecycle.Run(ctx, config, command == "start", command == "_serve", executable, childArgs, func(addr string) {
		fmt.Printf("Kiki Rio v3 listening on %s\n", addr)
	})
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
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		if errors.Is(err, lifecycle.ErrEnclosingJob) {
			os.Exit(lifecycle.EnclosingJobExitCode)
		}
		os.Exit(1)
	}
}
