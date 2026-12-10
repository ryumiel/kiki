// Package testfixture creates a dedicated local authority with synthetic data.
package testfixture

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

const (
	Path        = "preferences/replies.md"
	WorkerName  = "Memory Fixture Worker"
	WorkerEmail = "worker@example.invalid"
)

type Repository struct {
	Origin string
	Human  string
	t      *testing.T
}

func New(t *testing.T) Repository {
	t.Helper()
	root := t.TempDir()
	repo := Repository{Origin: filepath.Join(root, "origin.git"), Human: filepath.Join(root, "human"), t: t}
	repo.Git(root, "init", "--bare", "--template=", "--initial-branch=main", repo.Origin)
	repo.Git(root, "init", "--template=", "--initial-branch=main", repo.Human)
	repo.Git(repo.Human, "config", "user.name", "Fixture Human")
	repo.Git(repo.Human, "config", "user.email", "human@example.invalid")
	repo.Git(repo.Human, "config", "core.autocrlf", "false")
	repo.Git(repo.Origin, "config", "receive.denyNonFastForwards", "true")
	repo.Write("notes.md", "# Synthetic notes\n")
	repo.Edit("# Reply preferences\n\nReply detail: brief\n\nThis line stays local.\n")
	return repo
}

func (r Repository) Edit(markdown string) string {
	r.t.Helper()
	r.Write(Path, markdown)
	return r.Commit()
}

func (r Repository) Write(path, markdown string) {
	r.t.Helper()
	destination := filepath.Join(r.Human, path)
	if err := os.MkdirAll(filepath.Dir(destination), 0700); err != nil {
		r.t.Fatal(err)
	}
	if err := os.WriteFile(destination, []byte(markdown), 0600); err != nil {
		r.t.Fatal(err)
	}
}

func (r Repository) Commit() string {
	r.t.Helper()
	r.Git(r.Human, "add", "--all")
	r.Git(r.Human, "commit", "-m", "Edit synthetic memory")
	r.Git(r.Human, "push", r.Origin, "HEAD:refs/heads/main")
	return r.Head()
}

func (r Repository) Head() string {
	r.t.Helper()
	return r.Git(r.Origin, "rev-parse", "refs/heads/main")
}

func (r Repository) Git(directory string, args ...string) string {
	r.t.Helper()
	command := exec.CommandContext(r.t.Context(), "git", args...)
	command.Dir = directory
	for _, item := range os.Environ() {
		if !strings.HasPrefix(strings.ToUpper(item), "GIT_") {
			command.Env = append(command.Env, item)
		}
	}
	command.Env = append(command.Env, "GIT_CONFIG_NOSYSTEM=1",
		"GIT_CONFIG_GLOBAL="+filepath.Join(filepath.Dir(r.Human), "no-global-config"))
	out, err := command.CombinedOutput()
	if err != nil {
		r.t.Fatalf("fixture git %v: %s: %v", args, out, err)
	}
	return strings.TrimSpace(string(out))
}
