package voice

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	bolt "go.etcd.io/bbolt"
)

func primaryFixture(t *testing.T) *memorySource {
	t.Helper()
	p := memoryStation(t, "personal", "red bench")
	p.Kind, p.Branch = "primary", "main"
	memoryGit(t, p.Root, "init", "-q", "-b", "main")
	memoryGit(t, p.Root, "add", "guide.md")
	memoryGit(t, p.Root, "commit", "-qm", "start")
	return p
}

func primarySearch(t *testing.T, r *memoryRegistry, query string, want int) *memoryTurn {
	t.Helper()
	r.Limits.Millis = 60000
	m := r.lookup("")
	out := m.call(t.Context(), "memory_search", `{"query":"`+query+`"}`)
	turn := &memoryTurn{scope: &memoryScope{registry: r}, lookup: m}
	if !turn.bindPrimary() || !m.verifyReply(t.Context(), out) || len(m.hits) != want || want > 0 && m.hits[0].source == nil {
		t.Fatalf("search %s: %v", query, out)
	}
	return turn
}

func TestMemoryDisabledPrimaryAliases(t *testing.T) {
	p := primaryFixture(t)
	p.Disabled = true
	nested := filepath.Join(p.Root, "notes")
	if err := os.Mkdir(nested, 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(nested, "draft.md"), "unpublished")
	linked := filepath.Join(t.TempDir(), "linked")
	memoryGit(t, p.Root, "worktree", "add", "--detach", linked)
	check := func(t *testing.T, root, secondary string) {
		t.Helper()
		p.Root = root
		other := &memorySource{ID: "other", Kind: "directory", Root: secondary}
		for _, sources := range [][]*memorySource{{p, other}, {other, p}} {
			if _, err := loadMemory(t.Context(), memoryConfig(t, sources...)); err == nil {
				t.Errorf("accepted %s and %s with %s first", root, secondary, sources[0].ID)
			}
		}
	}
	root := p.Root
	check(t, root, nested)
	check(t, root, linked)
	check(t, linked, root)
	t.Run("directory symlink", func(t *testing.T) {
		alias := filepath.Join(t.TempDir(), "alias")
		if err := os.Symlink(root, alias); err != nil {
			t.Skipf("directory symlink unavailable: %v", err)
		}
		check(t, alias, nested)
		// Git still lists the worktree after its directory goes offline.
		vault := t.TempDir()
		link := filepath.Join(t.TempDir(), "vault")
		if err := os.Symlink(vault, link); err != nil {
			t.Fatal(err)
		}
		offline := filepath.Join(vault, "offline")
		memoryGit(t, root, "worktree", "add", "--detach", offline)
		if err := os.Rename(offline, filepath.Join(vault, "away")); err != nil {
			t.Fatal(err)
		}
		check(t, link, root)
	})
}

