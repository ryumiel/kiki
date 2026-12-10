package coremodule

import (
	"context"
	"errors"
	"net/http"
	"time"
)

// The binding is returned verbatim to Core. No value supplied by a provider
// participates in the selection of the current mission or player.
type Catalog struct {
	Binding map[string]any   `json:"binding"`
	Tools   []map[string]any `json:"tools"`
}

type Binding struct {
	Instance string  `json:"core_instance_id"`
	Mission  *string `json:"mission_id"`
	Revision uint64  `json:"player_revision"`
	Sequence uint64  `json:"generation"`
}

func LoadCatalog(ctx context.Context, read func(context.Context, string, map[string]any, int64, any) error, baseline Binding) (*Catalog, error) {
	var catalog Catalog
	for attempt := 0; ; attempt++ {
		err := read(ctx, "/v1/tools", nil, 128<<10, &catalog)
		if err == nil {
			break
		}
		if !errors.Is(err, HTTPStatus(http.StatusServiceUnavailable)) || attempt == 2 {
			return nil, err
		}
		select {
		case <-ctx.Done():
			return nil, ctx.Err()
		case <-time.After(10 * time.Millisecond):
		}
	}
	mission, ok := catalog.Binding["mission"].(map[string]any)
	if !ok || catalog.Binding["instance"] != baseline.Instance ||
		baseline.Mission == nil || mission["mission"] != *baseline.Mission ||
		mission["generation"] != float64(baseline.Sequence) ||
		mission["player_revision"] != float64(baseline.Revision) {
		return nil, errors.New("Core tool catalog binding changed")
	}
	names := make(map[string]bool, len(catalog.Tools))
	for _, entry := range catalog.Tools {
		name, valid := entry["id"].(string)
		_, readOnly := entry["readOnly"].(bool)
		tool, hasTool := entry["tool"].(map[string]any)
		if !valid || name == "" || !readOnly || !hasTool || tool["name"] != name || names[name] {
			return nil, errors.New("invalid Core tool catalog")
		}
		names[name] = true
	}
	return &catalog, nil
}

func (c *Catalog) Descriptor(name string) map[string]any {
	for _, entry := range c.Tools {
		if entry["id"] == name {
			return entry
		}
	}
	return nil
}

func (c *Catalog) AvailableTools(readOnly bool) []map[string]any {
	tools := []map[string]any{}
	for _, entry := range c.Tools {
		if readOnly && entry["readOnly"] != true {
			continue
		}
		tool, _ := entry["tool"].(map[string]any)
		tools = append(tools, tool)
	}
	return tools
}

// Rejection classifies an explicit Core refusal. Transport loss is handled
// separately as unknown for an authorized write that may have reached Core.
func Rejection(err error) string {
	switch {
	case errors.Is(err, HTTPStatus(http.StatusConflict)):
		var response HTTPError
		if errors.As(err, &response) && response.Code == "TOOL_REJECTED" {
			return "tool_rejected"
		}
		return "context_changed"
	case errors.Is(err, HTTPStatus(http.StatusBadRequest)):
		return "invalid_arguments"
	case errors.Is(err, HTTPStatus(http.StatusUnauthorized)),
		errors.Is(err, HTTPStatus(http.StatusForbidden)),
		errors.Is(err, HTTPStatus(http.StatusNotFound)):
		return "core_authority_unavailable"
	}
	return ""
}
