//go:build kiki_windows_rio_verification

package lifecycle

const (
	verificationBuild = true
	// A verification fallback must never name the installed endpoint.
	managementNamePrefix = "KikiRioVerificationLifecycle-"
)
