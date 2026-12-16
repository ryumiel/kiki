package voice

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"
	"time"

	bolt "go.etcd.io/bbolt"
)

const feedbackLimit = 16 << 10

type feedbackFields struct {
	Title, Observation, Expected, Steps, Corrects string
	TextDigest                                    string
}
type feedbackRecord struct {
	Fields                feedbackFields
	ID, Created, Markdown string
	Saved                 bool
}

func (r feedbackRecord) render() string {
	f := r.Fields
	var b strings.Builder
	fmt.Fprintf(&b, "# %s\n\nRecord: %s\nCreated: %s\n", f.Title, r.ID, r.Created)
	if f.Corrects != "" {
		fmt.Fprintf(&b, "Corrects: %s\n", f.Corrects)
	}
	for _, section := range [][2]string{{"Observation", f.Observation}, {"Expected", f.Expected}, {"Steps", f.Steps}} {
		if section[1] != "" {
			fmt.Fprintf(&b, "\n## %s\n\n%s\n", section[0], section[1])
		}
	}
	return b.String()
}

// The ledger owns the exact bytes even across a crash between file publication
// and the transaction making the receipt visible.
type feedbackStore struct {
	dir       string
	directory os.FileInfo
	db        *bolt.DB
	fault     func(string) error
	syncDir   func(string) error
}

var (
	bindings     = []byte("bindings")
	originals    = []byte("originals")
	chronology   = []byte("chronology")
	reservations = []byte("reservations")
)

// Never follow a per-host link into a document source. Verify the
// original directory before each worker operation, including reuse.
func (s *feedbackStore) checkDirectory() error {
	info, err := os.Lstat(s.dir)
	if err != nil {
		return err
	}
	if !info.IsDir() || info.Mode()&os.ModeSymlink != 0 || s.directory != nil && !os.SameFile(s.directory, info) {
		return os.ErrInvalid
	}
	if s.directory == nil {
		// Windows Lstat can defer identity lookup until SameFile.
		// Capture it from an open handle before accepting the first job.
		d, err := os.Open(s.dir)
		if err != nil {
			return err
		}
		defer d.Close()
		pinned, err := d.Stat()
		if err != nil || !os.SameFile(pinned, info) {
			return os.ErrInvalid
		}
		s.directory = pinned
	}
	return nil
}

func (s *feedbackStore) open() error {
	if s.db != nil {
		return s.checkDirectory()
	}
	if s.dir == "" {
		return os.ErrInvalid
	}
	if err := os.MkdirAll(s.dir, 0700); err != nil {
		return err
	}
	if err := s.checkDirectory(); err != nil {
		return err
	}
	// Persist the names of newly created ancestors too, including on retry.
	for parent := filepath.Dir(s.dir); ; parent = filepath.Dir(parent) {
		if err := syncFeedbackDirectory(parent); err != nil {
			return err
		}
		if parent == filepath.Dir(parent) {
			break
		}
	}
	db, err := bolt.Open(filepath.Join(s.dir, "outbox.db"), 0600, &bolt.Options{Timeout: time.Second})
	if err != nil {
		return err
	}
	var pending []string
	err = db.Update(func(tx *bolt.Tx) error {
		for _, name := range [][]byte{bindings, originals, chronology, reservations} {
			if _, e := tx.CreateBucketIfNotExists(name); e != nil {
				return e
			}
		}
		return tx.Bucket(reservations).ForEach(func(k, v []byte) error { pending = append(pending, string(k)); return nil })
	})
	if err != nil {
		db.Close()
		return err
	}
	// A synced transaction also needs the directory entry for the ledger.
	if err = s.syncOutbox(); err != nil {
		db.Close()
		return err
	}
	s.db = db
	for _, key := range pending {
		// A damaged original must not prevent unrelated reservations recovering.
		_ = s.finish(key)
	}
	return nil
}
func (s *feedbackStore) syncOutbox() error {
	if s.syncDir != nil {
		return s.syncDir(s.dir)
	}
	return syncFeedbackDirectory(s.dir)
}

func (s *feedbackStore) close() {
	if s.db != nil {
		s.db.Close()
		s.db = nil
	}
}