func TestMemoryReservationAfterBinding(t *testing.T) {
	for _, mode := range []string{"symlink", "linked", "unrelated"} {
		t.Run(mode, func(t *testing.T) {
			s := primaryFixture(t)
			s.Kind, s.Branch = "git", ""
			path := filepath.Join(t.TempDir(), "offline")
			p := &memorySource{ID: "away", Kind: "primary", Disabled: true, Root: path, Branch: "main"}
			r := memoryFixture(t, p, s)
			// Separate registrations keep one rejection from masking the others.
			fresh := memoryFixture(t, s, p)
			reuse := primarySearch(t, memoryFixture(t, p, s), "bench", 1)
			before := memoryGit(t, s.Root, "rev-parse", "HEAD")
			old := primarySearch(t, r, "bench", 1)
			delayed := old.lookup.call(t.Context(), "memory_read", `{"match":1}`)
			if delayed["text"] == nil {
				t.Fatal("missing initial read")
			}
			switch mode {
			case "symlink":
				if err := os.Symlink(s.Root, path); err != nil {
					t.Skip(err)
				}
			case "linked":
				memoryGit(t, s.Root, "worktree", "add", "--detach", path)
			case "unrelated":
				if err := os.Mkdir(path, 0700); err != nil {
					t.Fatal(err)
				}
				primarySearch(t, r, "bench", 1)
				return
			}
			if before != memoryGit(t, s.Root, "rev-parse", "HEAD") || !r.current() {
				t.Fatal("binding changed")
			}
			cancelled, cancel := context.WithCancel(t.Context())
			cancel()
			expired, stop := context.WithDeadline(t.Context(), time.Now().Add(-time.Second))
			defer stop()
			if r.accessCurrent(cancelled) || r.accessCurrent(expired) || !r.current() {
				t.Fatal("cancelled check changed registration")
			}
			if old.scope.valid() {
				t.Error("queued response remained eligible")
			}
			if old.lookup.verifyReply(t.Context(), delayed) || delayed["text"] != nil {
				t.Error("delayed text survived")
			}
			if out := reuse.lookup.call(t.Context(), "memory_read", `{"match":1}`); out["text"] != nil {
				t.Error("reused old match")
			}
			if out := fresh.lookup("").call(t.Context(), "memory_search", `{"query":"bench"}`); out["matches"] != nil {
				t.Error("fresh lookup returned aliases")
			}
			if !r.retired.Load() || !fresh.retired.Load() || !reuse.lookup.registry.retired.Load() {
				t.Error("overlapping registration still active")
			}
		})
	}
}

func TestMemoryCheckoutMove(t *testing.T) {
	for _, linked := range []bool{false, true} {
		t.Run(map[bool]string{false: "checkout", true: "linked"}[linked], func(t *testing.T) {
			s := primaryFixture(t)
			s.Kind, s.Branch = "git", ""
			p := &memorySource{ID: "away", Kind: "primary", Disabled: true, Root: t.TempDir(), Branch: "main"}
			away := filepath.Join(t.TempDir(), "away")
			if linked {
				memoryGit(t, s.Root, "worktree", "add", "--detach", away)
			}
			r := memoryFixture(t, p, s)
			turn := primarySearch(t, r, "bench", 1)
			nested := filepath.Join(p.Root, "nested")
			if linked {
				memoryGit(t, s.Root, "worktree", "move", away, nested)
			} else {
				if err := os.Rename(s.Root, nested); err != nil {
					t.Fatal(err)
				}
				if err := os.Symlink(nested, s.Root); err != nil {
					t.Skip(err)
				}
			}
			if turn.scope.valid() {
				t.Error("queued output survived checkout move")
			}
			if r.accessCurrent(t.Context()) || !r.retired.Load() {
				t.Error("worker accepted moved checkout")
			}
		})
	}
}

func TestMemoryReservationRecovery(t *testing.T) {
	p := primaryFixture(t)
	p.Permission = "read_write"
	path := filepath.Join(t.TempDir(), "disabled")
	other := &memorySource{ID: "away", Kind: "directory", Root: path, Disabled: true}
	r := memoryFixture(t, p, other)
	history := workingHistory{text: "previous answer", scope: primarySearch(t, r, "bench", 1).scope}
	writer := memoryFixture(t, p, other).Sources[0]
	base := memoryGit(t, p.Root, "rev-parse", "HEAD")
	memoryGit(t, p.Root, "worktree", "add", "--detach", path)
	if history.restore(t.Context(), nil) == nil || !r.retired.Load() {
		t.Fatal("restored context after a linked checkout appeared")
	}
	if _, err := writer.withdraw(t.Context(), base, "guide.md", ""); err == nil || !writer.unblocked() {
		t.Fatal("wrote a withdrawal after a linked checkout appeared")
	}
	memoryGit(t, p.Root, "worktree", "remove", path)
	if history.scope.valid() {
		t.Fatal("old context revived")
	}
	primarySearch(t, memoryFixture(t, p, other), "bench", 1)
}

