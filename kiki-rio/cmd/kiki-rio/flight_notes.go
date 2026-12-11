package main

import (
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"

	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
)

func runFlightNotes(args []string, stdout, stderr io.Writer) error {
	if len(args) == 0 {
		return errors.New("use flight-notes export, import-rollback, inspect or activate-rollback")
	}
	flags := flag.NewFlagSet("flight-notes "+args[0], flag.ContinueOnError)
	flags.SetOutput(stderr)
	dir := flags.String("dir", "", "legacy pilot profile directory (default: OS config/Kiki/Rio)")
	file := flags.String("file", "", "portable flight note transfer file")
	target := flags.String("target", "", "destination Integration profile identity (export)")
	receipt := flags.String("sha256", "", "verified receipt (activate-rollback)")
	if err := flags.Parse(args[1:]); err != nil {
		return err
	}
	if flags.NArg() != 0 {
		return errors.New("unexpected flight-notes arguments")
	}
	store := coremodule.FlightNoteStore{Dir: *dir}
	switch args[0] {
	case "export":
		if *file == "" || *target == "" || *receipt != "" {
			return errors.New("export requires --file and --target")
		}
		raw, err := store.RetireAndExport(*target)
		if err != nil {
			return err
		}
		if err = writeFlightNoteExport(*file, raw); err != nil {
			return fmt.Errorf("legacy writer is retired; repeat the export to the same target: %w", err)
		}
		fmt.Fprintln(stdout, "Legacy writer retired. Transfer exported.")
	case "import-rollback":
		if *file == "" || *target != "" || *receipt != "" {
			return errors.New("import-rollback requires --file and reads the target from the transfer")
		}
		input, err := os.Open(*file)
		if err != nil {
			return err
		}
		defer input.Close()
		raw, err := coremodule.ReadFlightNoteExport(input)
		if err != nil {
			return err
		}
		owner, err := store.ImportRollback(raw)
		if err != nil {
			return err
		}
		fmt.Fprintf(stdout, "Rollback staged at epoch %d. Verified SHA-256 %s.\n", owner.Epoch, owner.Imported)
	case "inspect":
		if *file != "" || *target != "" || *receipt != "" {
			return errors.New("inspect accepts only --dir")
		}
		report, err := store.Inspect()
		if err != nil {
			return err
		}
		return json.NewEncoder(stdout).Encode(report)
	case "activate-rollback":
		if *file != "" || *target != "" || *receipt == "" {
			return errors.New("activate-rollback requires --sha256")
		}
		if err := store.ActivateRollback(*receipt); err != nil {
			return err
		}
		fmt.Fprintln(stdout, "Legacy writer enabled.")
	default:
		return errors.New("use flight-notes export, import-rollback, inspect or activate-rollback")
	}
	return nil
}

func writeFlightNoteExport(path string, raw []byte) error {
	output, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
	if err != nil {
		return err
	}
	if _, err = output.Write(raw); err != nil {
		output.Close()
		return err
	}
	if err = output.Sync(); err != nil {
		output.Close()
		return err
	}
	return output.Close()
}
