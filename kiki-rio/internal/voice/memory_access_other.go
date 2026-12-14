//go:build unix && !darwin && !linux

package voice

import "os"

func memoryAccessACL(*os.File) (string, error) { return "", errMemory }
