//go:build !unix && !windows

package voice

import "os"

func memorySingleLink(*os.File, os.FileInfo) bool { return false }
