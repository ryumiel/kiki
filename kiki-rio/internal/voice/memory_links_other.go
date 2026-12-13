//go:build !unix && !windows

package voice

import "os"

func memorySingleLink(*os.File, os.FileInfo) bool { return false }

func memoryFileID(file *os.File, info os.FileInfo) (string, error) { return "", errMemory }

func memoryAccess(*os.File) (string, error) { return "", errMemory }