func TestMemoryDisabledRootCase(t *testing.T) {
	base := t.TempDir()
	root, variant := filepath.Join(base, "Notes"), filepath.Join(base, "notes")
	nested := filepath.Join(root, "private")
	for _, dir := range []string{nested, filepath.Join(variant, "private")} {
		if err := os.MkdirAll(dir, 0700); err != nil {
			t.Fatal(err)
		}
	}
	memoryWrite(t, filepath.Join(nested, "draft.md"), "unpublished")
	a, err := os.Stat(root)
	if err != nil {
		t.Fatal(err)
	}
	b, err := os.Stat(variant)
	if err != nil {
		t.Fatal(err)
	}
	same := os.SameFile(a, b)
	memoryGit(t, root, "init", "-q", "-b", "main")
	memoryGit(t, root, "add", "private/draft.md")
	memoryGit(t, root, "commit", "-qm", "initial")
	linked := filepath.Join(base, "linked")
	memoryGit(t, root, "worktree", "add", "--detach", linked)
	for _, roots := range [][2]string{{variant, nested}, {filepath.Join(variant, "private"), root}, {variant, linked}} {
		p := &memorySource{ID: "personal", Kind: "primary", Branch: "main", Root: roots[0], Disabled: true}
		other := &memorySource{ID: "other", Kind: "directory", Root: roots[1]}
		for _, sources := range [][]*memorySource{{p, other}, {other, p}} {
			_, err := loadMemory(t.Context(), memoryConfig(t, sources...))
			if (err != nil) != same {
				t.Errorf("roots %v with %s first, same directory %t, got %v", roots, sources[0].ID, same, err)
			}
		}
	}
}

func TestMemoryOfflineVolume(t *testing.T) {
	const volume = "X:\\"
	if !filepath.IsAbs(volume) {
		t.Skip("requires Windows drive paths")
	}
	if _, err := os.Stat(volume); !os.IsNotExist(err) {
		t.Skip("drive is not absent")
	}
	p := &memorySource{ID: "away", Kind: "primary", Disabled: true, Root: volume, Branch: "main"}
	other := memoryStation(t, "other", "safe")
	for _, sources := range [][]*memorySource{{p, other}, {other, p}} {
		primarySearch(t, memoryFixture(t, sources...), "safe", 1)
	}
}

func TestMemoryPrimaryGuard(t *testing.T) {
	t.Run("disabled offline", func(t *testing.T) {
		p := &memorySource{ID: "away", Root: filepath.Join(t.TempDir(), "offline"), Branch: "main", Kind: "primary", Disabled: true}
		r := memoryFixture(t, p, memoryStation(t, "other", "safe"))
		primarySearch(t, r, "safe", 1)
	})
	t.Run("worktree pointer", func(t *testing.T) {
		p := primaryFixture(t)
		linked := filepath.Join(t.TempDir(), "linked")
		memoryGit(t, p.Root, "worktree", "add", "--detach", linked)
		p.Root = linked
		turn := primarySearch(t, memoryFixture(t, p), "bench", 1)
		other := primaryFixture(t)
		memoryWrite(t, filepath.Join(linked, ".git"), "gitdir: "+filepath.ToSlash(filepath.Join(other.Root, ".git"))+"\n")
		if turn.scope.valid() {
			t.Fatal("old checkout still eligible")
		}
	})
	t.Run("shared lock", func(t *testing.T) {
		p := primaryFixture(t)
		p.Permission = "read_write"
		a := memoryFixture(t, p).Sources[0]
		b := memoryFixture(t, p).Sources[0]
		base := memoryGit(t, p.Root, "rev-parse", "HEAD")
		w, err := a.withdraw(t.Context(), base, "guide.md", "")
		if err != nil {
			t.Fatal(err)
		}
		memoryGit(t, p.Root, "rm", "guide.md")
		memoryGit(t, p.Root, "commit", "-qm", "remove")
		head := memoryGit(t, p.Root, "rev-parse", "HEAD")
		lock, err := bolt.Open(filepath.Join(a.common, pendingName+".lock"), 0600, nil)
		if err != nil {
			t.Fatal(err)
		}
		err = b.reconcile(t.Context(), w, head)
		if e := lock.Close(); e != nil {
			t.Fatal(e)
		}
		if err == nil || b.primaryCurrent(head) {
			t.Fatal("concurrent reconciler cleared hold")
		}
		if err = a.reconcile(t.Context(), w, head); err != nil {
			t.Fatal(err)
		}
		memoryWrite(t, filepath.Join(p.Root, "next.md"), "next")
		memoryGit(t, p.Root, "add", ".")
		memoryGit(t, p.Root, "commit", "-qm", "next")
		next, err := a.withdraw(t.Context(), memoryGit(t, p.Root, "rev-parse", "HEAD"), "next.md", "")
		if err != nil || b.reconcile(t.Context(), w, head) == nil || !a.canPublish(t.Context(), next) {
			t.Fatal("newer hold lost", err)
		}
	})
	t.Run("delayed list", func(t *testing.T) {
		p := primaryFixture(t)
		p.Permission = "read_write"
		r := memoryFixture(t, p)
		m := r.lookup("")
		list := m.call(t.Context(), "memory_list", "{}")
		turn := &memoryTurn{scope: &memoryScope{registry: r}, lookup: m}
		if !turn.bindPrimary() || len(list["sources"].([]object)) != 1 {
			t.Fatal(list)
		}
		_, err := r.Sources[0].withdraw(t.Context(), memoryGit(t, p.Root, "rev-parse", "HEAD"), "guide.md", "")
		if err != nil || turn.scope.valid() || m.verifyReply(t.Context(), list) {
			t.Fatal("withdrawn list", err)
		}
	})
	t.Run("empty search", func(t *testing.T) {
		p := primaryFixture(t)
		r := memoryFixture(t, p)
		turn := primarySearch(t, r, "added", 0)
		memoryWrite(t, filepath.Join(p.Root, "guide.md"), "added")
		memoryGit(t, p.Root, "commit", "-qam", "sync")
		if turn.scope.valid() {
			t.Fatal("replayed empty result")
		}
	})
}