// Use a separate key namespace in the existing host ledger. A binding
// contains two hashes and an optional terminal failure marker. It is never an Outbox record.
func (s *feedbackStore) primaryBinding(intent string, reserve *memoryJob) (string, error) {
	key := []byte("primary/" + intent)
	var binding string
	access := func(tx *bolt.Tx) error {
		b := tx.Bucket(bindings)
		if raw := b.Get(key); raw != nil {
			if len(raw) != 128 && (len(raw) != 129 || raw[128] != 1) {
				return os.ErrInvalid
			}
			binding = string(raw)
			if reserve != nil {
				return os.ErrExist
			}
			return nil
		}
		if reserve == nil {
			return nil
		}
		if b.Get([]byte(intent)) != nil {
			return os.ErrExist
		}
		binding = reserve.textDigest + memoryDigest(reserve.repository, reserve.source.Branch)
		return b.Put(key, []byte(binding))
	}
	if reserve != nil {
		return "", s.db.Update(access)
	}
	err := s.db.View(access)
	return binding, err
}

// Keep a rejected intent sealed even when the user fixes the checkout.
func (s *feedbackStore) rejectPrimary(intent string, job *memoryJob) error {
	key := []byte("primary/" + intent)
	want := job.textDigest + memoryDigest(job.repository, job.source.Branch)
	return s.db.Update(func(tx *bolt.Tx) error {
		b := tx.Bucket(bindings)
		if string(b.Get(key)) != want {
			return os.ErrInvalid
		}
		return b.Put(key, append([]byte(want), 1))
	})
}

func lookupFeedback(tx *bolt.Tx, key string) (feedbackRecord, error) {
	var r feedbackRecord
	raw := tx.Bucket(bindings).Get([]byte(key))
	if raw == nil {
		return r, os.ErrNotExist
	}
	if json.Unmarshal(raw, &r) != nil || !operation(r.ID) || r.Markdown != r.render() {
		return r, os.ErrInvalid
	}
	return r, nil
}
func (s *feedbackStore) verify(r feedbackRecord) error {
	path := filepath.Join(s.dir, r.ID+".md")
	info, err := os.Lstat(path)
	if err != nil {
		return err
	}
	if !info.Mode().IsRegular() || info.Size() != int64(len(r.Markdown)) {
		return os.ErrInvalid
	}
	f, err := os.Open(path)
	if err != nil {
		return err
	}
	defer f.Close()
	b, err := io.ReadAll(io.LimitReader(f, feedbackLimit+1))
	if err != nil || !bytes.Equal(b, []byte(r.Markdown)) {
		return os.ErrInvalid
	}
	return nil
}

func (s *feedbackStore) publish(r feedbackRecord) error {
	dst := filepath.Join(s.dir, r.ID+".md")
	if err := s.verify(r); !errors.Is(err, os.ErrNotExist) {
		return err
	}
	f, err := os.CreateTemp(s.dir, ".staging-")
	if err != nil {
		return err
	}
	defer os.Remove(f.Name())
	if _, err = f.WriteString(r.Markdown); err == nil {
		err = f.Sync()
	}
	if e := f.Close(); err == nil {
		err = e
	}
	if err != nil {
		return err
	}
	return publishFeedback(f.Name(), dst)
}

func (s *feedbackStore) finish(key string) error {
	return s.db.Update(func(tx *bolt.Tx) error {
		r, err := lookupFeedback(tx, key)
		if err != nil {
			return err
		}
		if r.Saved {
			return s.verify(r)
		}
		if err = s.publish(r); err != nil {
			return err
		}
		if s.fault != nil {
			if err = s.fault("published"); err != nil {
				return err
			}
		}
		if err = s.syncOutbox(); err != nil {
			return err
		}
		if err = s.verify(r); err != nil {
			return err
		}
		r.Saved = true
		raw, err := json.Marshal(r)
		if err != nil {
			return err
		}
		if err = tx.Bucket(bindings).Put([]byte(key), raw); err != nil {
			return err
		}
		if err = tx.Bucket(reservations).Delete([]byte(key)); err != nil {
			return err
		}
		order := tx.Bucket(chronology)
		seq, err := order.NextSequence()
		if err != nil {
			return err
		}
		return order.Put(binary.BigEndian.AppendUint64(nil, seq), []byte(key))
	})
}

func feedbackError(reason string) object { return object{"result": "error", "reason": reason} }

// Return nil only for a new candidate. Never ask a model to rebuild a
// reserved or completed original, even if no conversational model is live.
func (s *feedbackStore) replayText(key, digest string) object {
	var r feedbackRecord
	err := s.db.View(func(tx *bolt.Tx) error {
		var e error
		r, e = lookupFeedback(tx, key)
		return e
	})
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if err != nil {
		return feedbackError("unavailable")
	}
	if r.Fields.TextDigest != digest {
		return feedbackError("conflict")
	}
	// Only an explicit matching submit retries publication. Status stays read-only.
	if !r.Saved {
		if err := s.finish(key); err != nil {
			return feedbackError("unavailable")
		}
	}
	return s.lookup(key, false)
}

