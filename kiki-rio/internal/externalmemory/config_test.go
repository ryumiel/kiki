package externalmemory

import (
	"path/filepath"
	"testing"
)

func TestExternalMemorySSHRequiresDedicatedIdentityAndTrust(t *testing.T) {
	root := t.TempDir()
	config := Config{
		Repository: "ssh://git@memory.example.invalid/repository",
		Branch:     "main", Path: "preferences.md", StateFile: filepath.Join(root, "memory.db"),
	}
	if err := config.validate(); err == nil {
		t.Fatal("SSH accepted inherited identity and host settings")
	}
	config.SSH = &SSH{IdentityFile: filepath.Join(root, "private key"), KnownHostsFile: filepath.Join(root, "known hosts")}
	if err := config.validate(); err != nil {
		t.Fatal(err)
	}
	config.SSH.IdentityFile = filepath.Join(root, "$MORE_KEYS")
	if err := config.validate(); err == nil {
		t.Fatal("SSH accepted an expandable key path")
	}
	config.SSH.IdentityFile = "relative-key"
	if err := config.validate(); err == nil {
		t.Fatal("SSH accepted a relative key path")
	}
}
