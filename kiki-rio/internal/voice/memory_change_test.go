package voice

import (
	"context"
	"encoding/json"
	"fmt"
	"io/fs"
	"net"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"testing/fstest"
	"testing/synctest"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/calls"
	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
)

const (
	addNote     = `{"action":"add","original":"","text":"Blue boat"}`
	correctNote = `{"action":"correct","original":"red bench","text":"blue bench"}`
	forgetNote  = `{"action":"forget","original":"red bench","text":""}`
)

func (j *memoryJob) apply(ctx context.Context, raw string) string {
	return j.executeChange(ctx, raw)["status"].(string)
}

// These integration tests own independent checkouts and origins. Cap
// concurrent Git workloads even on high-core hosts to avoid starving
// timeout-sensitive workers. Tests changing process state stay serial.
var gitTestSlots = make(chan struct{}, 5)

func parallelGitTest(t *testing.T) {
	t.Helper()
	t.Parallel()
	gitTestSlots <- struct{}{}
	t.Cleanup(func() { <-gitTestSlots })
}

func changeFixture(t *testing.T) (*memoryRegistry, string) {
	t.Helper()
	p, origin := changeRepositories(t)
	return memoryFixture(t, p), origin
}

// Only the snapshot survives the creating test. Each caller gets new files
// (including the index, refs and objects) and a private writable origin.
type changeRepositorySeed struct {
	once             sync.Once
	checkout, origin fstest.MapFS
}

func repositorySnapshot(t *testing.T, source fs.FS) fstest.MapFS {
	t.Helper()
	snapshot := fstest.MapFS{}
	err := fs.WalkDir(source, ".", func(name string, entry fs.DirEntry, err error) error {
		if err != nil || name == "." {
			return err
		}
		info, err := entry.Info()
		if err != nil {
			return err
		}
		file := &fstest.MapFile{Mode: info.Mode()}
		switch {
		case info.IsDir():
			// Preserve empty Git directories as well.
		case info.Mode().IsRegular():
			file.Data, err = fs.ReadFile(source, name)
			if err != nil {
				return err
			}
		default:
			// Let Git recreate template links without following them.
			return &fs.PathError{Op: "snapshot", Path: name, Err: fs.ErrInvalid}
		}
		snapshot[name] = file
		return nil
	})
	if err != nil {
		t.Logf("using fresh Git fixtures: %v", err)
		return nil
	}
	return snapshot
}

func freshChangeRepositories(t *testing.T) (*memorySource, string) {
	t.Helper()
	p := freshPrimaryFixture(t)
	origin := t.TempDir()
	memoryGit(t, origin, "init", "--bare", "-b", "main")
	memoryGit(t, p.Root, "remote", "add", "origin", origin)
	memoryGit(t, p.Root, "push", "origin", "main")
	p.Permission = "read_write"
	return p, origin
}

var changeSeed changeRepositorySeed

func changeRepositories(t *testing.T) (*memorySource, string) {
	t.Helper()
	return changeSeed.repositories(t)
}

func (seed *changeRepositorySeed) repositories(t *testing.T) (*memorySource, string) {
	t.Helper()
	seed.once.Do(func() {
		p, origin := freshChangeRepositories(t)
		seed.checkout = repositorySnapshot(t, os.DirFS(p.Root))
		if seed.checkout != nil {
			seed.origin = repositorySnapshot(t, os.DirFS(origin))
		}
	})
	if seed.origin == nil {
		return freshChangeRepositories(t)
	}
	root, origin := t.TempDir(), t.TempDir()
	if err := os.CopyFS(root, seed.checkout); err != nil {
		t.Fatal(err)
	}
	if err := os.CopyFS(origin, seed.origin); err != nil {
		t.Fatal(err)
	}
	memoryGit(t, root, "remote", "set-url", "origin", origin)
	return &memorySource{SourceRef: &sources.SourceRef{ID: "personal", Root: root, Kind: "primary", Branch: "main", Permission: "read_write"}}, origin
}

func TestRepositorySnapshot(t *testing.T) {
	// A backslash is part of a POSIX filename, even on a Windows test host.
	const name = "info/proof\\note"
	const contents = "example\x00\xff"
	src := fstest.MapFS{name: {Data: []byte(contents), Mode: 0755}, "empty": {Mode: fs.ModeDir | 0755}}
	snapshot := repositorySnapshot(t, src)
	if snapshot == nil {
		t.Fatal("regular template not reusable")
	}
	src[name].Data[0] = 'x'
	data, err := fs.ReadFile(snapshot, name)
	if err != nil || string(data) != contents {
		t.Fatalf("template contents = %q, %v", data, err)
	}
	info, err := fs.Stat(snapshot, name)
	if err != nil || info.Mode().Perm() != 0755 {
		t.Fatal("lost template mode", err)
	}
	empty, err := fs.Stat(snapshot, "empty")
	if err != nil || !empty.IsDir() {
		t.Fatal("lost empty directory", err)
	}
}

func TestChangeRepositoryTemplateLink(t *testing.T) {
	template := t.TempDir()
	memoryWrite(t, filepath.Join(template, "note"), "example")
	if err := os.Symlink("note", filepath.Join(template, "example")); err != nil {
		t.Skipf("symlinks unavailable: %v", err)
	}
	t.Setenv("GIT_TEMPLATE_DIR", template)
	var seed changeRepositorySeed
	for range 2 {
		p, origin := seed.repositories(t)
		for _, dir := range []string{filepath.Join(p.Root, ".git"), origin} {
			target, err := os.Readlink(filepath.Join(dir, "example"))
			if err != nil || target != "note" {
				t.Fatalf("template link = %q, %v", target, err)
			}
		}
		if memoryGit(t, p.Root, "rev-parse", "HEAD") != memoryGit(t, origin, "rev-parse", "main") {
			t.Fatal("missing initial push")
		}
	}
}

func TestChangeRepositoriesIsolated(t *testing.T) {
	a, remote := changeRepositories(t)
	b, other := changeRepositories(t)
	// Fresh fixtures may have different commit timestamps. Compare trees.
	base := memoryGit(t, b.Root, "rev-parse", "HEAD^{tree}")
	memoryWrite(t, filepath.Join(a.Root, "guide.md"), "private")
	memoryGit(t, a.Root, "commit", "-qam", "private")
	memoryGit(t, a.Root, "push", "origin", "main")
	if memoryGit(t, remote, "rev-parse", "main^{tree}") == base {
		t.Fatal("private push missing")
	}
	check := func(p *memorySource, origin string) {
		t.Helper()
		if memoryGit(t, p.Root, "rev-parse", "HEAD^{tree}") != base || memoryGit(t, origin, "rev-parse", "main^{tree}") != base || memoryGit(t, p.Root, "status", "--porcelain") != "" {
			t.Fatal("fixture mutation leaked")
		}
	}
	check(b, other)
	check(changeRepositories(t))
}

func admittedJob(t *testing.T, r *memoryRegistry, id string) *memoryJob {
	t.Helper()
	j := r.lookup("").changeJob("operation", id)
	if j == nil {
		t.Fatal("no job")
	}
	return j
}

// Recovery and transfer tests start from the single red-bench guide in
// freshPrimaryFixture. Only the initial search input is supplied. The patch
// reads the actual base blob and mode and publishes to the real checkout.
func initialGuideJob(t *testing.T, r *memoryRegistry, id string) *memoryJob {
	t.Helper()
	j := admittedJob(t, r, id)
	if j.base == "" {
		t.Fatal("missing initial commit")
	}
	j.lookup.reader = guideInputs{j.source: {revision: j.base, body: initialGuide}}
	return j
}

// Only reuse the input before any transition, for the same registered
// Primary and the revision witnessed by the earlier search.
func priorGuideJob(t *testing.T, r *memoryRegistry, id string, prior *memoryTurn, doc guideInput) *memoryJob {
	t.Helper()
	j := admittedJob(t, r, id)
	hit := prior.lookup.hits[0]
	if hit.source != j.source || hit.Source != j.source.ID || hit.Path != "guide.md" || hit.Generation != j.source.generation || hit.Version != j.base {
		t.Fatal("initial citation belongs to another registration or commit")
	}
	ref, ok := prior.lookup.refs[j.source]
	if !ok || ref.source != j.source || !ref.valid() || ref.revision != j.base ||
		ref.generation != j.generation || ref.repository != j.repository || !prior.scope.valid() {
		t.Fatal("initial recovery generation or repository changed")
	}
	doc.revision = j.base
	j.lookup.reader = guideInputs{j.source: doc}
	return j
}

func requestSync(t *testing.T, r *memoryRegistry, action, want string) {
	t.Helper()
	if got := admittedJob(t, r, action).synchronize(t.Context(), `{"action":"`+action+`"}`); got != want {
		t.Fatalf("%s got %s want %s", action, got, want)
	}
}

func TestExplicitMemoryLocalTurn(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	s := r.Sources[0]
	memoryGit(t, s.Root, "remote", "remove", "origin")
	prior := priorSearch(t, r, "red bench", "guide.md", 1, guideInput{body: initialGuide})
	if got := initialGuideJob(t, r, "correct").apply(t.Context(), correctNote); got != changeCommitted || prior.scope.valid() {
		t.Fatal(got)
	}
	fresh := primarySearch(t, r, "blue bench", 1)
	if got := admittedJob(t, r, "forget").apply(t.Context(), strings.ReplaceAll(forgetNote, "red bench", "blue bench")); got != changeCommitted || fresh.scope.valid() {
		t.Fatal(got)
	}
	primarySearch(t, r, "bench", 0)
	requestSync(t, r, "sync", "origin_unavailable")
	r, err := loadMemory(t.Context(), r.Path())
	if err != nil {
		t.Fatal(err)
	}
	primarySearch(t, r, "bench", 0)
	if !s.unblocked() || memoryGit(t, s.Root, "rev-list", "--count", "main") != "3" || memoryGit(t, remote, "rev-list", "--count", "main") != "1" {
		t.Fatal("wrong history")
	}
}

