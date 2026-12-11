//go:build !windows && !darwin

package voice

import "context"

const personalSourceSupported = false

func readPlatformPersonalSource(context.Context, string) (string, error) {
	return "", errPersonalSource
}
