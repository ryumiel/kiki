package lifecycle

import (
	"context"
	"errors"
	"fmt"
	"net"
	"os"
	"runtime"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/pairing"
	"github.com/ryumiel/kiki/kiki-rio/internal/voice"
)

var ErrEnclosingJob = errors.New("Rio cannot run independently in an enclosing Windows job")
var errUnsupported = errors.New("managed local Rio requires Windows or a native macOS build with the Apple SDK")

var ErrOpenAICredential = errors.New("managed OpenAI General requires a readable private credential source in RIO_CODEX_AUTH_PATH")

const (
	EnclosingJobExitCode     = 3
	OpenAICredentialExitCode = 4
	activityOwnerLock        = "activity-owner"
)

func Run(ctx context.Context, config Config, detached, child bool, executable string, onReady func(string)) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	if config.PairingProfile != "" && !pairing.ValidProfile(config.PairingProfile) {
		return pairing.ErrInvalidProfile
	}
	if !validManagedProvider(config.Provider, config.PairingProfile) {
		return errors.New("unsupported managed General provider or pairing profile")
	}
	if config.RequiredActivity != "" && (detached || child || config.Provider != "openai" || config.PairingProfile == "") {
		return errors.New("activity-owner service requires foreground OpenAI and a pairing profile")
	}
	if config.Provider == "openai" && config.PairingProfile == "" && runtime.GOOS != "windows" {
		return errors.New("managed OpenAI General without a pairing profile is available on Windows")
	}
	n, err := newNative()
	if errors.Is(err, errUnsupported) && !detached && !child && config.Provider == "deterministic" && config.PairingProfile == "" {
		listener, err := net.Listen("tcp", config.Listen)
		if err != nil {
			return err
		}
		defer listener.Close()
		onReady(listener.Addr().String())
		return voice.Serve(ctx, listener, voice.DeterministicReply)
	}
	if err != nil {
		return err
	}
	return run(ctx, n, config, detached, child, func(config Config) (<-chan error, error) {
		args := []string{"_serve", "-listen", config.Listen, "-provider", config.Provider}
		if config.PairingProfile != "" {
			args = append(args, "-pairing-profile", config.PairingProfile)
		}
		return n.spawn(executable, args)
	}, onReady)
}

// Only Windows verification launchers retain custody until Start succeeds.
type verificationLaunch struct {
	process *os.Process
	exited  <-chan struct{}
}

func (launch *verificationLaunch) abort() error {
	if launch.process == nil {
		return nil
	}
	// Kill can race a normal exit. The original child's completed Wait
	// determines whether retirement is confirmed.
	killErr := launch.process.Kill()
	select {
	case <-launch.exited:
		return nil
	case <-time.After(messageTimeout):
		return errors.Join(errors.New("unconfirmed verification Rio did not exit"), killErr)
	}
}

// The Windows verification harness holds both processes past Integration's
// launch deadline, with the service still outside the management pipe.
func (n native) holdVerificationStart() error {
	if n.verificationLaunch == nil || os.Getenv("KIKI_RIO_TEST_HOLD_VERIFICATION_START") != "1" {
		return nil
	}
	time.Sleep(45 * time.Second)
	return errors.New("verification Start hold elapsed")
}

func (config *Config) normalizeListen() error {
	// Use one representation for equivalent endpoints, readiness and child arguments.
	address, err := net.ResolveTCPAddr("tcp", config.Listen)
	if err != nil {
		return fmt.Errorf("resolve managed Rio listen address: %w", err)
	}
	config.Listen = address.String()
	if !validTextLength(config.Listen, maxAddressLength) {
		return errors.New("managed Rio listen address cannot be reported in status")
	}
	return nil
}