func TestExplicitMemorySync(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	root := r.Sources[0].Root
	requestSync(t, r, "sync", "up_to_date")
	for _, dir := range []string{"push", "sync"} {
		if got := admittedJob(t, r, dir).apply(t.Context(), addNote); got != changeCommitted {
			t.Fatal(got)
		}
		if memoryGit(t, remote, "rev-parse", "main") != memoryGit(t, root, "rev-parse", "HEAD^") {
			t.Fatal("automatic push")
		}
		requestSync(t, r, "pull", "local_ahead")
		requestSync(t, r, dir, "pushed")
		other := t.TempDir()
		memoryGit(t, other, "clone", remote, ".")
		memoryWrite(t, filepath.Join(other, "guide.md"), "external "+dir)
		memoryGit(t, other, "commit", "-am", "user edit")
		memoryGit(t, other, "push", "origin", "main")
		requestSync(t, r, "push", "pull_required")
		if dir == "push" {
			requestSync(t, r, "pull", "pulled")
		} else {
			requestSync(t, r, "sync", "pulled")
		}
		primarySearch(t, r, "external", 1)
		if memoryGit(t, remote, "rev-parse", "main") != memoryGit(t, root, "rev-parse", "HEAD") || memoryGit(t, root, "status", "--porcelain") != "" {
			t.Fatal("local checkout not current")
		}
	}
}

func TestExplicitMemoryDirtyCheckout(t *testing.T) {
	r, _ := changeFixture(t)
	root := r.Sources[0].Root
	for _, kind := range []string{"dirty", "staged", "merge", "wrong-branch"} {
		t.Run(kind, func(t *testing.T) {
			t.Parallel()
			r, _ := changeFixture(t)
			root := r.Sources[0].Root
			j := admittedJob(t, r, kind)
			switch kind {
			case "dirty", "staged":
				memoryWrite(t, filepath.Join(root, "guide.md"), "operator edit")
				if kind == "staged" {
					memoryGit(t, root, "add", "guide.md")
				}
			case "merge":
				memoryWrite(t, filepath.Join(root, ".git", "MERGE_HEAD"), j.base+"\n")
			case "wrong-branch":
				memoryGit(t, root, "checkout", "-b", "elsewhere")
			}
			before := memoryGit(t, root, "status", "--porcelain")
			if got := j.apply(t.Context(), addNote); got != "checkout_blocked" {
				t.Fatal(got)
			}
			requestSync(t, r, "sync", "checkout_blocked")
			if memoryGit(t, root, "rev-parse", "HEAD") != j.base || memoryGit(t, root, "status", "--porcelain") != before {
				t.Fatal("changed checkout")
			}
		})
	}
	j := admittedJob(t, r, "retired")
	memoryGit(t, root, "remote", "remove", "origin")
	r.Retire()
	if j.synchronize(t.Context(), `{"action":"push"}`) != changeHeld {
		t.Fatal("revoked grant")
	}
}

func TestExplicitMemoryEdit(t *testing.T) {
	t.Parallel()
	for _, tc := range []struct{ name, args, want string }{
		{"add", addNote, "Blue boat"},
		{"correct", correctNote, "## Lobby\nblue bench"},
		{"forget", forgetNote, "## Lobby"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			parallelGitTest(t)
			r, remote := changeFixture(t)
			j := admittedJob(t, r, "1")
			got := j.apply(t.Context(), tc.args)
			path := "guide.md"
			if tc.name == "add" {
				path = "memories/" + j.id + ".md"
				if got != changeCommitted {
					t.Fatal(got)
				}
			} else if got != changeCommitted || !j.source.unblocked() {
				t.Fatalf("%s: local withdrawal not reconciled", got)
			}
			if s := memoryGit(t, j.source.Root, "show", "main:"+path); !strings.Contains(s, tc.want) || strings.Contains(s, "red bench") {
				t.Fatal(s)
			}
			if memoryGit(t, remote, "rev-parse", "main") != j.base || memoryGit(t, j.source.Root, "rev-parse", "main^") != j.base || memoryGit(t, j.source.Root, "status", "--porcelain") != "" {
				t.Fatal("overwrote history or working tree")
			}
			if got := j.apply(t.Context(), strings.NewReplacer("bench", "chair", "boat", "cat").Replace(tc.args)); got != changeHeld {
				t.Fatal(got)
			}
		})
	}
}

func TestExplicitMemoryGuards(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	j := initialGuideJob(t, r, "1")
	s := j.source
	if got := j.apply(t.Context(), strings.Replace(correctNote, "red bench", "zebra", 1)); got != changeClarify {
		t.Fatal(got)
	}
	j.lookup.reader = nil
	memoryGit(t, s.Root, "commit", "--allow-empty", "-m", "external")
	if got := j.apply(t.Context(), correctNote); got != changeHeld {
		t.Fatal(got)
	}
	j = admittedJob(t, r, "2")
	if err := s.advanceRecoveryGeneration(newConversationID()); err != nil {
		t.Fatal(err)
	}
	if got := j.apply(t.Context(), addNote); got != changeHeld {
		t.Fatal(got)
	}
	r = memoryFixture(t, s)
	j = admittedJob(t, r, "3")
	if err := os.Rename(r.Path(), filepath.Join(filepath.Dir(r.Path()), "old")); err != nil {
		t.Fatal(err)
	}
	if got := j.apply(t.Context(), forgetNote); got != changeHeld {
		t.Fatal(got)
	}
	if memoryGit(t, remote, "rev-list", "--count", "main") != "1" {
		t.Fatal("unexpected publication")
	}
	secondary := memoryStation(t, "secondary", "blue")
	if memoryFixture(t, secondary).lookup("").changeJob("operation", "1") != nil {
		t.Fatal("secondary offered write")
	}
}

func TestExplicitMemoryLostReply(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	j := initialGuideJob(t, r, "lost")
	j.source.primary.checkpoint = func(step string) {
		if step == "committed" {
			runtime.Goexit()
		}
	}
	done := make(chan struct{})
	go func() { defer close(done); j.apply(t.Context(), correctNote) }()
	<-done
	if j.source.unblocked() {
		t.Fatal("missing hold before recovery")
	}
	restarted, err := loadMemory(t.Context(), r.Path())
	if err != nil || !restarted.Sources[0].unblocked() {
		t.Fatal("missing recovery", err)
	}
	primarySearch(t, restarted, "blue bench", 1)
	if memoryGit(t, j.source.Root, "rev-list", "--count", "main") != "2" || memoryGit(t, remote, "rev-parse", "main") != j.base {
		t.Fatal("replayed change")
	}
}

func TestExplicitMemoryFirstCreation(t *testing.T) {
	parallelGitTest(t)
	remote := t.TempDir()
	memoryGit(t, remote, "init", "--bare", "-b", "main")
	var jobs []*memoryJob
	for _, id := range []string{"a", "b"} {
		p := &memorySource{SourceRef: &sources.SourceRef{ID: id, Kind: "primary", Permission: "read_write", Branch: "main", Root: t.TempDir()}}
		memoryGit(t, p.Root, "init", "-b", "main")
		memoryGit(t, p.Root, "remote", "add", "origin", remote)
		jobs = append(jobs, admittedJob(t, memoryFixture(t, p), id))
	}
	start := make(chan struct{})
	done := make(chan string, 2)
	for _, j := range jobs {
		go func() { <-start; done <- j.apply(t.Context(), addNote) }()
	}
	close(start)
	a, b := <-done, <-done
	if a != changeCommitted || b != changeCommitted || memoryGit(t, remote, "for-each-ref") != "" {
		t.Fatal(a, b)
	}
	requestSync(t, jobs[0].source.registry, "push", "pushed")
	requestSync(t, jobs[1].source.registry, "sync", "diverged")
}

// General realtime tests keep a single five-second connection deadline
// across lookup, publication and transcript delivery. Run them serially
// so other Git integrations cannot consume that budget.
func TestExplicitMemoryRealtime(t *testing.T) {
	for _, tc := range []struct{ name, args, want string }{
		{"add", addNote, changeCommitted}, {"correct", correctNote, changeCommitted}, {"forget", forgetNote, changeCommitted},
	} {
		t.Run(tc.name, func(t *testing.T) { testChangeRealtime(t, tc.args, tc.want) })
	}
}

func TestBlockedMemoryEditClock(t *testing.T) {
	t.Run("General", func(t *testing.T) { runChangeRealtime(t, "forget", "checkout_blocked", false) })
	t.Run("DCS", func(t *testing.T) { runChangeRealtime(t, "forget", "checkout_blocked", true) })
}

func TestMemoryEditAfterLookup(t *testing.T) {
	for _, action := range []string{"correct", "forget"} {
		t.Run(action, func(t *testing.T) { testChangeRealtime(t, action, changeCommitted) })
	}
}

func TestMemoryEditPartialAtDelivery(t *testing.T) {
	t.Parallel()
	primary := stationFiles(t, "personal", "red bench")
	primary.Kind, primary.Permission = "primary", "read_write"
	r := decisionRegistry(t, primary, stationFiles(t, "other", "garden"))
	m, _ := guideLookup(t, r, "", "red bench", "garden")
	turn := memoryTurn{lookup: m, scope: &memoryScope{registry: r}, change: m.changeJob("op", "1"), intent: "forget"}
	m.scope = turn.scope
	result := m.call(t.Context(), "memory_search", `{"query":"bench"}`)
	turn.trackEdit("memory_search", result)
	if turn.editMatch != 1 || len(m.negative) != 1 {
		t.Fatal(result)
	}
	otherRoot := r.Sources[1].Root
	if err := os.Rename(otherRoot, filepath.Join(t.TempDir(), "away")); err != nil {
		t.Fatal(err)
	}
	if !m.verifyReply(t.Context(), result) || result["partial"] != true {
		t.Fatal(result)
	}
	read := m.call(t.Context(), "memory_read", `{"match":1}`)
	turn.trackEdit("memory_read", read)
	if read["text"] != "red bench" || turn.editTarget != "" {
		t.Fatal("partial coverage must permit reading only", read)
	}
}

