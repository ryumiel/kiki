package main

import (
	"encoding/json"
	"errors"
	"flag"
	"io"
	"os"

	"github.com/ryumiel/kiki/kiki-rio/internal/externalmemory"
)

const memoryConfigSetting = "KIKI_RIO_MEMORY_CONFIG"

func runMemory(args []string, stdout, stderr io.Writer, filename string) error {
	if len(args) == 0 {
		return errors.New("usage: kiki-rio memory status [ID] | observations | submit [flags] | retry ID | release RESERVATION | restore FILE")
	}
	if filename == "" {
		return errors.New("set KIKI_RIO_MEMORY_CONFIG to the private external memory configuration")
	}
	config, err := externalmemory.LoadConfig(filename)
	if err != nil {
		return err
	}
	switch args[0] {
	case "release", "restore":
		if len(args) != 2 {
			return errors.New("usage: kiki-rio memory release RESERVATION | restore FILE")
		}
		file, err := os.Open(args[1])
		if err != nil {
			return err
		}
		defer file.Close()
		if args[0] == "release" {
			return config.Release(file, stdout)
		}
		return config.Restore(file)
	case "status":
		if len(args) > 2 {
			return errors.New("usage: kiki-rio memory status [ID]")
		}
		var id string
		if len(args) == 2 {
			id = args[1]
		}
		status, err := config.Status(id)
		if err != nil {
			return err
		}
		return json.NewEncoder(stdout).Encode(status)
	case "observations":
		if len(args) != 1 {
			return errors.New("usage: kiki-rio memory observations")
		}
		observations, err := config.Observations()
		if err != nil {
			return err
		}
		return json.NewEncoder(stdout).Encode(observations)
	case "submit":
		var candidate externalmemory.Candidate
		flags := flag.NewFlagSet("kiki-rio memory submit", flag.ContinueOnError)
		flags.SetOutput(stderr)
		flags.StringVar(&candidate.ID, "id", "", "stable candidate ID")
		flags.StringVar(&candidate.Base, "base", "", "full observed Git commit")
		flags.StringVar(&candidate.Source, "source", "", "turn ID from memory observations")
		flags.StringVar(&candidate.Issue, "issue", "", "development GitHub issue URL")
		detail := flags.String("detail", "", "reply detail (brief or detailed)")
		if err := flags.Parse(args[1:]); err != nil {
			return err
		}
		if flags.NArg() != 0 {
			return errors.New("unexpected candidate arguments")
		}
		candidate.Detail = externalmemory.Detail(*detail)
		return config.Submit(candidate)
	case "retry":
		if len(args) != 2 {
			return errors.New("usage: kiki-rio memory retry ID")
		}
		return config.Retry(args[1])
	default:
		return errors.New("supported memory commands: status, observations, submit, retry, release, restore")
	}
}
