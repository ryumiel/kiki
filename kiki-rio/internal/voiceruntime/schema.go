package voiceruntime

import (
	"slices"
	"strings"
)

// Fields enforces a closed object schema with required and optional keys.
func Fields(m map[string]any, required, optional string) bool {
	for _, k := range strings.Fields(required) {
		if _, ok := m[k]; !ok {
			return false
		}
	}
	allowed := strings.Fields(required + " " + optional)
	for key := range m {
		if !slices.Contains(allowed, key) {
			return false
		}
	}
	return true
}

// FunctionDescriptor describes a function with closed named arguments.
func FunctionDescriptor(name, description string, properties map[string]any, required ...string) map[string]any {
	if required == nil {
		required = []string{}
	}
	return map[string]any{"type": "function", "name": name, "description": description, "parameters": map[string]any{
		"type": "object", "properties": properties, "required": required, "additionalProperties": false,
	}}
}