func TestMemoryEditRetiredPreamble(t *testing.T) {
	ctx, retire := context.WithCancel(t.Context())
	author := &baseAuthor{ctx: ctx, retire: retire, peer: &voiceAttachment{}}
	p := &voiceAttachment{attachment: &attachment{session: &conversation{}, send: func(object) error { return nil }}, epoch: &deliveryEpoch{}}
	g := &generation{origin: p, epoch: p.epoch, base: &baseDefinition{general: true, author: author}, stop: func() {}}
	s := &voiceService{current: p, generation: g, operation: &voiceOperation{ctx: t.Context()}, events: make(chan any, 1)}
	ref := maintenancePin(t)
	r := ref.source.registry
	m := r.lookupAt("", memorySnapshot{ref.source: ref})
	g.memory = &memoryTurn{scope: &memoryScope{registry: r}, lookup: m, change: m.changeJob("op", "1")}
	if g.memory.change == nil {
		t.Fatal("missing write grant before retirement")
	}
	g.tools.memoryAfterAudio = &calls.Call{Name: "memory_change", Arguments: addNote}
	retire()
	s.resumeToolAfterAudio(p)
	s.workers.Wait()
	if s.generation != nil || g.memory.pending != nil || len(s.events) != 0 {
		t.Fatal("retired proposal dispatched")
	}
}

func TestMemoryEditIntentBoundary(t *testing.T) {
	src := &memorySource{}
	h := memoryHit{Match: 1, Target: "current", source: src}
	for _, tc := range []struct {
		name   string
		result object
	}{
		{"partial", object{"matches": []memoryHit{h}, "partial": true}},
		{"ambiguous", object{"matches": []memoryHit{h, h}}},
		{"other", object{"matches": []memoryHit{{Match: 1, Target: "other", source: &memorySource{}}}}},
	} {
		turn := memoryTurn{lookup: &memoryLookup{}, scope: &memoryScope{}, change: &memoryJob{source: src}, intent: "forget"}
		turn.trackEdit("memory_search", tc.result)
		if turn.intent != "" {
			t.Fatal(tc.name)
		}
	}
	turn := memoryTurn{lookup: &memoryLookup{}, scope: &memoryScope{}, change: &memoryJob{source: src}}
	if turn.searchArgs(`{"query":"bench","intent":"lookup"}`) != `{"query":"bench"}` || turn.intent != "" {
		t.Fatal("ordinary lookup enabled a change")
	}
	turn.calls = 1
	turn.searchArgs(`{"query":"bench","intent":"forget"}`)
	if turn.intent != "" {
		t.Fatal("late intent")
	}
	turn.scope.rememberTargets([]memoryHit{h})
	turn.intent, turn.editTarget = "forget", "current"
	for _, args := range []string{correctNote, addNote, forgetNote, `{"action":"forget","original":"red bench","target":"old","text":""}`, `{"action":"correct","original":"red bench","target":"current","text":"changed"}`} {
		if turn.bindEdit(args) {
			t.Fatal(args)
		}
	}
}

func TestExplicitMemorySyncRealtime(t *testing.T) {
	testChangeRealtime(t, `{"action":"push"}`, "pushed")
}

func testChangeRealtime(t *testing.T, args, want string) {
	t.Helper()
	runChangeRealtime(t, args, want, false)
}

func expectMemoryRequest(t *testing.T, c *serviceConfig, r *memoryRegistry, requests *atomic.Int32, toolName, expected, want string) {
	t.Helper()
	c.memoryRequest = func(job *memoryJob, ctx context.Context, name, raw string) object {
		pin, ok := job.lookup.refs[job.source]
		if requests.Add(1) != 1 || ctx.Err() != nil ||
			!ok || !pin.valid() || job.source != r.Sources[0] || job.id == "" ||
			job.base != pin.revision || job.repository != pin.repository || job.generation != pin.generation ||
			name != toolName || raw != expected {
			t.Errorf("unexpected memory request %q %q", name, raw)
			return object{"status": changeHeld}
		}
		reply := object{"status": want}
		if expected == recordFeedback {
			reply["sync_status"] = "pushed"
			if want == changeHeld {
				reply["sync_status"] = "skipped"
			}
		}
		return reply
	}
}

// ExplicitMemoryEdit covers adding an ordinary note. For tests which
// start from a local commit, prepare that history before opening the turn.
func commitOrdinaryNote(t *testing.T, root, text string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Join(root, "memories"), 0700); err != nil {
		t.Fatal(err)
	}
	memoryWrite(t, filepath.Join(root, "memories", "ordinary.md"), text+"\n")
	memoryGit(t, root, "add", "memories/ordinary.md")
	memoryGit(t, root, "commit", "-qm", "Ordinary note")
}

// Use a real local commit ahead of a private origin when only the push
// is under test. ExplicitMemorySync exercises publication before sync.
func aheadFixture(t *testing.T) (*memoryRegistry, string, string) {
	t.Helper()
	primary, origin := changeRepositories(t)
	base := memoryGit(t, origin, "rev-parse", "main")
	commitOrdinaryNote(t, primary.Root, "Blue boat")
	if memoryGit(t, primary.Root, "rev-parse", "HEAD") == base {
		t.Fatal("missing local commit ahead of origin")
	}
	return memoryFixture(t, primary), origin, base
}

