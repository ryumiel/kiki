package voice

import (
	"crypto/sha256"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/ryumiel/kiki/kiki-rio/internal/sources"
	"golang.org/x/sys/windows"
)

func TestMemoryPrimaryCaseMismatch(t *testing.T) {
	p, _ := changeRepositories(t)
	git := func(args ...string) string { return memoryGit(t, p.Root, args...) }
	path := filepath.Join(p.Root, "guide.md")
	before := git("rev-parse", "HEAD")
	memoryWrite(t, path, "external")
	git("commit", "-qam", "external")
	git("push", "origin", "main")
	git("reset", "--hard", before)
	r := memoryFixture(t, p)
	job := admittedJob(t, r, "pull")

	// HEAD still spells the registered name but Git now opens MAIN.
	git("branch", "-m", "temporary")
	git("branch", "-m", "MAIN")
	git("symbolic-ref", "HEAD", "refs/heads/main")
	refs := func() string { return git("for-each-ref", "--format=%(refname) %(objectname)", "refs/heads") }
	want := "refs/heads/MAIN " + before
	if refs() != want || git("rev-parse", "HEAD") != before {
		t.Fatal("expected a case-folded loose ref")
	}
	text, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	if got := job.synchronize(t.Context(), `{"action":"pull"}`); got != "checkout_blocked" {
		t.Errorf("pull returned %s", got)
	}
	if after, err := os.ReadFile(path); err != nil || string(after) != string(text) {
		t.Errorf("document after pull: %q, %v", after, err)
	}
	if got := refs(); got != want {
		t.Errorf("branches after pull: %s", got)
	}
	if sourceSnapshot(t, r.Path()).Sources[0].baseline.Load() != nil {
		t.Fatal("restart treated an existing branch as unborn")
	}
}

func TestMemoryProtectedEdit(t *testing.T) {
	g := newGitRequests(t)
	a := stationFiles(t, "notes", "restricted")
	gitDirectory(t, a)
	pin := strings.Repeat("a", 40)
	a.Permission = "read_write"
	name := memoryConfig(t, a)
	path := filepath.Join(a.Root, "guide.md")
	user, err := windows.GetCurrentProcessToken().GetTokenUser()
	if err != nil {
		t.Fatal(err)
	}
	desc, err := windows.SecurityDescriptorFromString("D:P(A;;FA;;;" + user.User.Sid.String() + ")")
	if err != nil {
		t.Fatal(err)
	}
	acl, _, err := desc.DACL()
	if err != nil {
		t.Fatal(err)
	}
	if err := windows.SetNamedSecurityInfo(path, windows.SE_FILE_OBJECT, windows.DACL_SECURITY_INFORMATION|windows.PROTECTED_DACL_SECURITY_INFORMATION, nil, nil, acl, nil); err != nil {
		t.Fatal(err)
	}
	before, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	g.editChecks(a.Root, pin, 3)
	args := []string{"edit", a.ID, commandRegistration(t, name).Revision, "guide.md", fmt.Sprintf("%x", sha256.Sum256(before))}
	if err := sources.Manage(g.context(), name, args, strings.NewReader("replacement"), io.Discard, SourceStorage{}); !errors.Is(err, errDocumentProtection) {
		t.Fatalf("expected safe refusal explaining file protection, got %v", err)
	}
	after, err := os.ReadFile(path)
	if err != nil || string(before) != string(after) {
		t.Fatal("restricted document changed")
	}
	if entries, err := os.ReadDir(a.Root); err != nil || len(entries) != 2 || entries[0].Name() != ".git" || entries[1].Name() != "guide.md" {
		t.Fatal("staging file left behind")
	}
}
