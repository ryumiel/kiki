package voice

import "unicode/utf8"

// relayPayloadPolicy validates and interprets module payloads after the
// shared frame, attachment and publication checks.
type RelayPayloadPolicy struct {
	DefaultActivity      string
	ValidObservation     func(any) bool
	Purpose              func(any) (string, bool)
	StructuredDescriptor func(object) (object, bool)
	Hint                 func(any, string) string
	Result               func(object, object, object) object
}

func (d RelayPayloadPolicy) structured(value object) (object, bool) {
	if !isCapabilityID(value["id"]) {
		return nil, false
	}
	if d.StructuredDescriptor != nil {
		return d.StructuredDescriptor(value)
	}
	return structuredRelayDescriptor(value)
}

// Rio validates the publication envelope and the outer argument names. The
// verified module owns the tool schema and revalidates arguments at dispatch.
func structuredRelayDescriptor(value object) (object, bool) {
	if !fields(value, "id readOnly tool", "") {
		return nil, false
	}
	_, readOnly := value["readOnly"].(bool)
	tool, ok := value["tool"].(object)
	if !readOnly || !ok || !fields(tool, "type name description parameters", "") ||
		tool["type"] != "function" || tool["name"] != value["id"] {
		return nil, false
	}
	description, ok := tool["description"].(string)
	if !ok || description == "" || utf8.RuneCountInString(description) > 512 {
		return nil, false
	}
	params, ok := tool["parameters"].(object)
	if !ok || !fields(params, "type properties required additionalProperties", "") ||
		params["type"] != "object" || params["additionalProperties"] != false {
		return nil, false
	}
	properties, ok := params["properties"].(object)
	if !ok || len(properties) > maxCapabilityArguments {
		return nil, false
	}
	for name, property := range properties {
		if _, ok := property.(object); !isCapabilityID(name) || !ok {
			return nil, false
		}
	}
	required, ok := params["required"].([]any)
	if !ok || len(required) > len(properties) {
		return nil, false
	}
	seen := make(map[string]bool, len(required))
	for _, key := range required {
		name, ok := key.(string)
		if !ok || properties[name] == nil || seen[name] {
			return nil, false
		}
		seen[name] = true
	}
	return value, true
}

type relayPayloadPolicy = RelayPayloadPolicy
