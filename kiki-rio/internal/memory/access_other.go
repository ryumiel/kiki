//go:build unix && !darwin && !linux

package memory

import "os"

func memoryAccessACL(*os.File) (string, error) { return "", errMemory }
