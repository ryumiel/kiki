package conversation

import "testing"

type binding struct{ lifetime chan struct{} }

func (b binding) Enrollment() <-chan struct{} { return b.lifetime }

type record struct {
	id  string
	seq uint64
}

func (record) WireBytes() int { return 1 }

func TestSessionWithoutMedia(t *testing.T) {
	var log Log[record]
	var activity Selection[binding]
	build := func(id string, seq uint64) record { return record{id, seq} }
	if _, ok := log.Append(build); ok {
		t.Fatal("admitted before open")
	}
	log.Open()
	id := log.ID()
	owner := binding{make(chan struct{})}
	if id == "" || !activity.Start("tour", owner) {
		t.Fatal("failed to open and select")
	}
	first, ok := log.Append(build)
	if !ok || first != (record{id, 1}) {
		t.Fatal(first)
	}
	cutoff := log.Snapshot()
	log.Open()
	log.Append(build)
	if log.ID() != id || len(cutoff) != 1 || len(log.Snapshot()) != 2 || activity.ID != "tour" || activity.Revision != 1 {
		t.Fatal("reopening changed the session or queued recovery")
	}
	if activity.End("other") || !activity.End("tour") || activity.Revision != 2 {
		t.Fatal("wrong end transition")
	}
	replacement := binding{make(chan struct{})}
	if !activity.Start("tour", replacement) || activity.Revoke(owner.lifetime) || activity.Core != replacement || activity.Revision != 3 {
		t.Fatal("replacement inherited a stale transition")
	}
	if !activity.Revoke(replacement.lifetime) || activity.ID != "" {
		t.Fatal("current revocation ignored")
	}
	log.Restart()
	if log.ID() == id || log.Sequence() != 3 || len(log.Snapshot()) != 0 || cutoff[0] != first {
		t.Fatal("restart corrupted history")
	}
}
