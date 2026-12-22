// Package worldmodel holds one registered publication per Store. The adapter
// owns routing and lifetime. Readers receive copies, never live mutable rows.
package worldmodel

import (
	"encoding/json"
	"maps"
	"math"
	"slices"
	"strings"
	"sync"
	"unicode/utf8"
)

type Field struct {
	Kind, Unit, Description string
	Targeted                bool
	Source                  string
	Tolerance               float64
	Linear                  bool
}
type Definition struct {
	Context       []string
	ChannelRoster string
	Fields        map[string]Field
	Hz            float64
	Mission       string
	Generation    string
	Player        string
}

type object = map[string]any

func label(v any) string {
	s, _ := v.(string)
	if strings.TrimSpace(s) == "" || strings.ContainsRune(s, 0) || utf8.RuneCountInString(s) > 128 {
		return ""
	}
	return s
}

func Normalize(raw any) *Definition {
	m, ok := raw.(object)
	if !ok {
		return nil
	}
	hz, _ := m["max_delta_hz"].(float64)
	d := &Definition{Fields: map[string]Field{}, Hz: hz, Mission: label(m["mission"]), Generation: label(m["generation"]), Player: label(m["player"])}
	if !(hz > 0) || math.IsInf(hz, 0) || d.Mission == "" || d.Generation == "" || d.Player == "" || !d.walk("", m["fields"], 0) {
		return nil
	}
	size := 5
	if raw, exists := m["context"]; exists {
		size++
		ids, ok := raw.([]any)
		if !ok || len(ids) > len(d.Fields) {
			return nil
		}
		for _, item := range ids {
			id := label(item)
			field, defined := d.Fields[id]
			if !defined || field.Targeted || field.Kind == "clock" || field.Kind == "roster" || slices.Contains(d.Context, id) {
				return nil
			}
			d.Context = append(d.Context, id)
		}
	}
	if raw, exists := m["channel_roster"]; exists {
		size++
		d.ChannelRoster = label(raw)
		field := d.Fields[d.ChannelRoster]
		if field.Kind != "roster" || !field.Targeted {
			return nil
		}
	}
	if len(m) != size {
		return nil
	}
	return d
}

func (d *Definition) walk(prefix string, raw any, depth int) bool {
	nodes, _ := raw.([]any)
	if len(nodes) == 0 || len(nodes) > 128 || depth > 7 {
		return false
	}
	seen := map[string]bool{}
	for _, n := range nodes {
		m, _ := n.(object)
		name := label(m["name"])
		path := prefix + name
		if name == "" || strings.Contains(name, ".") || seen[name] || label(path) == "" {
			return false
		}
		seen[name] = true
		if children, ok := m["children"]; ok {
			if len(m) != 2 || !d.walk(path+".", children, depth+1) {
				return false
			}
			continue
		}
		targeted, ok := m["targeted"].(bool)
		f := Field{Kind: label(m["kind"]), Unit: label(m["unit"]), Description: label(m["description"]), Targeted: targeted}
		size := 5
		if source, exists := m["source"]; exists {
			f.Source = label(source)
			if f.Source == "" {
				return false
			}
			size++
		}
		if tolerance, exists := m["tolerance"]; exists {
			f.Tolerance, f.Linear = tolerance.(float64)
			if f.Kind != "clock" || !f.Linear || !valid("number", tolerance) || f.Tolerance < 0 {
				return false
			}
			size++
		}
		if !ok || len(m) != size || f.Unit == "" || f.Description == "" || len(d.Fields) >= 128 {
			return false
		}
		switch f.Kind {
		case "number", "string", "boolean", "clock", "roster":
		default:
			return false
		}
		d.Fields[path] = f
	}
	return true
}

func valid(kind string, v any) bool {
	if v == nil {
		return true
	}
	switch kind {
	case "number":
		n, ok := v.(float64)
		return ok && !math.IsInf(n, 0) && !math.IsNaN(n)
	case "boolean":
		_, ok := v.(bool)
		return ok
	case "string":
		return label(v) != ""
	case "clock":
		a, _ := v.([]any)
		return len(a) == 2 && a[0] != nil && valid("number", a[0]) && (a[1] == nil || valid("number", a[1]))
	case "roster":
		a, ok := v.([]any)
		if !ok || len(a) > 256 {
			return false
		}
		for _, item := range a {
			p, _ := item.([]any)
			if len(p) != 2 || label(p[0]) == "" || label(p[1]) == "" {
				return false
			}
		}
		return true
	}
	return false
}

type Key struct{ Field, Target string }
type Sample struct {
	Value           string // immutable JSON, including null
	AtMS            uint64
	Proof           string
	Changed, Broken uint64
}

// Scope identifies one publication. Provider is fresh for every attachment.
type Scope struct {
	Provider, Instance, Activity, Context, Revision string
	Publication                                     uint64
}