func TestMemoryPrimarySync(t *testing.T) {
	p := primaryFixture(t)
	root := p.Root
	for _, dir := range []string{"inbox", ".rio", "drafts", "pending"} {
		if err := os.Mkdir(filepath.Join(root, dir), 0700); err != nil {
			t.Fatal(err)
		}
		memoryWrite(t, filepath.Join(root, dir, "private.md"), "hidden")
	}
	memoryGit(t, root, "add", ".")
	memoryGit(t, root, "commit", "-qm", "metadata")
	memoryGit(t, root, "pack-refs", "--all")
	r := memoryFixture(t, p)
	primarySearch(t, r, "hidden", 0)
	memoryWrite(t, filepath.Join(root, "guide.md"), "unpublished")
	primarySearch(t, r, "unpublished", 0)
	turn := primarySearch(t, r, "red bench", 1)
	result := turn.lookup.call(t.Context(), "memory_read", `{"match":1}`)
	if result["text"] != "red bench" {
		t.Fatal(result)
	}
	s := &voiceService{memory: r, config: serviceConfig{mode: "general"}}
	s.shared.open()
	op := &voiceOperation{sharedID: s.shared.id, origin: &voiceAttachment{attachment: &attachment{shared: true}}}
	transcript := func(text string) object {
		return object{"type": "transcript", "speaker": "rio", "text": text, "final": true}
	}
	s.recordExchange(transcript("other"), &memoryScope{registry: r}, 1)
	s.recordExchange(transcript("red summary"), turn.scope, 2)
	history := s.workingHistory(op)
	if !strings.Contains(history.text, "red summary") || history.scope != turn.scope {
		t.Fatal(history)
	}
	memoryWrite(t, filepath.Join(root, "guide.md"), "green clock")
	memoryGit(t, root, "commit", "-qam", "user edit")
	if history.restore(t.Context(), nil) == nil || turn.scope.valid() || turn.lookup.verifyReply(t.Context(), result) || result["text"] != nil {
		t.Fatal("replayed a stale result")
	}
	if h := s.workingHistory(op); strings.Contains(h.text, "red") || !strings.Contains(h.text, "other") {
		t.Fatal(h)
	}
	primarySearch(t, r, "green clock", 1)
	memoryGit(t, root, "switch", "-qc", "scratch")
	memoryWrite(t, filepath.Join(root, "guide.md"), "unrelated branch")
	memoryGit(t, root, "commit", "-qam", "scratch")
	primarySearch(t, r, "unrelated", 0)
	memoryGit(t, root, "switch", "-q", "main")
	memoryWrite(t, filepath.Join(root, "guide.md"), "silver lamp")
	memoryGit(t, root, "commit", "-qam", "external agent")
	s.shared.restart()
	op.sharedID = s.shared.id
	if s.workingHistory(op).text != "" {
		t.Fatal("old conversation reused")
	}
	freshTurn := s.admitMemory(&inputLease{})
	freshTurn.lookup.call(t.Context(), "memory_search", `{"query":"silver lamp"}`)
	if !freshTurn.bindPrimary() || freshTurn.scope.primary == nil {
		t.Fatal("fresh lookup")
	}
	s.recordExchange(transcript("silver lamp"), freshTurn.scope, 1)
	replacement := s.workingHistory(op)
	if !strings.Contains(replacement.text, "silver lamp") || !replacement.scope.valid() {
		t.Fatal("provider replacement")
	}
	if !(providerAction{dispatch: &providerDispatch{inherited: replacement.scope}}).memoryValid() {
		t.Fatal("current provider dispatch denied")
	}
	clone := filepath.Join(t.TempDir(), "host")
	memoryGit(t, root, "clone", "--no-local", "-q", root, clone)
	second := *p
	second.Root = clone
	fresh := memoryFixture(t, &second)
	delayed := primarySearch(t, fresh, "silver lamp", 1)
	memoryGit(t, root, "rm", "guide.md")
	memoryGit(t, root, "commit", "-qm", "delete")
	memoryGit(t, clone, "pull", "--ff-only")
	if (providerAction{dispatch: &providerDispatch{inherited: replacement.scope}}).memoryValid() {
		t.Fatal("stale provider dispatch")
	}
	if delayed.scope.valid() || delayed.lookup.call(t.Context(), "memory_read", `{"match":1}`)["text"] != nil {
		t.Fatal("stale match")
	}
	primarySearch(t, fresh, "silver lamp", 0)
}

