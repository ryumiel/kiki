package voice

import "golang.org/x/sys/windows"

// MoveFileEx uses write-through publication on Windows.
func syncFeedbackDirectory(string) error { return nil }

func publishFeedback(src, dst string) error {
	from, err := windows.UTF16PtrFromString(src)
	if err != nil {
		return err
	}
	to, err := windows.UTF16PtrFromString(dst)
	if err != nil {
		return err
	}
	return windows.MoveFileEx(from, to, windows.MOVEFILE_WRITE_THROUGH)
}
