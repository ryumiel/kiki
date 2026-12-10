package voice

// relayPayloadPolicy validates and interprets module payloads after the
// shared frame, attachment and publication checks.
type RelayPayloadPolicy struct {
	ValidObservation     func(any) bool
	Purpose              func(any) (string, bool)
	StructuredDescriptor func(object) (object, bool)
	Hint                 func(any, string) string
	Result               func(object, object, object) object
}

func (d RelayPayloadPolicy) structured(value object) (object, bool) {
	if d.StructuredDescriptor == nil || !isCapabilityID(value["id"]) {
		return nil, false
	}
	return d.StructuredDescriptor(value)
}

type relayPayloadPolicy = RelayPayloadPolicy