func run(ctx context.Context, n native, config Config, detached, child bool, spawn func(Config) (<-chan error, error), onReady func(string)) (result error) {
	if err := ctx.Err(); err != nil {
		return err
	}
	if err := config.normalizeListen(); err != nil {
		return err
	}
	if child {
		if err := requireDetached(); err != nil {
			return err
		}
		if err := n.holdVerificationStart(); err != nil {
			return err
		}
		return serve(ctx, n, config, onReady)
	}
	startCtx, cancel := context.WithTimeout(ctx, startTimeout)
	defer cancel()
	var reserve interface{ Close() error }
	for {
		if err := startCtx.Err(); err != nil {
			return err
		}
		gate, err := n.lock("startup")
		if err == nil {
			reserve = gate
			break
		}
		if !errors.Is(err, errBusy) {
			return err
		}
		if err := waitProbe(startCtx); err != nil {
			return fmt.Errorf("local Rio startup reservation unavailable: %w", err)
		}
	}
	defer func() {
		if reserve != nil {
			reserve.Close()
		}
	}()
	if launch := n.verificationLaunch; launch != nil {
		defer func() {
			if result != nil {
				result = errors.Join(result, launch.abort())
			}
			*launch = verificationLaunch{}
		}()
	}
	spawned := false
	var done <-chan error
	for {
		s, err := inspect(startCtx, n)
		switch {
		case err == nil && s.State == "ready":
			ownerReused, err := n.activityOwnerMode()
			if err != nil {
				return err
			}
			if s.Provider != config.Provider || s.PairingProfile != config.PairingProfile ||
				ownerReused != (config.RequiredActivity != "") || (config.ListenExplicit && s.Listen != config.Listen) {
				return errors.New("running Rio has a conflicting configuration")
			}
			onReady(s.Address)
			return nil
		case err == nil, errors.Is(err, errBusy):
			// An existing instance is still starting or retiring.
		case errors.Is(err, errAbsent):
			// Probe the independent lease. A service may have won it before
			// publishing the endpoint, especially after its launcher exits.
			lease, lockErr := n.lock("lease")
			if lockErr != nil && !errors.Is(lockErr, errBusy) {
				return lockErr
			}
			if lockErr == nil {
				if err := lease.Close(); err != nil {
					return err
				}
				if !detached {
					err := serve(ctx, n, config, func(address string) {
						reserve.Close()
						reserve = nil
						onReady(address)
					})
					if !errors.Is(err, errBusy) {
						return err
					}
				} else if !spawned {
					if err := startCtx.Err(); err != nil {
						return err
					}
					if spawn == nil {
						return errors.New("detached Rio launch is unavailable")
					}
					done, err = spawn(config)
					if err != nil {
						return err
					}
					spawned = true
					if err := n.holdVerificationStart(); err != nil {
						return err
					}
				}
			}
		default:
			return fmt.Errorf("cannot verify local Rio readiness: %w", err)
		}
		select {
		case childErr := <-done:
			done = nil
			if childErr != nil {
				// A competing child may have published while this one exited.
				if _, err := inspect(startCtx, n); errors.Is(err, errAbsent) {
					lease, err := n.lock("lease")
					if err == nil {
						lease.Close()
						return fmt.Errorf("Rio service exited before publishing readiness: %w", childErr)
					}
				}
			}
		default:
		}
		if err := waitProbe(startCtx); err != nil {
			return fmt.Errorf("local Rio readiness unconfirmed: %w", err)
		}
	}
}

// Start holds the startup reservation when checking the serving instance's
// mode. Older management clients can still read v1 status and control it.
func (n native) activityOwnerMode() (bool, error) {
	lock, err := n.lock(activityOwnerLock)
	if errors.Is(err, errBusy) {
		return true, nil
	}
	if err != nil {
		return false, err
	}
	return false, lock.Close()
}

func waitProbe(ctx context.Context) error {
	delay := time.NewTimer(30 * time.Millisecond)
	defer delay.Stop()
	select {
	case <-ctx.Done():
		return ctx.Err()
	case <-delay.C:
		return nil
	}
}