func runChangeRealtime(t *testing.T, args, want string, dcs bool) {
	blockedEdit := want == "checkout_blocked"
	deviceTime := !dcs && (args == recordFeedback || blockedEdit)
	// ExplicitMemoryEdit covers stored text and history. Use real publication
	// here for explicit sync and edits that revoke a live citation.
	controlled := args == recordFeedback || args == addNote || args == correctNote || args == forgetNote || dcs && want == "pushed"
	var r *memoryRegistry
	var remote, syncOID string
	if controlled {
		r = maintenancePin(t).source.registry
	} else if want == "pushed" {
		primary, origin := changeRepositories(t)
		commitOrdinaryNote(t, primary.Root, "Blue boat")
		syncOID = memoryGit(t, primary.Root, "rev-parse", "HEAD")
		r, remote = memoryFixture(t, primary), origin
	} else {
		r, remote = changeFixture(t)
	}
	toolName := "memory_change"
	if want == "pushed" {
		toolName = "memory_sync"
	}
	var requests atomic.Int32
	expected := args
	f := newRealtimeTransportFixture(t, func(ln net.Listener) net.Listener {
		if dcs || deviceTime {
			return &capabilityFixtureListener{Listener: ln}
		}
		return &sharedFixtureListener{Listener: ln}
	}, nil, func(c *serviceConfig) {
		c.fixtureMemory = r
		if controlled {
			expectMemoryRequest(t, c, r, &requests, toolName, expected, want)
		}
		if dcs {
			c.coreRelayGrant = func(e capabilityEnrollment) (coreRelayGrant, bool) {
				return coreRelayGrant{coreRef: fixtureCoreRef, name: "Fixture"}, e.device == ([16]byte{1})
			}
		}
	}, realtimeTestTransport{eventDriven: true})
	var p peer
	var snap object
	if dcs {
		p, snap = joinMemoryActivity(t, f.ln)
	} else if deviceTime {
		p, snap = capabilityPeer(t, f.ln)
		expectSharedFrame(p, "conversation_ready", snap, "0")
		p.read("capability_availability")
		if got := publishClock(p, 20, true); got["result"] != "ok" {
			t.Fatal(got)
		}
		p.read("capability_availability")
	} else {
		p, snap = joinShared(t, f.ln, object{"type": "hello", "request_id": 1, "version": 3})
		expectSharedFrame(p, "conversation_ready", snap, "0")
	}
	p.send(object{"type": "media_ready", "request_id": 2, "ready": true})
	p.reply(2)
	p.status(nil, false, false)
	p.send(object{"type": "start", "request_id": 3})
	op := p.reply(3)["operation_id"]
	p.status(op, false, false)
	expectSharedEvent(p, "conversation_event", snap, "1", "state")
	f.watch(f.peers)
	pcm := testPCM(4, 1)
	sendTurn(p, op, 4, 1, pcm)
	f.commit(pcm)
	f.provider(f.committed("pilot-1"))
	response := f.wsCommand("response.create")["response"].(object)
	offers := make(map[string]int)
	for _, tool := range response["tools"].([]any) {
		offers[tool.(object)["name"].(string)]++
	}
	if offers[reportProblemName] != 0 || dcs && offers["memory_observe"] != 0 {
		t.Fatal(offers)
	}
	for _, name := range []string{toolName, "memory_sync"} {
		if offers[name] != 1 {
			t.Fatalf("initial response offered %s %d times, want exactly once", name, offers[name])
		}
	}
	mixed := deviceTime || dcs && (args == recordFeedback || args == addNote || blockedEdit)
	if blockedEdit {
		question := "What is the real-world time?"
		if dcs {
			question = "What is the mission time?"
		}
		f.provider(pilotFinal("pilot-1", question+" Forget the red bench."))
	} else if deviceTime {
		if offers[deviceClockCapability] != 1 {
			t.Fatal(offers)
		}
		f.provider(pilotFinal("pilot-1", "What is the real-world time? Record that units were missing and sync it."))
	} else if mixed {
		request := "What is the mission time? Record that units were missing and sync it."
		if args == addNote {
			request = "What is the mission time? Remember Blue boat."
		}
		f.provider(pilotFinal("pilot-1", request))
	} else if want == changeHeld {
		f.provider(pilotFinal("pilot-1", "What is two plus two? Record that units were missing and sync it."))
	}
	lookup := args == "correct" || args == "forget"
	if lookup {
		for i, name := range []string{"memory_search", "memory_read"} {
			arg := `{"match":1}`
			if i == 0 {
				arg = `{"query":"bench","intent":"` + args + `"}`
			}
			f.provider(object{"type": "response.created", "response": object{"id": name, "metadata": response["metadata"]}})
			f.provider(object{"type": "response.done", "response": object{"id": name, "status": "completed", "output": []object{{"id": "item-" + name, "type": "function_call", "status": "completed", "call_id": "call-" + name, "name": name, "arguments": arg}}}})
			item := f.wsCommand("conversation.item.create")["item"].(object)
			response = f.wsCommand("response.create")["response"].(object)
			edit := false
			for _, tool := range response["tools"].([]any) {
				n := tool.(object)["name"].(string)
				if n == "memory_change" {
					edit = true
				}
				if !memoryName(n) || n == "memory_observe" || n == "memory_sync" {
					t.Fatal(n)
				}
			}
			if edit != (i == 1) {
				t.Fatal(item, response)
			}
			if i == 1 {
				var read struct {
					Citation memoryHit
					Text     string
				}
				if json.Unmarshal([]byte(item["output"].(string)), &read) != nil || read.Citation.Target == "" || read.Text != "red bench" {
					t.Fatal(item)
				}
				text := ""
				if args == "correct" {
					text = "blue bench"
				}
				raw, _ := json.Marshal(memoryEdit{Action: args, Target: read.Citation.Target, Original: read.Text, Text: text})
				args = string(raw)
			}
		}
	}
	if blockedEdit {
		memoryWrite(t, filepath.Join(r.Sources[0].Root, "guide.md"), "operator edit")
	}
	f.provider(object{"type": "response.created", "response": object{"id": "explicit", "metadata": response["metadata"]}})
	f.provider(object{"type": "response.done", "response": object{"id": "explicit", "status": "completed", "output": []object{{"id": "item", "type": "function_call", "status": "completed", "call_id": "call", "name": toolName, "arguments": args}}}})
	if lookup && !blockedEdit {
		p.reply(5)
		msg := expectSharedEvent(p, "conversation_event", snap, "2", "transcript")
		if status := p.read("status"); status["reason"] != "operation_ended" || status["operation_id"] != nil {
			t.Fatal(status)
		}
		if !strings.Contains(msg["text"].(string), want) || strings.Contains(memoryGit(t, r.Sources[0].Root, "show", "main:guide.md"), "red bench") {
			t.Fatal(msg)
		}
		return
	}
	item := f.wsCommand("conversation.item.create")["item"].(object)
	if !strings.Contains(item["output"].(string), want) {
		t.Fatal(item)
	}
	next := f.wsCommand("response.create")["response"].(object)
	if deviceTime {
		tools, _ := next["tools"].([]any)
		if len(tools) != 1 || tools[0].(object)["name"] != deviceClockCapability || next["tool_choice"] != "auto" {
			t.Fatal("expected only the device clock", tools)
		}
		p.reply(5)
		expectSharedEvent(p, "conversation_event", snap, "2", "transcript")
		f.provider(object{"type": "response.created", "response": object{"id": "device-clock", "metadata": next["metadata"]}})
		f.provider(clockTerminal("device-clock"))
		call := p.read("capability_invoke")
		if call["capability_id"] != deviceClockCapability || call["read_only"] != true {
			t.Fatal(call)
		}
		p.send(object{"type": capabilityResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"], "call_id": call["call_id"], "conversation_id": call["conversation_id"], "result": "executed", "output": object{"local_time": "2026-12-12T01:01:01Z"}})
		if event := expectSharedEvent(p, "conversation_event", snap, "3", "outcome"); event["record"].(object)["result"] != "executed" {
			t.Fatal(event)
		}
		read := f.wsCommand("conversation.item.create")["item"].(object)
		if !strings.Contains(read["output"].(string), "01:01:01") {
			t.Fatal(read)
		}
		next = f.wsCommand("response.create")["response"].(object)
	} else if mixed {
		tools, _ := next["tools"].([]any)
		if len(tools) != 1 || tools[0].(object)["name"] != "read_simulator_clock" || next["tool_choice"] != "auto" {
			t.Fatal("expected only the authorized clock read", tools)
		}
		p.reply(5)
		expectSharedEvent(p, "conversation_event", snap, "2", "transcript")
		f.provider(object{"type": "response.created", "response": object{"id": "first-clock", "metadata": next["metadata"]}})
		f.provider(dcsToolTerminal("clock", "read_simulator_clock", "{}"))
		call := p.read("core_relay_invoke")
		if call["capability_id"] != "fixture-clock" || call["read_only"] != true {
			t.Fatal(call)
		}
		clock := object{"status": "current", "data": object{
			"local_date": "2026-12-12", "local": "01:01:01",
			"zulu_date": "2026-12-12", "zulu": "01:01:01", "elapsed": 3661,
		}}
		p.send(object{"type": coreRelayResult, "provider_id": call["provider_id"], "publication_id": call["publication_id"], "call_id": call["call_id"], "conversation_id": call["conversation_id"], "result": "executed", "output": object{"data": clock, "observation": object{"binding": memoryClockBinding(), "scopes": object{"test": "v1"}}}})
		read := f.wsCommand("conversation.item.create")["item"].(object)
		if !strings.Contains(read["output"].(string), "01:01:01") {
			t.Fatal(read)
		}
		next = f.wsCommand("response.create")["response"].(object)
		if event := expectSharedEvent(p, "conversation_event", snap, "3", "outcome"); event["record"].(object)["result"] != "executed" {
			t.Fatal(event)
		}
	}
	if tools, _ := next["tools"].([]any); len(tools) > 0 {
		t.Fatal("reopened tools", tools)
	}
	remoteCount := "1"
	if want == changeHeld || mixed {
		if want == changeHeld && !strings.Contains(item["output"].(string), "skipped") {
			t.Fatal(item)
		}
		if !mixed {
			p.reply(5)
			expectSharedEvent(p, "conversation_event", snap, "2", "transcript")
		}
		f.provider(object{"type": "response.created", "response": object{"id": "answer", "metadata": next["metadata"]}})
		f.provider(responsePCM("answer", pcm))
		p.status(op, false, true)
		p.read("output_audio")
		f.provider(responsePartDone("answer"))
		terminal := responseTerminal("answer")
		answer := "Four. The note was not saved."
		seq := "3"
		if mixed {
			seq = "4"
			answer = "01:01:01. The note was not saved."
			if want == changeCommitted {
				answer = "01:01:01. Saved and synchronized."
				if args == addNote {
					answer = "01:01:01. Saved locally."
				}
			}
		}
		terminal["response"].(object)["output"].([]object)[0]["content"].([]object)[0]["transcript"] = answer
		f.provider(terminal)
		p.read("output_done")
		if event := expectSharedEvent(p, "conversation_event", snap, seq, "transcript"); event["text"] != answer {
			t.Fatal(event)
		}
		f.noCreate()
	}
	if args == recordFeedback && want == changeCommitted {
		var result object
		if json.Unmarshal([]byte(item["output"].(string)), &result) != nil || result["sync_status"] != "pushed" {
			t.Fatal(item)
		}
		remoteCount = "2"
	}
	if controlled {
		if requests.Load() != 1 {
			t.Fatal("expected exactly one memory request")
		}
		return
	}
	if want == "pushed" {
		if memoryGit(t, remote, "rev-parse", "main") != syncOID || memoryGit(t, remote, "show", "main:memories/ordinary.md") != "Blue boat" {
			t.Fatal("missing pushed note")
		}
		remoteCount = "2"
	}
	localCount := "2"
	if blockedEdit {
		localCount = "1"
	}
	if memoryGit(t, remote, "rev-list", "--count", "main") != remoteCount || memoryGit(t, r.Sources[0].Root, "rev-list", "--count", "main") != localCount {
		t.Fatal("no change")
	}
}

func TestExplicitMemoryOfflineGrant(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	j := initialGuideJob(t, r, "offline")
	if err := os.Rename(remote, filepath.Join(t.TempDir(), "away")); err != nil {
		t.Fatal(err)
	}
	if got := j.apply(t.Context(), forgetNote); got != changeCommitted {
		t.Fatal(got)
	}
	requestSync(t, r, "sync", "sync_failed")
	primarySearch(t, r, "bench", 0)
	if got := admittedJob(t, r, "after").apply(t.Context(), addNote); got != changeCommitted {
		t.Fatal(got)
	}
}

func TestExplicitMemoryMovedDuringFetch(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	s := r.Sources[0]
	other := t.TempDir()
	memoryGit(t, other, "clone", remote, ".")
	base := memoryGit(t, s.Root, "rev-parse", "HEAD")
	memoryGit(t, other, "commit", "--allow-empty", "-m", "advertised")
	memoryGit(t, other, "push", "origin", "main")
	s.primary.checkpoint = func(step string) {
		if step == "before-fetch" {
			memoryGit(t, other, "commit", "--allow-empty", "-m", "new tip")
			memoryGit(t, other, "push", "origin", "main")
		}
	}
	requestSync(t, r, "pull", "sync_failed")
	if memoryGit(t, s.Root, "rev-parse", "HEAD") != base {
		t.Fatal("advanced to a superseded tip")
	}
	s.primary.checkpoint = func(step string) {
		if step == "before-fetch" {
			memoryGit(t, s.Root, "switch", "-qc", "other")
		}
	}
	requestSync(t, r, "pull", "checkout_blocked")
	if got := primaryReference(r.snapshot(t.Context(), "")); got.revision != base {
		t.Fatal("failed sync changed baseline")
	}
	memoryGit(t, s.Root, "switch", "-q", "main")
	s.primary.checkpoint = nil
	requestSync(t, r, "pull", "pulled")
}

func TestExplicitMemoryRemoteConflict(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	j := initialGuideJob(t, r, "1")
	other := t.TempDir()
	memoryGit(t, other, "clone", remote, ".")
	memoryWrite(t, filepath.Join(other, "guide.md"), "external")
	memoryGit(t, other, "commit", "-am", "user edit")
	memoryGit(t, other, "push", "origin", "main")
	if got := j.apply(t.Context(), correctNote); got != changeCommitted || !j.source.unblocked() {
		t.Fatal(got)
	}
	local := memoryGit(t, j.source.Root, "rev-parse", "HEAD")
	for _, direction := range []string{"sync", "pull", "push"} {
		requestSync(t, r, direction, "diverged")
		if memoryGit(t, remote, "show", "main:guide.md") != "external" || memoryGit(t, j.source.Root, "rev-parse", "HEAD") != local {
			t.Fatal("divergence modified history")
		}
	}
	// The user resolves the conflict in a separate clone and publishes
	// a descendant of both histories. Rio only fast-forwards to it.
	memoryGit(t, other, "fetch", j.source.Root, "main")
	memoryGit(t, other, "merge", "--no-edit", "-X", "ours", "FETCH_HEAD")
	memoryGit(t, other, "push", "origin", "main")
	requestSync(t, r, "pull", "pulled")
	if memoryGit(t, j.source.Root, "rev-parse", "HEAD") != memoryGit(t, other, "rev-parse", "HEAD") {
		t.Fatal("manual resolution not applied")
	}
}

func TestExplicitMemoryRetarget(t *testing.T) {
	t.Parallel()
	for _, linked := range []bool{false, true} {
		name := "direct"
		if linked {
			name = "configured link"
		}
		t.Run(name, func(t *testing.T) {
			parallelGitTest(t)
			r, remote := changeFixture(t)
			source := r.Sources[0]
			root := source.Root
			if linked {
				alias := filepath.Join(t.TempDir(), "configured")
				if err := os.Symlink(root, alias); err != nil {
					t.Skipf("directory links unavailable: %v", err)
				}
				registration := *source
				ref := *source.SourceRef
				registration.SourceRef = &ref
				registration.Root = alias
				r = memoryFixture(t, &registration)
				root = alias
			}
			j := admittedJob(t, r, "link")
			if !j.source.writeBound() {
				t.Fatal("valid registration declined")
			}
			prior := filepath.Join(t.TempDir(), "original")
			if err := os.Rename(root, prior); err != nil {
				t.Fatal(err)
			}
			target := prior
			if linked {
				target = t.TempDir()
			}
			if err := os.Symlink(target, root); err != nil {
				t.Skipf("directory links unavailable: %v", err)
			}
			if j.source.writeBound() || j.apply(t.Context(), addNote) != changeHeld || memoryGit(t, remote, "rev-parse", "main") != j.base {
				t.Fatal("accepted a retargeted registration")
			}
		})
	}
}

func TestExplicitMemoryOriginOnce(t *testing.T) {
	parallelGitTest(t)
	r, remote, before := aheadFixture(t)
	s := r.Sources[0]
	other := t.TempDir()
	memoryGit(t, other, "clone", "--bare", remote, ".")
	if memoryGit(t, other, "rev-parse", "main") != before {
		t.Fatal("unexpected initial destination")
	}
	// A named origin expands once. Reusing the result as an argument would
	// send the update to a different repository with the same branch tip.
	memoryGit(t, s.Root, "remote", "set-url", "origin", "fixture:memory")
	memoryGit(t, s.Root, "config", "url."+remote+".insteadOf", "fixture:memory")
	memoryGit(t, s.Root, "config", "url."+other+".insteadOf", remote)
	tip := memoryGit(t, s.Root, "rev-parse", "HEAD")
	requestSync(t, r, "push", "pushed")
	if memoryGit(t, other, "rev-parse", "main") != before || tip == before || memoryGit(t, remote, "rev-parse", "main") != tip {
		t.Fatal("publication did not use configured origin")
	}
}

func TestExplicitMemoryInterruptedWithdrawal(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	j := initialGuideJob(t, r, "interrupt")
	stopped := make(chan struct{})
	j.source.primary.checkpoint = func(step string) {
		if step == "marker-synced" {
			close(stopped)
			runtime.Goexit()
		}
	}
	done := make(chan struct{})
	go func() {
		defer close(done)
		j.apply(t.Context(), correctNote)
	}()
	<-done
	select {
	case <-stopped:
	default:
		t.Fatal("did not reach durable marker")
	}
	if j.source.unblocked() || memoryGit(t, remote, "rev-parse", "main") != j.base {
		t.Fatal("invalid interruption point")
	}
	restarted, err := loadMemory(t.Context(), r.Path())
	if err != nil {
		t.Fatal(err)
	}
	if !restarted.Sources[0].unblocked() || !strings.Contains(memoryGit(t, j.source.Root, "show", "main:guide.md"), "blue bench") {
		t.Fatal("stranded withdrawal")
	}
}

func TestExplicitMemoryPrune(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	s := r.Sources[0]
	offline := filepath.Join(t.TempDir(), "offline")
	if err := os.Rename(remote, offline); err != nil {
		t.Fatal(err)
	}
	j := admittedJob(t, r, "retained")
	if got := j.apply(t.Context(), addNote); got != changeCommitted {
		t.Fatal(got)
	}
	memoryGit(t, s.Root, "gc", "--prune=now")
	if err := os.Rename(offline, remote); err != nil {
		t.Fatal(err)
	}
	if _, err := loadMemory(t.Context(), r.Path()); err != nil {
		t.Fatal(err)
	}
	if memoryGit(t, s.Root, "rev-parse", "main") == j.base {
		t.Fatal("pending object lost")
	}
	if memoryGit(t, s.Root, "for-each-ref", "refs/rio/pending/") != "" {
		t.Fatal("retained settled object")
	}
}

func TestExplicitMemoryDispatchDestination(t *testing.T) {
	parallelGitTest(t)
	r, origin, base := aheadFixture(t)
	src := r.Sources[0]
	other := t.TempDir()
	memoryGit(t, other, "clone", "--bare", origin, ".")
	dispatched := false
	src.primary.checkpoint = func(step string) {
		if step == "dispatch" {
			memoryGit(t, src.Root, "remote", "set-url", "origin", other)
			dispatched = true
		}
	}
	requestSync(t, r, "push", "sync_failed")
	if !dispatched || memoryGit(t, other, "rev-parse", "main") != base || memoryGit(t, origin, "rev-parse", "main") != base {
		t.Fatal("candidate reached retargeted destination")
	}
}

func TestExplicitMemoryInterruptedStage(t *testing.T) {
	t.Parallel()
	for _, step := range []string{"marker-created", "journaled"} {
		t.Run(step, func(t *testing.T) {
			parallelGitTest(t)
			r, remote := changeFixture(t)
			j := initialGuideJob(t, r, "stage")
			reached := false
			j.source.primary.checkpoint = func(at string) {
				if at == step {
					reached = true
					runtime.Goexit()
				}
			}
			done := make(chan struct{})
			go func() { defer close(done); j.apply(t.Context(), correctNote) }()
			<-done
			if !reached || memoryGit(t, remote, "rev-parse", "main") != j.base {
				t.Fatal("missed cut point")
			}
			memoryGit(t, j.source.Root, "gc", "--prune=now")
			restarted, err := loadMemory(t.Context(), r.Path())
			if err != nil {
				t.Fatal(err)
			}
			if !restarted.Sources[0].unblocked() || !strings.Contains(memoryGit(t, j.source.Root, "show", "main:guide.md"), "blue bench") {
				t.Fatal("did not recover staged correction")
			}
		})
	}
}

func TestExplicitMemoryReceiverPolicy(t *testing.T) {
	r, remote, base := aheadFixture(t)
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("XDG_CONFIG_HOME", home)
	memoryGit(t, remote, "config", "--file", filepath.Join(home, ".gitconfig"), "core.hooksPath", filepath.ToSlash(home))
	if err := os.WriteFile(filepath.Join(home, "pre-receive"), []byte("#!/bin/sh\ntouch receiver-checked\nexit 1\n"), 0700); err != nil {
		t.Fatal(err)
	}
	requestSync(t, r, "push", "sync_failed")
	if _, err := os.Stat(filepath.Join(remote, "receiver-checked")); err != nil {
		t.Fatal(err)
	}
	if memoryGit(t, remote, "rev-parse", "main") != base {
		t.Fatal("receiver rejected the change but main advanced")
	}
}

func TestExplicitMemoryObjectStore(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	j := admittedJob(t, r, "store")
	s := j.source
	objects := filepath.Join(s.common, "objects")
	moved := filepath.Join(t.TempDir(), "moved")
	before := memoryGit(t, s.Root, "count-objects", "-v")
	if err := os.Rename(objects, moved); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(moved, objects); err != nil {
		t.Skipf("directory links unavailable: %v", err)
	}
	got := j.apply(t.Context(), addNote)
	if got != changeHeld || memoryGit(t, s.Root, "count-objects", "-v") != before || memoryGit(t, remote, "rev-parse", "main") != j.base {
		t.Fatalf("object store changed after admission, result %s", got)
	}
}

func TestExplicitMemoryDispatchPermission(t *testing.T) {
	parallelGitTest(t)
	r, origin := changeFixture(t)
	j := admittedJob(t, r, "grant")
	s := j.source
	s.primary.checkpoint = func(step string) {
		if step == "dispatch" {
			sourceCommand(t, r.Path(), true, "", "permission", s.ID, "read_only")
		}
	}
	if got := j.apply(t.Context(), addNote); got != changeHeld || memoryGit(t, origin, "rev-parse", "main") != j.base {
		t.Fatalf("publication after permission change: %s", got)
	}
	fresh := sourceSnapshot(t, r.Path())
	if !fresh.Sources[0].readable() || fresh.lookup("").changeJob("operation", "next") != nil {
		t.Fatal("read-only grant must retain lookup without offering a change")
	}
}

func TestExplicitMemoryDispatchTip(t *testing.T) {
	parallelGitTest(t)
	r, origin := changeFixture(t)
	j := admittedJob(t, r, "local-tip")
	j.source.primary.checkpoint = func(step string) {
		if step == "dispatch" {
			memoryGit(t, j.source.Root, "commit", "--allow-empty", "-m", "external")
		}
	}
	if got := j.apply(t.Context(), addNote); got != changeHeld || memoryGit(t, origin, "rev-parse", "main") != j.base || memoryGit(t, j.source.Root, "rev-parse", "main") == j.base {
		t.Fatalf("local tip advanced before dispatch: %s", got)
	}
}

func TestExplicitMemoryCommittedMatches(t *testing.T) {
	parallelGitTest(t)
	p, origin := changeRepositories(t)
	root := p.Root
	duplicate := filepath.Join(root, "duplicate.md")
	memoryWrite(t, duplicate, "red bench")
	memoryGit(t, root, "add", "duplicate.md")
	memoryGit(t, root, "commit", "-m", "second match")
	memoryGit(t, root, "push", "origin", "main")
	r := memoryFixture(t, p)
	j := admittedJob(t, r, "duplicate")
	if err := os.Remove(duplicate); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(filepath.Join(root, "guide.md"), duplicate); err != nil {
		t.Skipf("file links unavailable: %v", err)
	}
	if got := j.apply(t.Context(), forgetNote); got != changeClarify || memoryGit(t, origin, "rev-parse", "main") != j.base {
		t.Fatalf("ambiguous committed excerpt: %s", got)
	}
}

func TestExplicitMemoryCancelSync(t *testing.T) {
	r, _ := changeFixture(t)
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	s := r.Sources[0]
	memoryGit(t, s.Root, "remote", "set-url", "origin", "git://"+ln.Addr().String()+"/memory")
	j := admittedJob(t, r, "cancel")
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	done := make(chan string, 1)
	go func() { done <- j.synchronize(ctx, `{"action":"pull"}`) }()
	accepted := make(chan net.Conn, 1)
	go func() {
		conn, _ := ln.Accept()
		accepted <- conn
	}()
	select {
	case err := <-done:
		t.Fatalf("sync finished before connecting: %v", err)
	case conn := <-accepted:
		if conn == nil {
			t.Fatal("accept failed")
		}
		defer conn.Close()
		cancel()
		<-done
	}
	db, err := s.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	if !s.unblocked() {
		t.Fatal("unexpected hold")
	}
}
func TestExplicitMemoryConversationTarget(t *testing.T) {
	t.Parallel()
	for _, tc := range []struct{ name, args, want string }{
		{"correct", correctNote, "blue bench"},
		{"forget", forgetNote, ""},
		{"stale", correctNote, ""},
		{"revoked", forgetNote, ""},
	} {
		t.Run(tc.name, func(t *testing.T) {
			parallelGitTest(t)
			s, origin := changeRepositories(t)
			const original = "# Park\n## East\nred bench\n## West\nnear red bench today\n"
			memoryWrite(t, filepath.Join(s.Root, "park.md"), original)
			memoryWrite(t, filepath.Join(s.Root, "broken.md"), "\xff")
			memoryGit(t, s.Root, "add", "park.md", "broken.md")
			memoryGit(t, s.Root, "commit", "-m", "duplicate and unrelated unreadable document")
			memoryGit(t, s.Root, "push", "origin", "main")
			r := memoryFixture(t, s)
			base := memoryGit(t, origin, "rev-parse", "main")
			service := &voiceService{memory: r, operation: &voiceOperation{state: conversation{id: "operation"}}}
			service.config.mode = "general"
			prior := service.admitMemory(&inputLease{utterance: 1})
			// Correct and forget exercise the actual partial search. For the
			// stale and revoked cases only the pre-transition input is fixed.
			var input guideInputs
			if tc.name == "stale" || tc.name == "revoked" {
				src := r.Sources[0]
				input = guideInputs{src: {revision: base, body: "# Station\n\n## Lobby\nred bench\n",
					extra: map[string]string{"broken.md": "\xff", "park.md": original}}}
				prior.lookup.reader = input
			}
			result := prior.lookup.call(t.Context(), "memory_search", `{"query":"red bench"}`)
			prior.lookup.reader = nil
			if !prior.bindSources() || !prior.lookup.verifyReply(t.Context(), result) || result["partial"] != true {
				t.Fatal(result)
			}
			var target string
			for _, h := range result["matches"].([]memoryHit) {
				if h.Section == "West" {
					target = h.Target
				}
			}
			if target == "" {
				t.Fatal("no verified West citation")
			}
			service.operation.generalMemory = prior.scope
			job := service.admitMemory(&inputLease{utterance: 2}).change
			if job == nil || job.base != base {
				t.Fatal("missing original revision")
			}
			if input != nil {
				job.lookup.reader = input
			}
			if job.apply(t.Context(), tc.args) != changeClarify {
				t.Fatal("guessed from partial results")
			}
			job.lookup.reader = nil
			withTarget := func(id string) string {
				return strings.TrimSuffix(tc.args, "}") + `,"target":"` + id + `"}`
			}
			if job.apply(t.Context(), withTarget("park.md")) != changeClarify {
				t.Fatal("accepted a model path")
			}
			switch tc.name {
			case "stale":
				memoryGit(t, s.Root, "commit", "--allow-empty", "-m", "external change")
			case "revoked":
				sourceCommand(t, r.Path(), true, "", "permission", s.ID, "read_only")
			}
			got := job.apply(t.Context(), withTarget(target))
			if tc.name == "stale" || tc.name == "revoked" {
				if got != changeHeld || memoryGit(t, origin, "rev-parse", "main") != base {
					t.Fatal(got)
				}
				return
			}
			if got != changeCommitted || prior.scope.valid() {
				t.Fatal(got)
			}
			want := strings.TrimSpace(strings.Replace(original, "near red bench today", "near "+tc.want+" today", 1))
			if memoryGit(t, r.Sources[0].Root, "show", "main:park.md") != want || memoryGit(t, r.Sources[0].Root, "diff", "--name-only", base, "main") != "park.md" {
				t.Fatal("changed another passage or document")
			}
		})
	}
}

// Use the ordinary proposal decoder, line matcher and edit planner against
// fixed text. ConversationTarget covers verified replies and publication.
type editDocument struct{ path, body string }

func planExcerpt(t *testing.T, raw string, limit int, cite bool, docs ...editDocument) (memoryPatch, error) {
	t.Helper()
	ref := maintenancePin(t)
	s := ref.source
	m := &memoryLookup{left: s.registry.Limits, sources: []*memorySource{s}}
	if limit > 0 {
		m.left.Hits = limit
	}
	j := memoryJob{source: s, base: ref.revision}
	search := func(args string) object {
		proposal, ok := m.proposal("memory_search", []byte(args))
		if !ok || proposal.target != s.ID {
			t.Fatalf("invalid search: %s", args)
		}
		remaining := m.left.Output - 48
		for _, d := range docs {
			if err := m.matchDocument(t.Context(), s, d.path, ref.revision, proposal.query, []byte(d.body), &remaining); err != nil {
				if limit != 1 || len(m.hits) != 1 {
					t.Fatal(err)
				}
				return object{"matches": m.hits, "partial": true}
			}
		}
		if limit == 1 {
			t.Fatal("expected a partial search")
		}
		return object{"matches": m.hits}
	}
	read := func(path string) ([]byte, string, error) {
		for _, d := range docs {
			if d.path == path {
				return []byte(d.body), ref.revision, nil
			}
		}
		t.Fatalf("unexpected document %s", path)
		return nil, "", errMemory
	}
	if cite {
		args, _ := json.Marshal(object{"source": s.ID, "query": "East gate"})
		search(string(args))
		if len(m.hits) != 2 || m.hits[0].Target == "" || m.hits[0].First != m.hits[0].Last {
			t.Fatal(m.hits)
		}
		j.targets = &m.hits
		raw = strings.TrimSuffix(raw, "}") + `,"target":"` + m.hits[0].Target + `"}`
		search = func(string) object { t.Fatal("searched again after citation"); return nil }
	}
	e, ok := parseMemoryEdit(raw)
	if !ok {
		t.Fatal(raw)
	}
	return j.editPassage(e, search, read, func(string) (string, error) { return "100644", nil })
}

func TestExplicitMemoryHeading(t *testing.T) {
	t.Parallel()
	docs := []editDocument{{"guide.md", "# Station\nred bench\n"}, {"park.md", "# Park\nred bench\n"}}
	if p, err := planExcerpt(t, correctNote, 0, false, docs...); err != errMemory || p.path != "" {
		t.Fatal(p, err)
	}
	p, err := planExcerpt(t, `{"action":"correct","original":"red bench","text":"green bench","heading":"Park"}`, 0, false, docs...)
	if err != nil || p.path != "park.md" || string(p.data) != "# Park\ngreen bench\n" {
		t.Fatal(p, err)
	}
}

func TestExplicitMemoryRestoredRead(t *testing.T) {
	parallelGitTest(t)
	s, _ := changeRepositories(t)
	root := s.Root
	const guide = "# Station\n## Lobby\nred bench\nred bench\n"
	memoryWrite(t, filepath.Join(root, "guide.md"), guide)
	memoryGit(t, root, "commit", "-am", "two identical lines")
	memoryGit(t, root, "push", "origin", "main")
	r := memoryFixture(t, s)
	turn := primarySearch(t, r, "Lobby", 1)
	searchID := turn.lookup.hits[0].Target
	reply := turn.lookup.call(t.Context(), "memory_read", `{"match":1,"first":4,"last":4}`)
	if !turn.lookup.verifyReply(t.Context(), reply) || reply["text"] != "red bench" {
		t.Fatal(reply)
	}
	h := reply["citation"].(memoryHit)
	if h.Target == "" || h.Target == searchID {
		t.Error("narrowed read reused section identity")
	}
	service := &voiceService{memory: r, config: serviceConfig{mode: "general"}}
	service.shared.Open()
	for i, scope := range []*memoryScope{priorSearch(t, r, "Station", "guide.md", 1, guideInput{body: guide}).scope, turn.scope} {
		service.recordExchange(object{"type": "transcript", "speaker": "rio", "text": "Lobby seating", "final": true}, scope, uint64(i+1))
	}
	op := &voiceOperation{sharedID: service.shared.ID(), origin: &voiceAttachment{attachment: &attachment{shared: true}}, state: conversation{id: "replacement"}}
	history := service.workingHistory(op)
	if !strings.Contains(history.text, h.Target) || strings.Contains(history.text, "red bench") {
		t.Errorf("expected citation metadata only: %s", history.text)
	}
	op.generalMemory = history.scope
	service.operation = op
	job := service.admitMemory(&inputLease{utterance: 1}).change
	args := strings.TrimSuffix(correctNote, "}") + `,"target":"` + h.Target + `"}`
	if got := job.apply(t.Context(), args); got != changeCommitted || memoryGit(t, r.Sources[0].Root, "show", "main:guide.md") != "# Station\n## Lobby\nred bench\nblue bench" {
		t.Fatal(got)
	}
	if history.scope.valid() || strings.Contains(service.workingHistory(op).text, h.Target) {
		t.Fatal("withdrawn citation survived")
	}
}

func TestExplicitMemoryMultiline(t *testing.T) {
	t.Parallel()
	const note = "# Trip\nEast gate\nGreen pass\nEast gate\nBlue pass\nKeep this\n"
	const args = `{"action":"forget","original":"East gate\nBlue pass","text":"","heading":"Trip"}`
	p, err := planExcerpt(t, args, 0, false, editDocument{"guide.md", note})
	if err != nil || p.path != "guide.md" || string(p.data) != "# Trip\nEast gate\nGreen pass\n\nKeep this\n" {
		t.Fatal(p, err)
	}
}

func TestExplicitMemorySingleLineSpace(t *testing.T) {
	t.Parallel()
	const note = "# Trip\nEast gate opens\nEast gateway stays closed\n"
	const args = `{"action":"correct","original":"East gate ","text":"West gate "}`
	p, err := planExcerpt(t, args, 0, false, editDocument{"guide.md", note})
	if err != nil || p.path != "guide.md" || string(p.data) != "# Trip\nWest gate opens\nEast gateway stays closed\n" {
		t.Fatal(p, err)
	}
}

func TestExplicitMemoryIndentedMultiline(t *testing.T) {
	t.Parallel()
	const original = "  East gate\n  Blue pass"
	const args = `{"action":"correct","original":"  East gate\n  Blue pass","text":"  West gate\n  Green pass"}`
	for _, tc := range []struct{ name, other string }{
		{"unique", "East gate\n  Blue pass"},
		{"ambiguous", original},
		{"partial", "  East gate\n  Red pass"},
		{"cited", "  East gate\n  Red pass"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			t.Parallel()
			note := "# Trip\n- Checklist\n" + original + "\n- Other\n" + tc.other + "\nKeep this\n"
			limit := 0
			if tc.name == "partial" {
				limit = 1
			}
			p, err := planExcerpt(t, args, limit, tc.name == "cited", editDocument{"guide.md", note})
			if tc.name != "unique" {
				if err != errMemory || p.path != "" {
					t.Fatalf("expected no patch: %+v %v", p, err)
				}
				return
			}
			want := strings.Replace(note, original, "  West gate\n  Green pass", 1)
			if err != nil || p.path != "guide.md" || string(p.data) != want {
				t.Fatalf("unexpected patch %q: %v", p.data, err)
			}
		})
	}
}

func TestExplicitMemoryPendingBaseSkipsLock(t *testing.T) {
	r, _ := changeFixture(t)
	j := admittedJob(t, r, "pending")
	s := j.source
	db, err := s.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	if _, err := s.withdrawLocked(t.Context(), j.base, "guide.md", ""); err != nil {
		t.Fatal(err)
	}
	ref := memoryReference{source: s, revision: j.base}
	synctest.Test(t, func(t *testing.T) {
		ctx, cancel := context.WithTimeout(t.Context(), 100*time.Millisecond)
		defer cancel()
		ref.reconcileSynced(ctx)
		if ctx.Err() != nil {
			t.Fatal("waited on the active writer at the unchanged base")
		}
	})
}

func TestExplicitMemoryLostLegacyReceipt(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	j := admittedJob(t, r, "legacy-lost")
	ctx, s := t.Context(), j.source
	c := memoryCandidate{Job: j.id, Base: j.base, Repository: s.repositoryKey(remote), Grant: s.writeGrant(), Generation: j.generation, Branch: s.Branch, Attempted: true}
	if err := c.build(ctx, s, memoryPatch{"guide.md", "100644", []byte("blue bench")}); err != nil {
		t.Fatal(err)
	}
	db, err := s.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	w, err := s.withdrawLocked(ctx, c.Base, c.Path, c.Blob)
	c.Withdrawal = &w
	if err != nil || !c.pin(ctx, s) || c.save(db) != nil {
		db.Close()
		t.Fatal("fixture", err)
	}
	db.Close()
	// The old publisher sent the commit but lost its receipt before restart.
	memoryGit(t, s.Root, "push", "origin", c.Commit+":refs/heads/main")
	restarted, err := loadMemory(ctx, r.Path())
	if err != nil || restarted.Sources[0].unblocked() {
		t.Fatal("remote alone cannot clear a local hold", err)
	}
	memoryGit(t, s.Root, "pull", "--ff-only", "origin", "main")
	memoryGit(t, s.Root, "commit", "--allow-empty", "-m", "later change")
	memoryGit(t, s.Root, "remote", "remove", "origin")
	restarted, err = loadMemory(ctx, r.Path())
	if err != nil || !restarted.Sources[0].unblocked() {
		t.Fatal("hold after local recovery", err)
	}
	primarySearch(t, restarted, "blue bench", 1)
	if memoryGit(t, remote, "rev-parse", "main") != c.Commit {
		t.Fatal("recovery pushed local history")
	}
}

func TestMemoryWithdrawalStartupBindings(t *testing.T) {
	t.Parallel()
	for _, mode := range []string{"disabled", "journal", "history", "deleted", "descendant"} {
		t.Run(mode, func(t *testing.T) {
			parallelGitTest(t)
			p := primaryFixture(t)
			p.Permission = "read_write"
			git := func(args ...string) string { return memoryGit(t, p.Root, args...) }
			original := git("rev-parse", "HEAD")
			git("branch", "reference")
			ref := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "reference", Root: p.Root}}
			if mode == "disabled" {
				ref.Disabled = true
				ref.Root = filepath.Join(t.TempDir(), "alias")
				if err := os.Symlink(p.Root, ref.Root); err != nil {
					if runtime.GOOS != "windows" {
						t.Fatal(err)
					}
					ref.Root = strings.ToUpper(p.Root)
					if _, err := os.Stat(ref.Root); err != nil || ref.Root == p.Root {
						t.Skip("directory aliases unavailable")
					}
				}
			}
			name := memoryConfig(t, p, ref)
			r := sourceSnapshot(t, name)
			if got := initialGuideJob(t, r, "forget").apply(t.Context(), forgetNote); got != "committed_reconciliation_pending" {
				t.Fatal(got)
			}
			if mode == "disabled" {
				if sourceSnapshot(t, name).Sources[0].unblocked() {
					t.Fatal("disabled alias released")
				}
				sourceCommand(t, name, true, "", "enable", ref.ID)
				primarySearch(t, sourceSnapshot(t, name), "red bench", 0)
				return
			}
			if mode == "deleted" || mode == "descendant" {
				git("branch", "-D", "reference")
				if mode == "descendant" {
					git("branch", "reference/archive", original)
				}
				next := sourceSnapshot(t, name)
				if !next.Sources[0].unblocked() {
					t.Fatal("missing Secondary blocked recovery")
				}
				if mode == "descendant" {
					git("branch", "-D", "reference/archive")
				}
				git("branch", "reference", original)
				if _, ok := next.snapshot(t.Context(), "")[next.Sources[1]]; ok {
					t.Fatal("absent branch was re-resolved")
				}
				primarySearch(t, next, "red bench", 0)
				return
			}
			clean := git("rev-parse", "HEAD")
			git("update-ref", "refs/heads/reference", clean)
			if mode == "history" {
				git("commit", "--allow-empty", "-qm", "later")
			}
			next, err := readRegistrations(name)
			if err != nil || next.bindSources(t.Context(), false) != nil {
				t.Fatal("bind failed", err)
			}
			src := next.Sources[0]
			moved := false
			src.primary.checkpoint = func(step string) {
				if step == "withdrawal-verified" {
					git("update-ref", "refs/heads/reference", original, clean)
					moved = true
				}
			}
			src.recoverChanges(t.Context())
			next.initializeBaselines(t.Context(), nil)
			if !moved || !src.unblocked() {
				t.Fatal("missed recovery")
			}
			if base := next.Sources[1].baseline.Load(); base == nil || base.commit != clean {
				t.Fatal("startup replaced the verified pin", base)
			}
			primarySearch(t, next, "red bench", 0)
		})
	}
}