func TestMemoryPrimaryRecovery(t *testing.T) {
	for _, forget := range []bool{false, true} {
		t.Run(map[bool]string{true: "forget", false: "correct"}[forget], func(t *testing.T) {
			p := primaryFixture(t)
			p.Permission = "read_write"
			secondary := memoryStation(t, "other", "safe")
			secondary.Permission = "read_write"
			r := memoryFixture(t, p, secondary)
			src := r.Sources[0]
			base := memoryGit(t, p.Root, "rev-parse", "HEAD")
			turn := primarySearch(t, r, "red bench", 1)
			replacement := ""
			if !forget {
				memoryWrite(t, filepath.Join(p.Root, "guide.md"), "new lamp")
				replacement = memoryGit(t, p.Root, "hash-object", "guide.md")
			}
			w, err := src.withdraw(t.Context(), base, "guide.md", replacement)
			if err != nil || !src.canPublish(t.Context(), w) || turn.scope.valid() {
				t.Fatal("local suppression", err)
			}
			if src.reconcile(t.Context(), w, base) == nil || src.reconcile(t.Context(), w, "") == nil {
				t.Fatal("local receipt cleared pending state")
			}
			restarted := memoryFixture(t, p, secondary)
			src = restarted.Sources[0]
			if recovered, err := src.pending(t.Context()); err != nil || recovered != w {
				t.Fatal(recovered, err)
			}
			primarySearch(t, restarted, "bench", 0)
			primarySearch(t, restarted, "safe", 1)
			if restarted.Sources[1].maintainable() || src.canPublish(t.Context(), primaryWithdrawal{}) {
				t.Fatal("incorrect target")
			}
			if forget {
				memoryGit(t, p.Root, "rm", "guide.md")
			}
			original := memoryGit(t, p.Root, "show", base+":guide.md")
			memoryWrite(t, filepath.Join(p.Root, "alias.md"), original+"\n")
			memoryGit(t, p.Root, "add", ".")
			memoryGit(t, p.Root, "commit", "-qm", "stale alias")
			alias := memoryGit(t, p.Root, "rev-parse", "HEAD")
			if src.canPublish(t.Context(), w) || src.reconcile(t.Context(), w, alias) == nil {
				t.Fatal("accepted stale work or alias")
			}
			memoryGit(t, p.Root, "rm", "alias.md")
			memoryGit(t, p.Root, "commit", "-qm", "apply")
			head := memoryGit(t, p.Root, "rev-parse", "HEAD")
			if src.reconcile(t.Context(), w, alias) == nil {
				t.Fatal("wrong receipt")
			}
			primarySearch(t, restarted, "bench", 0)
			if err := src.reconcile(t.Context(), w, head); err != nil {
				t.Fatal(err)
			}
			if src.canPublish(t.Context(), w) || !src.primaryCurrent(head) || turn.scope.valid() {
				t.Fatal("stale retry")
			}
			primarySearch(t, restarted, "bench", 0)
			if !forget {
				primarySearch(t, restarted, "new lamp", 1)
			}
			if memoryGit(t, p.Root, "show", base+":guide.md") != original {
				t.Fatal("history changed")
			}
			if data, err := os.ReadFile(filepath.Join(secondary.Root, "guide.md")); err != nil || string(data) != "# Station\n\n## Lobby\nsafe\n" {
				t.Fatal("secondary changed")
			}
		})
	}
}

