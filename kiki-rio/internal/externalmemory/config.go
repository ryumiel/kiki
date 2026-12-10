// Package externalmemory reads and reconciles a configured Git memory branch.
// Its background worker has no access to a conversation or its providers.
package externalmemory

import (
	"encoding/json"
	"errors"
	"io"
	"net/mail"
	"net/url"
	"os"
	"path"
	"path/filepath"
	"regexp"
	"strings"
)

type Config struct {
	Repository string     `json:"repository"`
	Branch     string     `json:"branch"`
	Path       string     `json:"path"`
	StateFile  string     `json:"state_file"`
	Publisher  *Publisher `json:"publisher,omitempty"`
	SSH        *SSH       `json:"ssh,omitempty"`
}

type SSH struct {
	IdentityFile   string `json:"identity_file"`
	KnownHostsFile string `json:"known_hosts_file"`
}

type Publisher struct {
	Name  string `json:"name"`
	Email string `json:"email"`
}

var (
	branchPattern      = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9_./-]{0,119}$`)
	pathPattern        = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9_./-]{0,199}\.md$`)
	revisionPattern    = regexp.MustCompile(`^[a-f0-9]{40}$`)
	candidateIDPattern = regexp.MustCompile(`^[a-z0-9][a-z0-9-]{0,79}$`)
	issuePattern       = regexp.MustCompile(`^https://github\.com/[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+/issues/[1-9][0-9]*$`)
)

func LoadConfig(filename string) (Config, error) {
	var config Config
	file, err := os.Open(filename)
	if err != nil {
		return config, err
	}
	defer file.Close()
	contents, err := io.ReadAll(io.LimitReader(file, 8193))
	if err != nil {
		return config, err
	}
	if len(contents) > 8192 {
		return config, errors.New("external memory configuration exceeds 8 KiB")
	}
	decoder := json.NewDecoder(strings.NewReader(string(contents)))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(&config); err != nil {
		return config, err
	}
	if err := decoder.Decode(new(any)); err != io.EOF {
		return config, errors.New("external memory configuration must contain one JSON object")
	}
	return config, config.validate()
}

func (c Config) validate() error {
	if strings.ContainsAny(c.Repository, "\x00\r\n") {
		return errors.New("invalid external memory repository")
	}
	if !filepath.IsAbs(c.Repository) {
		remote, err := url.Parse(c.Repository)
		if err != nil || remote.Scheme != "ssh" || remote.Hostname() == "" ||
			remote.Path == "" || remote.Path == "/" || remote.RawQuery != "" || remote.Fragment != "" {
			return errors.New("external memory repository must be an SSH URL or an absolute fixture path")
		}
		if _, password := remote.User.Password(); password {
			return errors.New("external memory repository URL must not contain a password")
		}
		if c.SSH == nil || !literalSSHFile(c.SSH.IdentityFile) || !literalSSHFile(c.SSH.KnownHostsFile) {
			return errors.New("external memory SSH requires absolute, literal identity_file and known_hosts_file paths")
		}
	} else if c.SSH != nil {
		return errors.New("external memory SSH settings require an SSH repository URL")
	}
	if !branchPattern.MatchString(c.Branch) || !pathPattern.MatchString(c.Path) ||
		path.Clean(c.Path) != c.Path || strings.Contains(c.Path, "..") {
		return errors.New("external memory requires a branch and one literal Markdown path")
	}
	for component := range strings.SplitSeq(c.Path, "/") {
		lower := strings.ToLower(component)
		if strings.HasPrefix(component, ".") || strings.HasSuffix(component, ".") ||
			lower == "git~1" || lower == "git~1.md" {
			return errors.New("invalid external memory path component")
		}
	}
	if !filepath.IsAbs(c.StateFile) {
		return errors.New("external memory state_file must be absolute")
	}
	if p := c.Publisher; p != nil {
		address, err := mail.ParseAddress(p.Email)
		if err != nil || address.Address != p.Email || p.Name == "" || len(p.Name) > 120 ||
			strings.TrimSpace(p.Name) != p.Name || strings.ContainsAny(p.Name, "\x00\r\n<>") {
			return errors.New("invalid external memory publisher name or email")
		}
	}
	return nil
}

func literalSSHFile(filename string) bool {
	return filepath.IsAbs(filename) && !strings.ContainsAny(filepath.ToSlash(filename), "\x00\r\n\"\\$%")
}

type Detail string

const (
	Brief    Detail = "brief"
	Detailed Detail = "detailed"
)

func (d Detail) valid() bool { return d == Brief || d == Detailed }

// parseDetail reads a typed preference. Other Markdown remains local to Git.
func parseDetail(markdown string) (Detail, error) {
	var detail Detail
	for line := range strings.SplitSeq(markdown, "\n") {
		value, found := strings.CutPrefix(strings.TrimSuffix(line, "\r"), "Reply detail: ")
		if !found {
			continue
		}
		if detail != "" || !Detail(value).valid() {
			return "", errInvalidMemory
		}
		detail = Detail(value)
	}
	if detail == "" {
		return "", errInvalidMemory
	}
	return detail, nil
}