func TestMemoryWithdrawalAcrossBranches(t *testing.T) {
	t.Parallel()
	for _, variant := range []string{"clean", "alias"} {
		t.Run(variant, func(t *testing.T) {
			parallelGitTest(t)
			p := primaryFixture(t)
			p.Permission = "read_write"
			git := func(args ...string) string { return memoryGit(t, p.Root, args...) }
			git("switch", "-qc", "reference")
			if variant == "clean" {
				git("rm", "guide.md")
			}
			memoryWrite(t, filepath.Join(p.Root, "park.md"), "park bench")
			git("add", "park.md")
			git("commit", "-qm", "park")
			pinned := git("rev-parse", "HEAD")
			git("switch", "-q", "main")
			ref := &memorySource{SourceRef: &sources.SourceRef{ID: "notes", Kind: "git", Branch: "reference", Root: p.Root, Activity: "tour", Permission: "read_only"}}
			name := memoryConfig(t, p, ref)
			r := sourceSnapshot(t, name)
			lookup := func(q string, want int) *memoryLookup {
				t.Helper()
				r.Limits.Millis = 60000
				m := r.lookup("tour")
				result := m.call(t.Context(), "memory_search", `{"query":"`+q+`"}`)
				if len(m.hits) != want || !m.verifyReply(t.Context(), result) {
					t.Fatalf("%s: %v", q, result)
				}
				return m
			}
			old := lookup("park", 1)
			want := changeCommitted
			if variant == "alias" {
				want = "committed_reconciliation_pending"
			}
			if got := initialGuideJob(t, r, "forget").apply(t.Context(), forgetNote); got != want {
				t.Fatalf("got %s want %s", got, want)
			}
			check := func() {
				t.Helper()
				// The common token must match exactly the independent path.
				// A visible original or alias would add a second result.
				hit := lookup("bench", 1).hits[0]
				if hit.source != r.Sources[1] || hit.Path != "park.md" || hit.Version != pinned || r.Sources[1].Permission != "read_only" {
					t.Fatal("registration changed")
				}
				if old.call(t.Context(), "memory_read", `{"match":1}`)["text"] != nil {
					t.Fatal("prior handle revived")
				}
			}
			check()
			r = sourceSnapshot(t, name)
			check()
			if r.Sources[0].unblocked() != (variant == "clean") {
				t.Fatal("unexpected recovery state")
			}
			git("switch", "-q", "reference")
			memoryWrite(t, filepath.Join(p.Root, "guide.md"), "fresh bench")
			git("add", "guide.md")
			git("commit", "-qm", "independent evidence")
			advanced := git("rev-parse", "HEAD")
			git("switch", "-q", "main")
			check()
			r = sourceSnapshot(t, name)
			if !r.Sources[0].unblocked() {
				t.Fatal("recovery did not finish")
			}
			// Both paths must now be visible at the new tip. Read the new
			// guide through its own match so an old alias cannot stand in for it.
			m := lookup("bench", 2)
			park, fresh := m.hits[0], m.hits[1]
			if park.Path != "park.md" {
				park, fresh = fresh, park
			}
			read := m.call(t.Context(), "memory_read", fmt.Sprintf(`{"match":%d}`, fresh.Match))
			if !m.verifyReply(t.Context(), read) || read["text"] != "fresh bench" || read["citation"] == nil {
				t.Fatal(read)
			}
			if park.Path != "park.md" || fresh.Path != "guide.md" || park.source != r.Sources[1] || fresh.source != r.Sources[1] || park.Version != advanced || fresh.Version != advanced || r.Sources[1].Permission != "read_only" {
				t.Fatal(park, fresh)
			}
			lookup("red bench", 0)
		})
	}
}

