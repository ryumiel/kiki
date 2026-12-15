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

	"golang.org/x/sys/windows"
)

func TestMemoryProtectedEdit(t *testing.T) {
	a := memoryStation(t, "notes", "restricted")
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
	args := []string{"edit", a.ID, sourceSnapshot(t, name).Revision, "guide.md", fmt.Sprintf("%x", sha256.Sum256(before))}
	if err := ManageSources(t.Context(), name, args, strings.NewReader("replacement"), io.Discard); !errors.Is(err, errDocumentProtection) {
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
