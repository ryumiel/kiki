package conversation

// Selection binds one Activity to its original owner lifetime. A client
// Activity uses a zero Core and has a separate activation transition.
type Selection[B interface{ Enrollment() <-chan struct{} }] struct {
	ID       string
	Core     B
	Revision uint64
}

func (s *Selection[B]) Start(id string, core B) bool {
	if id == "" || s.ID != "" {
		return false
	}
	s.ID, s.Core = id, core
	s.Revision++
	return true
}

func (s *Selection[B]) End(id string) bool {
	if id == "" || s.ID != id {
		return false
	}
	*s = Selection[B]{Revision: s.Revision + 1}
	return true
}

func (s *Selection[B]) Revoke(enrollment <-chan struct{}) bool {
	return enrollment != nil && s.Core.Enrollment() == enrollment && s.End(s.ID)
}

func (s Selection[B]) HasCore() bool { return s.Core.Enrollment() != nil }

// Activate fences requests admitted before a selected client started.
func (s *Selection[B]) Activate(id string) bool {
	if id == "" || s.ID != id || s.HasCore() {
		return false
	}
	s.Revision++
	return true
}