func (s *feedbackStore) reserveAndSave(key string, f feedbackFields, current func() bool) object {
	reason := "unavailable"
	err := s.db.Update(func(tx *bolt.Tx) error {
		old, err := lookupFeedback(tx, key)
		if err == nil {
			if old.Fields != f {
				reason = "conflict"
				return os.ErrInvalid
			}
			return nil
		}
		if !errors.Is(err, os.ErrNotExist) {
			return err
		}
		ids := tx.Bucket(originals)
		if f.Corrects != "" {
			target, err := lookupFeedback(tx, string(ids.Get([]byte(f.Corrects))))
			if err != nil || !target.Saved {
				reason = "not_found"
				return os.ErrInvalid
			}
			if err = s.verify(target); err != nil {
				return err
			}
		}
		r := feedbackRecord{Fields: f, ID: newConversationID(), Created: time.Now().UTC().Format(time.RFC3339)}
		r.Markdown = r.render()
		if len(r.Markdown) > feedbackLimit || !feedbackFits(r) {
			reason = "too_large"
			return os.ErrInvalid
		}
		if ids.Get([]byte(r.ID)) != nil {
			return os.ErrExist
		}
		raw, err := json.Marshal(r)
		if err != nil {
			return err
		}
		// Claim the first write with the original admission still live.
		// Recovery of an existing reservation never needs a new model call.
		if !current() {
			return os.ErrPermission
		}
		if err = ids.Put([]byte(r.ID), []byte(key)); err != nil {
			return err
		}
		if err = tx.Bucket(reservations).Put([]byte(key), []byte(r.ID)); err != nil {
			return err
		}
		return tx.Bucket(bindings).Put([]byte(key), raw)
	})
	if err != nil {
		return feedbackError(reason)
	}
	if s.fault != nil && s.fault("reserved") != nil {
		return feedbackError("unavailable")
	}
	if s.finish(key) != nil {
		return feedbackError("unavailable")
	}
	return s.lookup(key, false)
}

func (s *feedbackStore) lookup(key string, read bool) object {
	var result object
	err := s.db.View(func(tx *bolt.Tx) error {
		if read {
			key = string(tx.Bucket(originals).Get([]byte(key)))
		}
		r, err := lookupFeedback(tx, key)
		if err != nil && !errors.Is(err, os.ErrNotExist) {
			return err
		}
		switch {
		case read && !r.Saved:
			result = feedbackError("not_found")
		case err != nil:
			result = object{"result": "unknown"}
		case !r.Saved:
			result = object{"result": "pending"}
		case s.verify(r) != nil:
			return os.ErrInvalid
		case read:
			result = object{"result": "ok", "record_id": r.ID, "markdown": r.Markdown}
		default:
			result = object{"result": "saved", "record_id": r.ID, "created_at": r.Created}
		}
		return nil
	})
	if err != nil {
		return feedbackError("unavailable")
	}
	return result
}

// A cursor belongs to one negotiated attachment. The next key bounds all
// later pages below the original high-water mark, including after inserts.
type feedbackPage struct {
	token string
	limit int
	next  uint64
}

func (s *feedbackStore) list(page *feedbackPage, limit int, cursor string) object {
	if cursor != "" && (page.token != cursor || page.limit != limit) {
		return feedbackError("invalid_cursor")
	}
	items := []object{}
	var next any
	var replacement feedbackPage
	err := s.db.View(func(tx *bolt.Tx) error {
		c := tx.Bucket(chronology).Cursor()
		k, v := c.Last()
		if cursor != "" {
			k, v = c.Seek(binary.BigEndian.AppendUint64(nil, page.next))
		}
		for ; k != nil; k, v = c.Prev() {
			if len(items) == limit {
				replacement = feedbackPage{newConversationID(), limit, binary.BigEndian.Uint64(k)}
				next = replacement.token
				break
			}
			r, err := lookupFeedback(tx, string(v))
			if err != nil || !r.Saved || s.verify(r) != nil {
				return os.ErrInvalid
			}
			items = append(items, object{"record_id": r.ID, "title": r.Fields.Title, "created_at": r.Created})
		}
		return nil
	})
	if err != nil {
		return feedbackError("unavailable")
	}
	*page = replacement
	return object{"result": "ok", "items": items, "next_cursor": next}
}
