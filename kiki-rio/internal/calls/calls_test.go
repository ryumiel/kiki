package calls

import (
	"encoding/json"
	"testing"
)

func TestOriginalRequestOwnsResult(t *testing.T) {
	r := NewRegistry("op", 3)
	first, second := &Call{ItemID: "item", CallID: "same"}, &Call{ItemID: "item", CallID: "same"}
	if !r.Register(1, "response", first, false) || !r.Register(2, "response", second, false) {
		t.Fatal("new request could not reuse native IDs")
	}
	if first.ID() == second.ID() || first.Matches("op", 2, "response") || second.Matches("other", 2, "response") {
		t.Fatal("request identity crossed generations or operations")
	}
	for _, call := range []*Call{second, first} {
		if got, ok := r.Lookup(call.ID().Generation, call.Native()); !ok || got != call.ID() {
			t.Fatalf("lost original call %v", call.ID())
		}
	}
	replay := &Call{CallID: "same", ItemID: "other"}
	if r.Register(1, "next", replay, false) || r.Register(1, "response", replay, true) || !r.Register(1, "next", replay, true) {
		t.Fatal("only an owned read can replay in a later response")
	}
	if r.Register(3, "new", &Call{CallID: "new"}, false) {
		t.Fatal("operation bound exceeded")
	}
}

func TestModelCannotSupplyRioIdentity(t *testing.T) {
	var call Call
	if err := json.Unmarshal([]byte(`{"call_id":"x","id":"i","origin":{"operation":"fake"},"readOnly":true,"arguments":"{}"}`), &call); err != nil {
		t.Fatal(err)
	}
	if call.ID() != (ID{}) || call.Matches("fake", 0, "") {
		t.Fatal("model supplied Rio identity")
	}
	r := NewRegistry("op", 1)
	if !r.Register(1, "r", &call, false) {
		t.Fatal("valid proposal rejected")
	}
	call.CallID = "replacement"
	if call.Native().Call != "x" {
		t.Fatal("result was redirected")
	}
}
