package externalmemory

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"
)

const (
	maxMarkdown   = 16 * 1024
	acceptedRef   = "refs/kiki/accepted"
	gitDeadline   = 8 * time.Second
	gitSSHCommand = `ssh -T -F none -o "IdentityFile=\"$KIKI_RIO_MEMORY_SSH_IDENTITY\""` +
		` -o "UserKnownHostsFile=\"$KIKI_RIO_MEMORY_SSH_HOSTS\"" -o GlobalKnownHostsFile=none` +
		" -o BatchMode=yes -o StrictHostKeyChecking=yes -o IdentitiesOnly=yes" +
		" -o ControlMaster=no -o ControlPath=none -o ForwardAgent=no -o ClearAllForwardings=yes" +
		" -o ConnectTimeout=5 -o ServerAliveInterval=3 -o ServerAliveCountMax=2"
)

var (
	errInvalidMemory  = errors.New("invalid external Markdown memory")
	errInvalidReceipt = errors.New("candidate ID has a conflicting receipt")
)

type gitRepository struct {
	executable string
	directory  string
	config     Config
}

func openGit(ctx context.Context, config Config) (*gitRepository, func(), error) {
	executable, err := exec.LookPath("git")
	if err != nil {
		return nil, nil, err
	}
	directory, err := os.MkdirTemp("", "kiki-external-memory-")
	if err != nil {
		return nil, nil, err
	}
	cleanup := func() { _ = os.RemoveAll(directory) }
	repo := &gitRepository{executable: executable, directory: directory, config: config}
	if _, err := repo.run(ctx, "", nil, "init", "--bare", "--template=", "--object-format=sha1"); err != nil {
		cleanup()
		return nil, nil, err
	}
	return repo, cleanup, nil
}

type boundedOutput struct{ buffer bytes.Buffer }

func (b *boundedOutput) Write(data []byte) (int, error) {
	if b.buffer.Len()+len(data) > maxMarkdown+1024 {
		return 0, errors.New("Git output exceeds the external memory limit")
	}
	return b.buffer.Write(data)
}

func (r *gitRepository) run(ctx context.Context, input string, env []string, args ...string) (string, error) {
	ctx, cancel := context.WithTimeout(ctx, gitDeadline)
	defer cancel()
	command := exec.CommandContext(ctx, r.executable, args...)
	command.Dir = r.directory
	command.Stdin = strings.NewReader(input)
	command.WaitDelay = time.Second
	for _, item := range os.Environ() {
		name, _, _ := strings.Cut(item, "=")
		switch strings.ToUpper(name) {
		case "PATH", "PATHEXT", "HOME", "USERPROFILE", "HOMEDRIVE", "HOMEPATH",
			"LOCALAPPDATA", "APPDATA", "TMP", "TEMP", "TMPDIR", "SYSTEMROOT", "WINDIR",
			"COMSPEC", "MSYSTEM", "SSH_AUTH_SOCK", "SSH_AGENT_PID":
			command.Env = append(command.Env, item)
		}
	}
	command.Env = append(command.Env,
		"GIT_CONFIG_NOSYSTEM=1",
		"GIT_CONFIG_GLOBAL="+filepath.Join(r.directory, "no-global-config"),
		"GIT_ALLOW_PROTOCOL=file:ssh",
		"GIT_TERMINAL_PROMPT=0",
		"GIT_SSH_COMMAND="+gitSSHCommand,
		"LC_ALL=C",
	)
	if ssh := r.config.SSH; ssh != nil {
		command.Env = append(command.Env,
			"KIKI_RIO_MEMORY_SSH_IDENTITY="+filepath.ToSlash(ssh.IdentityFile),
			"KIKI_RIO_MEMORY_SSH_HOSTS="+filepath.ToSlash(ssh.KnownHostsFile),
		)
	}
	command.Env = append(command.Env, env...)
	var stdout boundedOutput
	command.Stdout = &stdout
	if err := runGitProcess(command); err != nil {
		// Git diagnostics may contain private repository details and credentials.
		return "", fmt.Errorf("external memory Git %s failed: %w", args[0], err)
	}
	return stdout.buffer.String(), nil
}

func (r *gitRepository) branch() string { return "refs/heads/" + r.config.Branch }

func (r *gitRepository) fetch(ctx context.Context, previous string) (string, error) {
	if _, err := r.run(ctx, "", nil, "fetch", "--no-tags", "--no-recurse-submodules", "--no-write-fetch-head",
		"--", r.config.Repository, "+"+r.branch()+":"+acceptedRef); err != nil {
		return "", err
	}
	out, err := r.run(ctx, "", nil, "rev-parse", "--verify", acceptedRef+"^{commit}")
	if err != nil {
		return "", err
	}
	head := strings.TrimSpace(out)
	if !revisionPattern.MatchString(head) {
		return "", errors.New("invalid external memory branch revision")
	}
	if previous != "" && previous != head {
		if _, err := r.run(ctx, "", nil, "merge-base", "--is-ancestor", previous, head); err != nil {
			return "", errors.New("external memory branch did not advance from the last accepted revision")
		}
	}
	return head, nil
}

