//go:build !windows && !linux && !darwin

package externalmemory

import (
	"errors"
	"os/exec"
)

func runGitProcess(*exec.Cmd) error {
	return errors.New("external memory Git process isolation is unavailable on this platform")
}
