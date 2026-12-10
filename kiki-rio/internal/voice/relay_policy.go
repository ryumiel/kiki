package voice

// relayPayloadPolicy validates and interprets module payloads after the
// shared frame, attachment and publication checks.
type relayPayloadPolicy struct {
	validObservation     func(any) bool
	purpose              func(any) (string, bool)
	structuredDescriptor func(object) (object, bool)
	hint                 func(any, string) string
	result               func(object, object, object) object
}

func (d relayPayloadPolicy) structured(value object) (object, bool) {
	if d.structuredDescriptor == nil || !isCapabilityID(value["id"]) {
		return nil, false
	}
	return d.structuredDescriptor(value)
}
