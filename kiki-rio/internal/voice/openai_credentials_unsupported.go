//go:build !windows && !darwin

package voice

import "context"

func readPlatformPersonalSource(context.Context, string) (string, error) {
	return "", errPersonalSource
}