func TestMemoryPrimaryAccess(t *testing.T) {
	p := primaryFixture(t)
	for _, permission := range []string{"", "read_only"} {
		p.Permission = permission
		r := memoryFixture(t, p)
		turn := primarySearch(t, r, "bench", 1)
		if _, err := r.Sources[0].withdraw(t.Context(), turn.scope.revision, "guide.md", ""); err == nil {
			t.Fatal("read-only mutation")
		}
	}
	p.Permission = "unknown"
	if _, err := loadMemory(t.Context(), memoryConfig(t, p)); err == nil {
		t.Fatal("unknown permission")
	}
	p.Permission = "read_write"
	r := memoryFixture(t, p)
	old := r.Sources[0]
	turn := primarySearch(t, r, "bench", 1)
	w, err := old.withdraw(t.Context(), turn.scope.revision, "guide.md", "")
	if err != nil {
		t.Fatal(err)
	}
	p.Disabled = true
	memoryWrite(t, r.config, "{}")
	disabled := memoryFixture(t, p)
	if old.canPublish(t.Context(), w) || disabled.lookup("") != nil || disabled.Sources[0].canPublish(t.Context(), w) || disabled.Sources[0].maintainable() {
		t.Fatal("disabled")
	}
	p.Disabled = false
	p.Permission = "read_only"
	if memoryFixture(t, p).Sources[0].canPublish(t.Context(), w) {
		t.Fatal("downgrade")
	}
	p.Permission = "read_write"
	if !memoryFixture(t, p).Sources[0].canPublish(t.Context(), w) {
		t.Fatal("retry")
	}
	memoryWrite(t, filepath.Join(old.common, pendingName), "{")
	corrupt := memoryFixture(t, p).Sources[0]
	if corrupt.canPublish(t.Context(), w) || corrupt.primaryCurrent(w.Base) {
		t.Fatal("corrupt recovery")
	}
	alias := &memorySource{Kind: "git", ID: "alias", Root: p.Root}
	if memoryFixture(t, alias).lookup("") != nil {
		t.Fatal("registration bypassed pending suppression")
	}
	p.Branch = ""
	legacy := memoryFixture(t, p, memoryStation(t, "other", "safe"))
	if len(legacy.lookup("").sources) != 1 || legacy.Sources[0].maintainable() {
		t.Fatal("legacy reservation")
	}
}
