package voice

import (
	"crypto/sha256"
	"fmt"
	"golang.org/x/sys/windows"
	"os"
	"path/filepath"
	"testing"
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
	sourceCommand(t, name, false, "replacement", "edit", a.ID, sourceSnapshot(t, name).Revision, "guide.md", fmt.Sprintf("%x", sha256.Sum256(before)))
	after, err := os.ReadFile(path)
	if err != nil || string(before) != string(after) {
		t.Fatal("restricted document changed")
	}
	if entries, err := os.ReadDir(a.Root); err != nil || len(entries) != 1 {
		t.Fatal("staging file left behind")
	}
}