func (r *gitRepository) readMarkdown(ctx context.Context, revision string) (string, error) {
	entry, err := r.run(ctx, "", nil, "ls-tree", "-l", "-z", "--full-tree", revision, "--", r.config.Path)
	if err != nil {
		return "", err
	}
	metadata, name, _ := strings.Cut(entry, "\t")
	fields := strings.Fields(metadata)
	if len(fields) != 4 || fields[0] != "100644" || fields[1] != "blob" ||
		!revisionPattern.MatchString(fields[2]) || name != r.config.Path+"\x00" {
		return "", errInvalidMemory
	}
	size, err := strconv.Atoi(fields[3])
	if err != nil || size < 0 || size > maxMarkdown {
		return "", errInvalidMemory
	}
	markdown, err := r.run(ctx, "", nil, "cat-file", "blob", fields[2])
	if err != nil {
		return "", err
	}
	if len(markdown) > maxMarkdown || !utf8.ValidString(markdown) || strings.ContainsRune(markdown, 0) {
		return "", errInvalidMemory
	}
	return markdown, nil
}

func replaceDetail(markdown string, old, desired Detail) (string, error) {
	before := "Reply detail: " + string(old)
	after := "Reply detail: " + string(desired)
	lines := strings.Split(markdown, "\n")
	for i, line := range lines {
		if body, crlf := strings.CutSuffix(line, "\r"); body == before {
			lines[i] = after
			if crlf {
				lines[i] += "\r"
			}
		}
	}
	updated := strings.Join(lines, "\n")
	if len(updated) > maxMarkdown {
		return "", errInvalidMemory
	}
	return updated, nil
}

func (r *gitRepository) replacementTree(ctx context.Context, base, markdown string) (string, error) {
	env := []string{"GIT_INDEX_FILE=" + filepath.Join(r.directory, "candidate-index")}
	if _, err := r.run(ctx, "", env, "read-tree", base); err != nil {
		return "", err
	}
	blob, err := r.run(ctx, markdown, nil, "hash-object", "-w", "--stdin")
	if err != nil {
		return "", err
	}
	info := "100644," + strings.TrimSpace(blob) + "," + r.config.Path
	if _, err := r.run(ctx, "", env, "update-index", "--cacheinfo", info); err != nil {
		return "", err
	}
	tree, err := r.run(ctx, "", env, "write-tree")
	return strings.TrimSpace(tree), err
}

func (r *gitRepository) candidateMessage(c Candidate, markdown string) string {
	digest := fingerprint([]string{c.Base, r.config.Path, c.Source, c.Issue, markdown})
	return "Update Rio reply detail\n\nDevelopment issue: " + c.Issue +
		"\n\nMemory-Candidate: " + c.ID + " " + digest
}

func (r *gitRepository) findReceipt(ctx context.Context, head string, c Candidate) (string, error) {
	marker := "Memory-Candidate: " + c.ID + " "
	history, err := r.run(ctx, "", nil, "log", "-z",
		"--format=%H%x09%(trailers:key=Memory-Candidate,valueonly,unfold=true,separator=%x09)",
		"--fixed-strings", "--grep="+marker, head, "--")
	if err != nil {
		return "", err
	}
	var accepted string
	for entry := range strings.SplitSeq(history, "\x00") {
		revision, values, _ := strings.Cut(entry, "\t")
		for value := range strings.SplitSeq(values, "\t") {
			id, _, _ := strings.Cut(strings.TrimSpace(value), " ")
			if id != c.ID {
				continue
			}
			if accepted != "" || !revisionPattern.MatchString(revision) {
				return "", errInvalidReceipt
			}
			accepted = revision
		}
	}
	if accepted == "" {
		return "", nil
	}
	commit, err := r.run(ctx, "", nil, "show", "-s", "--format=%P%n%T%n%B", accepted)
	if err != nil {
		return "", err
	}
	fields := strings.SplitN(commit, "\n", 3)
	if len(fields) != 3 || fields[0] != c.Base || !revisionPattern.MatchString(fields[1]) {
		return "", errInvalidReceipt
	}
	base, err := r.readMarkdown(ctx, c.Base)
	if err != nil {
		return "", err
	}
	old, err := parseDetail(base)
	if err != nil || old == c.Detail {
		return "", errInvalidReceipt
	}
	markdown, err := replaceDetail(base, old, c.Detail)
	if err != nil || strings.TrimSpace(fields[2]) != r.candidateMessage(c, markdown) {
		return "", errInvalidReceipt
	}
	tree, err := r.replacementTree(ctx, c.Base, markdown)
	if err != nil {
		return "", err
	}
	if tree != fields[1] {
		return "", errInvalidReceipt
	}
	return accepted, nil
}

func (r *gitRepository) commitCandidate(ctx context.Context, c Candidate, base string, old Detail) (string, error) {
	markdown, err := replaceDetail(base, old, c.Detail)
	if err != nil {
		return "", err
	}
	tree, err := r.replacementTree(ctx, c.Base, markdown)
	if err != nil {
		return "", err
	}
	p := r.config.Publisher
	env := []string{
		"GIT_AUTHOR_NAME=" + p.Name, "GIT_AUTHOR_EMAIL=" + p.Email,
		"GIT_COMMITTER_NAME=" + p.Name, "GIT_COMMITTER_EMAIL=" + p.Email,
	}
	revision, err := r.run(ctx, "", env, "commit-tree", tree, "-p", c.Base, "-m", r.candidateMessage(c, markdown))
	return strings.TrimSpace(revision), err
}

func (r *gitRepository) push(ctx context.Context, base, revision string) error {
	_, err := r.run(ctx, "", nil, "push", "--porcelain", "--force-with-lease="+r.branch()+":"+base,
		"--", r.config.Repository, revision+":"+r.branch())
	return err
}
