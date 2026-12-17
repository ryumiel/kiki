package memory

import (
	"maps"
	"os"
	"slices"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

type instructionRef = sources.InstructionRef

// InstructionPolicy resolves durable designation owners and the roles
// accepted by the caller. Neither choice grants access to a document.
type InstructionPolicy struct {
	// StaticDesignations lists caller-defined requirements by owner, independent of grants.
	StaticDesignations map[string][]sources.InstructionRef
	ActivityForOwner   func(owner string) string
	AllowsRole         func(activity, role string) bool
}

// The operator binds permission to the target, independently of the
// Activity's selection. No commit is part of this approval.
func (s *Source) instructionTarget(ref instructionRef) (string, error) {
	var ids []string
	for _, path := range []string{s.Root, s.common} {
		dir, err := os.Open(path)
		if err != nil {
			return "", errMemory
		}
		id, err := sources.FileID(dir)
		dir.Close()
		if err != nil {
			return "", errMemory
		}
		ids = append(ids, id)
	}
	if !s.rootBound() || !s.checkoutBound() {
		return "", errMemory
	}
	return Digest(s.ID, s.configuredRoot, s.Branch, s.Activity, ref.Path, ref.Role, ids[0], ids[1]), nil
}

func (r *Registry) InstructionSource(activity string, ref instructionRef) (*Source, string) {
	src, target := r.instructionBinding(activity, ref)
	if src == nil || !src.permits(ref.Path) || !slices.Contains(src.InstructionTargets, target) {
		return nil, ""
	}
	return src, target
}

// A previously admitted designation survives removal of its use grant.
func (r *Registry) instructionBinding(activity string, ref instructionRef) (*Source, string) {
	if !ref.Valid() || r.allowsRole == nil || !r.allowsRole(activity, ref.Role) {
		return nil, ""
	}
	for _, s := range r.Sources {
		if s.ID != ref.Source || s.Kind != "git" || s.Activity != activity || insideFeedback(s.Root) || !s.rootBound() || !s.checkoutBound() {
			continue
		}
		for _, other := range r.Sources {
			if other.Kind != "primary" || other.Branch != s.Branch {
				continue
			}
			root, _ := os.Stat(other.configuredRoot)
			if root != nil && os.SameFile(root, s.identity) || other.commonInfo != nil && os.SameFile(other.commonInfo, s.commonInfo) {
				return nil, ""
			}
		}
		target, err := s.instructionTarget(ref)
		if err == nil {
			return s, target
		}
	}
	return nil, ""
}

type instructionDesignation struct {
	instructionRef
	Target string `json:"target"`
}
type instructionDesignations map[string][]instructionDesignation

// Exclusion data is never consulted by the loader to grant access.
func (r *Registry) designate(activity string, refs []instructionRef) error {
	return r.DesignateFor(activity, activity, refs)
}

func (r *Registry) DesignateFor(owner, activity string, refs []instructionRef) error {
	if r == nil {
		return nil
	}
	current := instructionDesignations{}
	if old := r.designations.Load(); old != nil {
		current = *old
	}
	next := maps.Clone(current)
	var admitted []instructionDesignation
	for _, ref := range refs {
		s, target := r.InstructionSource(activity, ref)
		if s == nil {
			for _, d := range current[owner] {
				if d.instructionRef == ref && r.retainedDesignation(activity, d) && !slices.Contains(admitted, d) {
					admitted = append(admitted, d)
				}
			}
			continue
		}
		d := instructionDesignation{ref, target}
		if (s.AllowInstructions || slices.Contains(current[owner], d)) && !slices.Contains(admitted, d) {
			admitted = append(admitted, d)
		}
	}
	if slices.Equal(current[owner], admitted) {
		return nil
	}
	if len(admitted) == 0 {
		delete(next, owner)
	} else {
		next[owner] = admitted
	}
	return r.publishDesignations(current, next)
}

func (r *Registry) retainedDesignation(activity string, d instructionDesignation) bool {
	if src, target := r.instructionBinding(activity, d.instructionRef); src != nil {
		return target == d.Target
	}
	for _, s := range r.Sources {
		if s.ID == d.Source && s.Kind == "git" && s.Activity == activity && !s.readable() {
			return true
		}
	}
	return false
}

func (r *Registry) restoreDesignations(policy InstructionPolicy) error {
	if policy.ActivityForOwner == nil || policy.AllowsRole == nil {
		return errMemory
	}
	r.allowsRole = policy.AllowsRole
	saved, err := r.readDesignations()
	if err != nil {
		return err
	}
	next := instructionDesignations{}
	for owner, items := range saved {
		activity := policy.ActivityForOwner(owner)
		for _, d := range items {
			if owner == "" && !slices.Contains(r.GeneralInstructions, d.instructionRef) {
				continue
			}
			if r.retainedDesignation(activity, d) {
				next[owner] = append(next[owner], d)
			}
		}
	}
	if !maps.EqualFunc(saved, next, slices.Equal[[]instructionDesignation]) {
		if err := r.publishDesignations(saved, next); err != nil {
			return err
		}
	} else {
		r.designations.Store(&next)
	}
	if err := r.designate("", r.GeneralInstructions); err != nil {
		return err
	}
	for owner, refs := range policy.StaticDesignations {
		if err := r.DesignateFor(owner, policy.ActivityForOwner(owner), refs); err != nil {
			return err
		}
	}
	return nil
}

func (r *Registry) Excluded(source, path string) bool {
	if all := r.designations.Load(); all != nil {
		for _, refs := range *all {
			for _, ref := range refs {
				if ref.Source == source && ref.Path == path {
					return true
				}
			}
		}
	}
	return false
}
func (s *Source) excluded(path string) bool {
	return s.registry != nil && s.registry.Excluded(s.ID, path)
}

// PermitsInstruction checks a witnessed registration, even after a reload
// superseded it. A transient read failure is not proof of revocation.
func (r *Registry) PermitsInstruction(activity string, ref instructionRef) bool {
	src, target := r.instructionBinding(activity, ref)
	return src != nil && !src.Disabled && !src.unavailable && src.AllowInstructions && slices.Contains(src.InstructionTargets, target)
}
