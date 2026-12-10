package coremodule

import (
	_ "embed"
	"encoding/json"
	"slices"
)

// Provider parameters project the existing Core context query definitions.
//
//go:embed dcs_query_tools.json
var relayQuerySchema []byte

var ReadToolDescriptors = func() []object {
	var tools []object
	if err := json.Unmarshal(relayQuerySchema, &tools); err != nil {
		panic(err)
	}
	return slices.Concat([]object{CorePublicationFlightTool}, tools)
}()
