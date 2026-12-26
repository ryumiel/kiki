package voice

import "github.com/ryumiel/kiki/kiki-rio/internal/calls"

// The immutable turn catalog owns the alias and original publication.
// Model arguments cannot select a descriptor or grant read access.
func (t *dcsTurn) published(name string) *publishedTool {
	if t == nil || t.catalog == nil {
		return nil
	}
	return t.catalog.byName[name]
}

func (t *dcsTurn) readOnly(name string) bool {
	if entry := t.published(name); entry != nil {
		return entry.descriptor["readOnly"] == true
	}
	return false
}

func (t *dcsTurn) reservesOutcome(c *calls.Call) bool {
	if entry := t.published(c.Name); entry != nil {
		return !t.readOnly(c.Name) && !entry.readContinuation
	}
	return false
}
