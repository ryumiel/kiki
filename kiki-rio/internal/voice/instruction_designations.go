package voice

import (
	"context"
	"encoding/json"
	"errors"
	"maps"
	"os"
	"path/filepath"
	"slices"
)

const designationSuffix = ".instruction-designations.json"

func (r *memoryRegistry) readDesignations() (instructionDesignations, error) {
	name := r.config + designationSuffix
	info, err := os.Lstat(name)
	if errors.Is(err, os.ErrNotExist) {
		return instructionDesignations{}, nil
	}
	if err != nil || !info.Mode().IsRegular() || info.Size() > 1<<20 {
		return nil, errMemory
	}
	raw, err := os.ReadFile(name)
	var saved instructionDesignations
	if err != nil || json.Unmarshal(raw, &saved) != nil || saved == nil {
		return nil, errMemory
	}
	for _, items := range saved {
		for _, d := range items {
			if !d.valid() || len(d.Target) != 64 {
				return nil, errMemory
			}
		}
	}
	return saved, nil
}

// Reuse the registration publication lock. A stale registry or a competing
// owner must not overwrite a newer exclusion set.
func (r *memoryRegistry) publishDesignations(previous, next instructionDesignations) error {
	name := r.config + designationSuffix
	err := r.commit(context.Background(), func() error {
		saved, err := r.readDesignations()
		if err != nil || !maps.EqualFunc(previous, saved, slices.Equal[[]instructionDesignation]) {
			return errMemory
		}
		if len(next) == 0 {
			return os.Remove(name)
		}
		data, err := json.Marshal(next)
		if err != nil || len(data) > 1<<20 {
			return errMemory
		}
		f, err := os.CreateTemp(filepath.Dir(name), ".instruction-designations-*")
		if err != nil {
			return err
		}
		defer os.Remove(f.Name())
		if _, err = f.Write(data); err == nil {
			err = f.Sync()
		}
		if closeErr := f.Close(); err != nil || closeErr != nil || !r.current() {
			return errMemory
		}
		return os.Rename(f.Name(), name)
	})
	if err != nil {
		return errMemory
	}
	r.designations.Store(&next)
	return nil
}
