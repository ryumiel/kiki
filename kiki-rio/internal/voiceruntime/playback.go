// Package voiceruntime provides provider-neutral runtime primitives.
package voiceruntime

// Playback records the evidence from the active media attachment.
type Playback struct {
	Complete, Verified       bool
	Samples, ExpectedSamples int
}

func (p Playback) FullyPlayed() bool {
	return p.Complete && p.Verified && p.Samples > 0 && p.Samples == p.ExpectedSamples
}
