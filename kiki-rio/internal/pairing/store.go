// Package pairing owns Rio's private persisted pairing state.
package pairing

import (
	"crypto/subtle"
	"errors"
	"maps"
	"math"
	"sync"
	"time"
)

const codeLifetime = 5 * time.Minute

var (
	errRejected           = errors.New("pairing request rejected")
	errCommitNotApplied   = errors.New("pairing state commit was not applied")
	errCommitUnknown      = errors.New("pairing state commit is uncertain")
	errInvalidSnapshot    = errors.New("invalid pairing snapshot")
	errUnexpectedSnapshot = errors.New("unexpected pairing snapshot")
)

// A verifier is opaque to this package. The future enrollment boundary must
// derive it from verified protocol input and keep raw credentials outside it.
type verifier [32]byte

type challenge struct {
	Verifier  verifier
	ExpiresAt time.Time
}

type installation struct {
	DeviceName string
	AppName    string
	Verifier   verifier
}

type snapshot struct {
	Sequence      uint64
	Active        *challenge
	Installations map[string]installation
}

func (s snapshot) valid() bool {
	if s.Installations == nil || uint64(len(s.Installations)) > s.Sequence {
		return false
	}
	if s.Active != nil && (uint64(len(s.Installations)) == s.Sequence || s.Active.ExpiresAt.IsZero() || s.Active.Verifier == (verifier{})) {
		return false
	}
	for id, record := range s.Installations {
		if !validInstallation(id, record) {
			return false
		}
	}
	return true
}

func validInstallation(id string, record installation) bool {
	return id != "" && record.DeviceName != "" && record.AppName != "" && record.Verifier != (verifier{})
}

func (s snapshot) equal(other snapshot) bool {
	if s.Sequence != other.Sequence || !maps.Equal(s.Installations, other.Installations) {
		return false
	}
	if s.Active == nil || other.Active == nil {
		return s.Active == nil && other.Active == nil
	}
	return s.Active.Verifier == other.Active.Verifier && s.Active.ExpiresAt.Equal(other.Active.ExpiresAt)
}

// A backend compares the whole previous snapshot and writes the replacement
// in one transaction. It calls check after staging the write and before the
// transaction can commit. An error from check rolls the write back.
type snapshotBackend interface {
	load() (snapshot, error)
	commit(previous, next snapshot, check func() error) error
}

type store struct {
	mu      sync.Mutex
	backend snapshotBackend
	now     func() time.Time
	state   snapshot
	pending *snapshot
}

func openStore(backend snapshotBackend, now func() time.Time) (*store, error) {
	state, err := backend.load()
	if err != nil {
		return nil, err
	}
	if !state.valid() {
		return nil, errInvalidSnapshot
	}
	return &store{backend: backend, now: now, state: state}, nil
}

func (s *store) issue(proof verifier) (uint64, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.pending != nil {
		return 0, errCommitUnknown
	}
	if proof == (verifier{}) || s.state.Sequence == math.MaxUint64 {
		return 0, errRejected
	}
	next := s.state
	next.Sequence++
	next.Active = &challenge{Verifier: proof, ExpiresAt: s.now().UTC().Add(codeLifetime)}
	if err := s.commit(next, nil); err != nil {
		return 0, err
	}
	return next.Sequence, nil
}

func (s *store) redeem(sequence uint64, proof verifier, id string, record installation) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.pending != nil {
		return errCommitUnknown
	}
	active := s.state.Active
	if active == nil || sequence != s.state.Sequence ||
		subtle.ConstantTimeCompare(proof[:], active.Verifier[:]) != 1 ||
		!validInstallation(id, record) {
		return errRejected
	}
	if _, exists := s.state.Installations[id]; exists {
		return errRejected
	}
	if !s.now().Before(active.ExpiresAt) {
		return errRejected
	}
	next := s.state
	next.Installations = maps.Clone(s.state.Installations)
	next.Installations[id] = record
	next.Active = nil
	return s.commit(next, func() error {
		if !s.now().Before(active.ExpiresAt) {
			return errRejected
		}
		return nil
	})
}

func (s *store) revoke(id string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.pending != nil {
		return errCommitUnknown
	}
	if _, exists := s.state.Installations[id]; !exists {
		return errRejected
	}
	next := s.state
	next.Installations = maps.Clone(s.state.Installations)
	delete(next.Installations, id)
	return s.commit(next, nil)
}

func (s *store) commit(next snapshot, check func() error) error {
	err := s.backend.commit(s.state, next, check)
	switch {
	case err == nil:
		s.state = next
	case errors.Is(err, errCommitUnknown):
		s.pending = &next
	case !errors.Is(err, errCommitNotApplied) && !errors.Is(err, errRejected):
		s.pending = &next
		return errors.Join(errCommitUnknown, err)
	}
	return err
}

// reopen rebinds the store to a freshly opened handle for the same authoritative
// DB. The pairing snapshot must match the accepted state or an uncertain write.
// The old handle must be closed before calling this method.
func (s *store) reopen(backend snapshotBackend) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	state, err := backend.load()
	if err != nil {
		return err
	}
	if !state.valid() {
		return errInvalidSnapshot
	}
	if !state.equal(s.state) && (s.pending == nil || !state.equal(*s.pending)) {
		return errUnexpectedSnapshot
	}
	s.backend, s.state, s.pending = backend, state, nil
	return nil
}