func TestExplicitMemoryIndependentAfterCorrection(t *testing.T) {
	parallelGitTest(t)
	p, _ := changeRepositories(t)
	root := p.Root
	// An identical blob keeps the suppression marker active after correction.
	memoryWrite(t, filepath.Join(root, "copy.txt"), memoryGit(t, root, "show", "main:guide.md")+"\n")
	memoryGit(t, root, "add", "copy.txt")
	memoryGit(t, root, "commit", "-m", "same blob")
	memoryGit(t, root, "push", "origin", "main")
	r := memoryFixture(t, p)
	j := admittedJob(t, r, "correct")
	j.lookup.reader = guideInputs{j.source: {revision: j.base, body: initialGuide, extra: map[string]string{"copy.txt": initialGuide}}}
	if got := j.apply(t.Context(), correctNote); got != "committed_reconciliation_pending" {
		t.Fatal(got)
	}
	r, err := loadMemory(t.Context(), r.Path())
	if err != nil {
		t.Fatal(err)
	}
	if got := admittedJob(t, r, "independent").apply(t.Context(), addNote); got != changeCommitted {
		t.Fatal(got)
	}
	primarySearch(t, r, "red bench", 0)
	primarySearch(t, r, "Blue boat", 1)
}

func TestExplicitMemoryLegacyRecovery(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	j := admittedJob(t, r, "legacy")
	ctx, s := t.Context(), j.source
	c := memoryCandidate{Job: j.id, Base: j.base, Repository: s.repositoryKey(remote), Grant: s.writeGrant(), Generation: j.generation, Branch: s.Branch}
	if err := c.build(ctx, s, memoryPatch{"legacy.md", "100644", []byte("old pending task")}); err != nil {
		t.Fatal(err)
	}
	db, err := s.lockRecovery()
	if err != nil {
		t.Fatal(err)
	}
	if !c.pin(ctx, s) || c.save(db) != nil {
		db.Close()
		t.Fatal("fixture")
	}
	db.Close()
	if _, err := loadMemory(ctx, r.Path()); err != nil {
		t.Fatal(err)
	}
	if memoryGit(t, s.Root, "rev-parse", "HEAD") != j.base || memoryGit(t, remote, "rev-parse", "main") != j.base || memoryGit(t, s.Root, "rev-parse", "refs/rio/pending/"+c.Job) != c.Commit {
		t.Fatal("legacy job was replayed or lost")
	}
}

