// Package conversation owns shared state serialized by the Rio service loop.
// Attaching a recipient or handing off media only reads this state.
package conversation

import (
	"crypto/rand"
	"encoding/hex"
	"slices"
)

const (
	MaxRecords   = 4096
	MaxWireBytes = 8 << 20
)

// Log retains opaque records. WireBytes is the admitted size, even if the
// output path later redacts a record. The zero value is unopened.
type Log[T interface{ WireBytes() int }] struct {
	id        string
	seq       uint64
	records   []T
	bytes     int
	truncated bool
}

func NewID() string {
	var id [16]byte
	rand.Read(id[:])
	return hex.EncodeToString(id[:])
}

func (l *Log[T]) Open() {
	if l.id == "" {
		l.id = NewID()
	}
}

func (l *Log[T]) ID() string       { return l.id }
func (l *Log[T]) Sequence() uint64 { return l.seq }
func (l *Log[T]) Truncated() bool  { return l.truncated }
func (l *Log[T]) Bytes() int       { return l.bytes }

// Snapshot freezes record order and membership. Record-level permissions
// remain live and must be checked by the reader.
func (l *Log[T]) Snapshot() []T { return slices.Clone(l.records) }

// Append commits the next sequence only after the caller admits the frame.
func (l *Log[T]) Append(build func(string, uint64) T) (T, bool) {
	var zero T
	if l.id == "" {
		return zero, false
	}
	record := build(l.id, l.seq+1)
	size := record.WireBytes()
	if size <= 0 || size > MaxWireBytes {
		return zero, false
	}
	l.seq++
	l.records = append(l.records, record)
	l.bytes += size
	for len(l.records) > MaxRecords || l.bytes > MaxWireBytes {
		l.bytes -= l.records[0].WireBytes()
		l.records[0] = zero
		l.records = l.records[1:]
		l.truncated = true
	}
	return record, true
}

// Redact replaces content without changing order or admission accounting.
func (l *Log[T]) Redact(redact func(T) T) {
	for i, r := range l.records {
		l.records[i] = redact(r)
	}
}

// Restart consumes one sequence for the live restart notice, outside history.
func (l *Log[T]) Restart() {
	*l = Log[T]{id: NewID(), seq: l.seq + 1}
}
