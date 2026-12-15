// Package calls correlates model proposals with Rio work. It has no knowledge
// of tool catalogs, execution authority, or provider transports.
package calls

// ID is scoped to one Rio operation and response generation.
type ID struct {
	Operation  string
	Generation uint64
	Sequence   int
}

type Native struct {
	Response, Item, Call string
}

// Call carries only common data. The reader assigns its identity before
// handing it to the event loop. Model JSON cannot provide that identity.
type Call struct {
	ItemID    string `json:"id"`
	Name      string `json:"name"`
	CallID    string `json:"call_id"`
	Arguments string `json:"arguments"`
	origin    *origin
}

// The reader publishes immutable records. Late workers never consult the
// reader's mutable index or the current generation to recover result IDs.
type origin struct {
	id     ID
	native Native
}

func (c Call) ID() ID {
	if c.origin == nil {
		return ID{}
	}
	return c.origin.id
}

func (c Call) Native() Native {
	if c.origin == nil {
		return Native{Item: c.ItemID, Call: c.CallID}
	}
	return c.origin.native
}

func (c Call) Matches(operation string, generation uint64, response string) bool {
	return c.origin != nil && c.origin.id.Operation == operation && c.origin.id.Generation == generation && c.origin.native.Response == response
}

// Registry belongs to one operation's reader. Native call IDs index the
// original records, including older generations for unscoped replay checks.
type Registry struct {
	operation    string
	limit, count int
	byCall       map[string][]*origin
}

func NewRegistry(operation string, limit int) *Registry {
	return &Registry{operation: operation, limit: limit, byCall: make(map[string][]*origin)}
}

func (r *Registry) Seen(native string) bool { return len(r.byCall[native]) != 0 }

// SeenItem distinguishes a late argument packet from a new proposal whose
// item must still be confirmed by the current terminal response.
func (r *Registry) SeenItem(call, item string) bool {
	for _, record := range r.byCall[call] {
		if record.native.Item == item {
			return true
		}
	}
	return false
}

func (r *Registry) Lookup(generation uint64, native Native) (ID, bool) {
	for _, record := range r.byCall[native.Call] {
		if record.id.Generation == generation && record.native == native {
			return record.id, true
		}
	}
	return ID{}, false
}

// Within one generation only an owned read can reuse an ID, and only
// in a different response. The caller validates that read against its target.
func (r *Registry) Register(generation uint64, response string, c *Call, ownedRead bool) bool {
	if c == nil || c.CallID == "" || c.origin != nil || r.count >= r.limit {
		return false
	}
	previous := r.byCall[c.CallID]
	for _, record := range previous {
		if record.id.Generation == generation && (!ownedRead || record.native.Response == response) {
			return false
		}
	}
	r.count++
	c.origin = &origin{
		id:     ID{r.operation, generation, r.count},
		native: Native{response, c.ItemID, c.CallID},
	}
	r.byCall[c.CallID] = append(previous, c.origin)
	return true
}
