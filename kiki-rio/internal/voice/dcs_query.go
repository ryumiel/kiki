package voice

import (
	_ "embed"
	"encoding/json"
	"slices"
)

// Provider parameters project the existing Core context query definitions.
//
//go:embed dcs_query_tools.json
var dcsQueryToolJSON []byte

var ownedDCSReadTools = func() []object {
	var tools []object
	if err := json.Unmarshal(dcsQueryToolJSON, &tools); err != nil {
		panic(err)
	}
	return slices.Concat([]object{corePublicationFlightTool}, tools)
}()