func TestExplicitMemorySyncArguments(t *testing.T) {
	// Invalid requests must be rejected before any checkout access.
	j := &memoryJob{}
	for _, raw := range []string{`{"action":"merge"}`, `{"action":"push","force":true}`, `{"action":"pull","origin":"other"}`, `{"action":"push","action":"pull"}`} {
		if j.synchronize(t.Context(), raw) != changeClarify {
			t.Fatal(raw)
		}
	}
}

func TestExplicitMemoryAdoptExternalTip(t *testing.T) {
	parallelGitTest(t)
	r, remote := changeFixture(t)
	s := r.Sources[0]
	before := initialGuideScope(t, r)
	memoryWrite(t, filepath.Join(s.Root, "guide.md"), "external change")
	memoryGit(t, s.Root, "commit", "-qam", "external")
	memoryGit(t, s.Root, "push", "origin", "main")
	memoryGit(t, s.Root, "remote", "remove", "origin")
	requestSync(t, r, "sync", "origin_unavailable")
	primarySearch(t, r, "bench", 1)
	if got := admittedJob(t, r, "stale-write").apply(t.Context(), addNote); got != changeHeld {
		t.Fatal(got)
	}
	memoryGit(t, s.Root, "remote", "add", "origin", remote)
	requestSync(t, r, "sync", "up_to_date")
	primarySearch(t, r, "external change", 1)
	if !before.scope.valid() || before.scope.reusable(r.snapshot(t.Context(), "")) {
		t.Fatal("turn lifetime")
	}
	restore := hideCommit(t, s.Root)
	if got := r.lookup("").changeJob("operation", "unreadable"); got != nil {
		t.Fatal("unreadable commit admitted for first save")
	}
	restore()
	primarySearch(t, r, "external change", 1)
}

