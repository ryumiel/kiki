//go:build linux || darwin

package externalmemory

import (
	"errors"
	"os"
	"os/exec"
	"syscall"
)

func runGitProcess(command *exec.Cmd) error {
	command.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	killGroup := func() error {
		err := syscall.Kill(-command.Process.Pid, syscall.SIGKILL)
		if errors.Is(err, syscall.ESRCH) {
			return os.ErrProcessDone
		}
		return err
	}
	command.Cancel = killGroup
	if err := command.Start(); err != nil {
		return err
	}
	err := command.Wait()
	if err != nil {
		_ = killGroup()
	}
	return err
}
