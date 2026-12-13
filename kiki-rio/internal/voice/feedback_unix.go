//go:build !windows

package voice

import (
	"os"
)

func publishFeedback(src, dst string) error {
	if err := os.Link(src, dst); err != nil {
		return err
	}
	return nil
}
func syncFeedbackDirectory(dir string) error {
	d, err := os.Open(dir)
	if err != nil {
		return err
	}
	defer d.Close()
	return d.Sync()
}