func TestExplicitMemoryRecoveredAddRetry(t *testing.T) {
	parallelGitTest(t)
	r, _ := changeFixture(t)
	j := admittedJob(t, r, "recovered-add")
	s := j.source
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	s.primary.checkpoint = func(step string) {
		if step == "dispatch" {
			memoryGit(t, s.Root, "merge", "--ff-only", "--quiet", "refs/rio/pending/"+j.id)
			cancel()
		}
	}
	if got := j.apply(ctx, addNote); got != changeHeld {
		t.Fatalf("initial status: %s", got)
	}
	s.primary.checkpoint = nil
	tip := memoryGit(t, s.Root, "rev-parse", "HEAD")
	if tip == j.base {
		t.Fatal("candidate not merged")
	}
	if got := j.apply(t.Context(), addNote); got != changeCommitted {
		t.Fatalf("retry: %s", got)
	}
	primarySearch(t, r, "Blue boat", 1)
	if got := j.apply(t.Context(), addNote); got != changeCommitted {
		t.Fatalf("receipt retry: %s", got)
	}
	if memoryGit(t, s.Root, "rev-parse", "HEAD") != tip {
		t.Fatal("duplicate publication")
	}
	if got := admittedJob(t, r, "second-add").apply(t.Context(), `{"action":"add","original":"","text":"Green plane"}`); got != changeCommitted {
		t.Fatalf("subsequent save: %s", got)
	}
	primarySearch(t, r, "Green plane", 1)
	newer := s.baseline.Load().commit
	memoryGit(t, s.Root, "reset", "--hard", tip)
	if got := j.apply(t.Context(), addNote); got != changeCommitted {
		t.Fatalf("acknowledged retry: %s", got)
	}
	if got := s.baseline.Load().commit; got != newer {
		t.Fatalf("acknowledged retry changed baseline: %s", got)
	}
}

func TestExplicitMemoryRecoveredAddPreservesNewerBaseline(t *testing.T) {
	parallelGitTest(t)
	r, _ := changeFixture(t)
	j := admittedJob(t, r, "rewound-add")
	s := j.source
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	s.primary.checkpoint = func(step string) {
		if step == "dispatch" {
			memoryGit(t, s.Root, "merge", "--ff-only", "--quiet", "refs/rio/pending/"+j.id)
			cancel()
		}
	}
	if got := j.apply(ctx, addNote); got != changeHeld {
		t.Fatalf("initial status: %s", got)
	}
	s.primary.checkpoint = nil
	tip := memoryGit(t, s.Root, "rev-parse", "HEAD")
	memoryGit(t, s.Root, "commit", "--allow-empty", "-m", "newer")
	newer := memoryGit(t, s.Root, "rev-parse", "HEAD")
	if !s.adopt(newer) {
		t.Fatal("adopt newer baseline")
	}
	memoryGit(t, s.Root, "reset", "--hard", tip)
	if got := j.apply(t.Context(), addNote); got != changeHeld {
		t.Fatalf("rewound retry: %s", got)
	}
	if got := s.baseline.Load().commit; got != newer {
		t.Fatalf("baseline = %s, want %s", got, newer)
	}
}