type View struct {
	Scope      Scope
	Definition Definition
	Version    uint64
	Rows       map[Key]Sample
	Deleted    map[Key]uint64
	Baseline   uint64

	clockIntervals map[Key]clockInterval
}
type Store struct {
	mu             sync.RWMutex
	scope          Scope
	definition     *Definition
	view           View
	ready, waiting bool
}

func New(scope Scope, d *Definition) *Store {
	registered := *d
	registered.Fields = maps.Clone(d.Fields)
	registered.Context = slices.Clone(d.Context)
	return &Store{scope: scope, definition: &registered}
}
func (s *Store) Retire() {
	if s == nil {
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	s.definition = nil
	s.view = View{}
	s.ready = false
}

// Read returns the full cut and changes since an independent reader's cursor.
// A newer Baseline requires replacing the reader's entire cut.
func (s *Store) Read(since uint64) (View, bool) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	if !s.ready {
		return View{}, false
	}
	v := s.view
	v.Scope = s.scope
	v.Definition = *s.definition
	v.Definition.Fields = maps.Clone(s.definition.Fields)
	v.Definition.Context = slices.Clone(s.definition.Context)
	v.Rows = maps.Clone(s.view.Rows)
	v.clockIntervals = maps.Clone(s.view.clockIntervals)
	v.Deleted = map[Key]uint64{}
	for k, n := range s.view.Deleted {
		if n > since {
			v.Deleted[k] = n
		}
	}
	return v, true
}

func integer(v any) (uint64, bool) {
	n, ok := v.(float64)
	return uint64(n), ok && n >= 0 && n <= 9007199254740991 && math.Trunc(n) == n
}

// Apply reports whether the publisher must supply a fresh complete Snapshot.
// Caller has already checked the attachment, publication and definition.
func (s *Store) Apply(m object) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.definition == nil {
		return false
	}
	snapshot := m["type"] == "world_snapshot"
	version, ok := integer(m["version"])
	if ok && version > 0 && version <= s.view.Version {
		return false
	}
	if !snapshot && s.waiting {
		return false
	}
	reject := func() bool { s.ready = false; s.waiting = true; return true }
	if !ok || version == 0 || !snapshot && m["type"] != "world_delta" {
		return reject()
	}
	v := View{Version: version, Rows: map[Key]Sample{}, Deleted: map[Key]uint64{}, Baseline: version}
	if snapshot {
		v.clockIntervals = make(map[Key]clockInterval)
		if m["complete"] != true {
			return reject()
		}
	} else {
		base, ok := integer(m["base"])
		if !ok || !s.ready || base != s.view.Version {
			return reject()
		}
		v.Baseline = s.view.Baseline
		v.Rows = maps.Clone(s.view.Rows)
		v.clockIntervals = maps.Clone(s.view.clockIntervals)
		v.Deleted = maps.Clone(s.view.Deleted)
		deleted, ok := m["deleted"].([]any)
		if !ok || len(deleted) > 1024 {
			return reject()
		}
		for _, raw := range deleted {
			a, _ := raw.([]any)
			if len(a) != 2 {
				return reject()
			}
			k := Key{label(a[0]), label(a[1])}
			if !s.definition.Fields[k.Field].Targeted || k.Target == "" || v.Deleted[k] == version {
				return reject()
			}
			delete(v.Rows, k)
			delete(v.clockIntervals, k)
			v.Deleted[k] = version
		}
	}
	rows, ok := m["rows"].([]any)
	if !ok || len(rows) > 1024 {
		return reject()
	}
	for _, raw := range rows {
		a, _ := raw.([]any)
		if len(a) != 6 {
			return reject()
		}
		k := Key{label(a[0]), label(a[1])}
		f, known := s.definition.Fields[k.Field]
		at, timeOK := integer(a[3])
		proof := label(a[4])
		broken, flagOK := a[5].(bool)
		old := v.Rows[k]
		if !known || f.Targeted != (k.Target != "") || !f.Targeted && a[1] != nil || !valid(f.Kind, a[2]) || !timeOK || proof == "" || !flagOK || old.Changed == version {
			return reject()
		}
		value, err := json.Marshal(a[2])
		if err != nil {
			return reject()
		}
		br := old.Broken
		if broken || v.Deleted[k] == version || old.Changed != 0 && (old.Proof != proof || old.Value == "null" || a[2] == nil) {
			br = version
		}
		v.Rows[k] = Sample{string(value), at, proof, version, br}
		if f.Kind == "clock" {
			v.observeClock(k, a[2])
		}
	}
	if snapshot {
		for name, f := range s.definition.Fields {
			if !f.Targeted && v.Rows[Key{name, ""}].Changed == 0 {
				return reject()
			}
		}
	}
	if len(v.Rows) > 1024 || len(v.Deleted) > 1024 {
		return reject()
	}
	s.view = v
	s.ready = true
	s.waiting = false
	return false
}
