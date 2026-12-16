package voice

import (
	"context"
	"io"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

// SourceStorage connects host commands to the existing checkout and document
// implementation until the Memory storage package takes over.
type SourceStorage struct{}

func (SourceStorage) Check(ctx context.Context, reg *sources.Registry, selected int, overlaps bool) ([][2]string, error) {
	r := memoryBindings(reg)
	src := r.Sources[selected]
	if err := r.bindSource(ctx, src); err != nil {
		return nil, err
	}
	if _, err := src.registrationTip(ctx); err != nil {
		return nil, errMemory
	}
	if overlaps {
		r.detectOverlaps()
	}
	return r.overlaps, nil
}

func (SourceStorage) InstructionTarget(ctx context.Context, reg *sources.Registry, selected int, ref sources.InstructionRef) (string, error) {
	r := memoryBindings(reg)
	src := r.Sources[selected]
	if err := r.bindSource(ctx, src); err != nil {
		return "", err
	}
	return src.instructionTarget(ref)
}

func (SourceStorage) Edit(ctx context.Context, reg *sources.Registry, selected int, op, path, expected string, in io.Reader) error {
	r := memoryBindings(reg)
	src := r.Sources[selected]
	if err := r.bindSource(ctx, src); err != nil {
		return err
	}
	return r.changeDocument(ctx, src, op, path, expected, in)
}

func (s *memorySource) writable(autonomous bool) bool {
	return !s.unavailable && s.registry != nil && s.Writable(autonomous) && (s.Kind != "primary" || s.primary != nil)
}
