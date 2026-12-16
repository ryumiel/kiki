package coremodule

import (
	"encoding/json"
	"os"
	"reflect"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/corewire"
)

func TestQueryClockExamples(t *testing.T) {
	raw, err := os.ReadFile("../../../test-data/core-query-clock.json")
	if err != nil {
		t.Fatal(err)
	}
	var rows []struct{ Result object }
	if err = json.Unmarshal(raw, &rows); err != nil || len(rows) != 8 {
		t.Fatal(err, len(rows))
	}
	descriptor := object{"id": "query_mission_time", "purpose": "mission_time", "readOnly": true}
	for _, row := range rows {
		if got := ProjectRelayResult(descriptor, object{}, row.Result); !reflect.DeepEqual(got, row.Result) {
			t.Fatalf("projected %v as %v", row.Result, got)
		}
	}
	alias := object{"id": "provider_tool_1", "purpose": "mission_time", "readOnly": true}
	if got := ProjectRelayResult(alias, object{}, rows[0].Result); !reflect.DeepEqual(got, rows[0].Result) {
		t.Fatal(got)
	}
	for _, bad := range []object{
		{"status": "current", "display": "12:00:00"},
		{"status": "partial", "data": object{}},
		{"status": "current", "data": object{"elapsed": 0.0}},
		{"status": "stale", "data": object{"elapsed": 0.0}},
		{"status": "unavailable", "data": object{}, "extra": false},
		{"status": "partial", "data": object{"local": "24:00:00"}},
		{"status": "partial", "data": object{"zulu_date": "2025-02-29"}},
		{"status": "partial", "data": object{"elapsed": -1.0}},
		{"status": "partial", "data": object{"elapsed": "1"}},
		{"status": "partial", "data": object{"elapsed_ms": 1000.0}},
	} {
		if corewire.ValidQueryResult(alias, bad) || corewire.ValidQueryResult(descriptor, bad) || ProjectRelayResult(descriptor, object{}, bad) != nil {
			t.Fatalf("accepted invalid clock %v", bad)
		}
	}
}
