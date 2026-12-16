package sources

import (
	"fmt"
	"io"
	"os"
	"path/filepath"
	"testing"
)

func TestRegistrationPolicy(t *testing.T) {
	dir := t.TempDir()
	name := filepath.Join(dir, "config.json")
	root := filepath.Join(dir, "unmounted")
	source := fmt.Sprintf(`{"id":"notes","kind":"git","root":%q,"branch":"main"}`, root)
	for i, bad := range []string{
		"null", source + "," + source,
		source[:len(source)-1] + `,"allow_instructions":false,"allow_instructions":true}`,
		source[:len(source)-1] + `,"Instruction_targets":[]}`,
		source[:len(source)-1] + `,"paths":["docs"]}`,
		source[:len(source)-1] + `,"permission":"owner"}`,
		source[:len(source)-1] + `,"Permission":"read_write"}`,
		source[:len(source)-1] + `,"\u0069d":"other"}`,
		fmt.Sprintf(`{"id":"bad","kind":"primary","root":%q,"branch":"main","activity":"tour"}`, root),
	} {
		t.Run(fmt.Sprint(i), func(t *testing.T) {
			if err := os.WriteFile(name, []byte(`{"sources":[`+bad+`]}`), 0600); err != nil {
				t.Fatal(err)
			}
			if _, err := Read(name); err == nil {
				t.Fatal("accepted invalid registration")
			}
			if err := Manage(t.Context(), name, []string{"list"}, nil, io.Discard, nil); err == nil {
				t.Fatal("listed invalid registration")
			}
			if err := os.WriteFile(name, []byte("{}"), 0600); err != nil {
				t.Fatal(err)
			}
			if err := Manage(t.Context(), name, []string{"add", bad}, nil, io.Discard, nil); err == nil {
				t.Fatal("added invalid registration")
			}
		})
	}
}

func TestOfflineGrantsAndRevocation(t *testing.T) {
	dir := t.TempDir()
	name := filepath.Join(dir, "config.json")
	data := fmt.Sprintf(`{"sources":[
 {"id":"notes","kind":"git","root":%q,"branch":"main"},
 {"id":"personal","kind":"primary","root":%q,"branch":"main","permission":"read_write"}
 ]}`, filepath.Join(dir, "absent"), filepath.Join(dir, "away"))
	if err := os.WriteFile(name, []byte(data), 0600); err != nil {
		t.Fatal(err)
	}
	read := func() *Registry {
		t.Helper()
		r, err := Read(name)
		if err != nil {
			t.Fatal(err)
		}
		return r
	}
	change := func(args ...string) {
		t.Helper()
		if err := Manage(t.Context(), name, args, nil, io.Discard, nil); err != nil {
			t.Fatal(err)
		}
	}
	first := read()
	if !first.Sources[0].Active() || first.Sources[0].Writable(false) || !first.Sources[1].Writable(true) {
		t.Fatal("incorrect initial grants")
	}
	change("permission", "notes", "read_write")
	second := read()
	if first.Revision == second.Revision || first.Sources[0].Active() || first.Sources[1].Writable(true) {
		t.Fatal("stale grants after replacement")
	}
	if !second.Sources[0].Writable(false) || second.Sources[0].Writable(true) {
		t.Fatal("secondary must require explicit changes")
	}
	change("disable", "notes")
	if second.Sources[0].Writable(false) || read().Sources[0].Active() {
		t.Fatal("disable failed to revoke access")
	}
}

func TestBranchSyntax(t *testing.T) {
	for _, branch := range []string{"main", "release/v2.1", "staff@team", "notes/release"} {
		if !validBranch(branch) {
			t.Errorf("rejected %q", branch)
		}
	}
	for _, branch := range []string{"bad..branch", "space here", "a/.hidden", "x.lock/y", "end.", "x@{y", "a~", "b^", "a?", "x*", "a[b", "a\tb", "x\x7f", "-option", "refs/heads/main"} {
		if validBranch(branch) {
			t.Errorf("accepted %q", branch)
		}
	}
}
