//go:build !unix && !windows

package memory

import "os"

func memorySingleLink(*os.File, os.FileInfo) bool { return false }

func memoryAccess(*os.File) (string, error) { return "", errMemory }
