//go:build !unix && !windows

package sources

import "os"

func memoryFileID(file *os.File, info os.FileInfo) (string, error) { return "", ErrInvalid }
