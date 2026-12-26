package voice

import "encoding/json"

type realtimeToolEvent struct {
	Response struct {
		Status string `json:"status"`
		Output []struct {
			Type      string `json:"type"`
			Status    string `json:"status"`
			ID        string `json:"id"`
			CallID    string `json:"call_id"`
			Name      string `json:"name"`
			Arguments string `json:"arguments"`
		} `json:"output"`
	} `json:"response"`
}

func emptyToolArguments(arguments string) bool {
	var args object
	return json.Unmarshal([]byte(arguments), &args) == nil && args != nil && len(args) == 0
}
