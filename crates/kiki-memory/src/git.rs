use crate::process::ProcessTree;
use crate::{error::require, MemoryError, Result};
use crate::{
    fingerprint, is_revision, parse_detail, Candidate, Config, Detail, Snapshot, MAX_MARKDOWN,
};
use chrono::Utc;
use std::{ffi::OsString, path::PathBuf, process::Stdio, time::Duration};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::{timeout_at, Instant},
};

const REF: &str = "refs/kiki/accepted";
const SSH: &str = concat!(
    r#"ssh -T -F none -o "IdentityFile=\"$KIKI_MEMORY_SSH_IDENTITY\"" "#,
    r#"-o "UserKnownHostsFile=\"$KIKI_MEMORY_SSH_HOSTS\"" -o GlobalKnownHostsFile=none"#,
    " -o BatchMode=yes -o StrictHostKeyChecking=yes -o IdentitiesOnly=yes",
    " -o ControlMaster=no -o ControlPath=none -o ForwardAgent=no -o ClearAllForwardings=yes",
    " -o ConnectTimeout=5 -o ServerAliveInterval=3 -o ServerAliveCountMax=2",
);

/// Keep a private Git object cache for incremental refreshes.
pub struct PreferenceReader<'a>(Git<'a>);

impl<'a> PreferenceReader<'a> {
    pub async fn open(config: &'a Config) -> Result<Self> {
        Ok(Self(Git::open(config, Duration::from_secs(20)).await?))
    }

    pub async fn refresh(&mut self, previous: Option<&Snapshot>) -> Result<Snapshot> {
        self.0.deadline = Instant::now() + Duration::from_secs(20);
        let head = self
            .0
            .fetch(previous.map(|snapshot| snapshot.revision.as_str()))
            .await?;
        let markdown = self
            .0
            .markdown(&head)
            .await?
            .ok_or(MemoryError::InvalidSnapshot)?;
        let detail = parse_detail(&markdown).ok_or(MemoryError::InvalidSnapshot)?;
        Ok(self.0.snapshot(head, detail))
    }
}

pub(super) struct Git<'a> {
    config: &'a Config,
    dir: TempDir,
    deadline: Instant,
}

impl<'a> Git<'a> {
    pub(super) async fn open(config: &'a Config, budget: Duration) -> Result<Self> {
        let git = Self {
            config,
            dir: tempfile::tempdir()
                .map_err(|error| MemoryError::git_io("init", "create private cache", error))?,
            deadline: Instant::now() + budget,
        };
        git.run(
            &["init", "--bare", "--template=", "--object-format=sha1"],
            "",
            &[],
        )
        .await?;
        Ok(git)
    }

    async fn run(&self, args: &[&str], input: &str, env: &[(&str, OsString)]) -> Result<String> {
        String::from_utf8(self.run_bytes(args, input, env).await?).map_err(|source| {
            MemoryError::GitEncoding {
                operation: args[0].to_owned(),
                source: source.utf8_error(),
            }
        })
    }

    async fn run_bytes(
        &self,
        args: &[&str],
        input: &str,
        env: &[(&str, OsString)],
    ) -> Result<Vec<u8>> {
        let deadline = self.deadline.min(Instant::now() + Duration::from_secs(8));
        let operation = args[0];
        require!(
            deadline > Instant::now(),
            MemoryError::GitTimeout {
                operation: operation.to_owned()
            }
        );
        let mut command = Command::new("git");
        command
            .args(args)
            .current_dir(self.dir.path())
            .env_clear()
            .envs(std::env::vars_os().filter(|(key, _)| {
                matches!(
                    key.to_string_lossy().to_ascii_uppercase().as_str(),
                    "PATH"
                        | "PATHEXT"
                        | "HOME"
                        | "USERPROFILE"
                        | "HOMEDRIVE"
                        | "HOMEPATH"
                        | "LOCALAPPDATA"
                        | "APPDATA"
                        | "TMP"
                        | "TEMP"
                        | "TMPDIR"
                        | "SYSTEMROOT"
                        | "WINDIR"
                        | "COMSPEC"
                        | "MSYSTEM"
                        | "SSH_AUTH_SOCK"
                        | "SSH_AGENT_PID"
                )
            }))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                self.dir.path().join("no-global-config"),
            )
            .env("GIT_ALLOW_PROTOCOL", "file:ssh")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_SSH_COMMAND", SSH)
            .env("LC_ALL", "C")
            .envs(env.iter().cloned())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(ssh) = &self.config.ssh {
            command
                .env(
                    "KIKI_MEMORY_SSH_IDENTITY",
                    ssh.identity_file.replace('\\', "/"),
                )
                .env(
                    "KIKI_MEMORY_SSH_HOSTS",
                    ssh.known_hosts_file.replace('\\', "/"),
                );
        }
        let mut tree = ProcessTree::new()
            .map_err(|error| MemoryError::git_io(operation, "create process group", error))?;
        tree.prepare(&mut command);
        let mut child = command
            .spawn()
            .map_err(|error| MemoryError::git_io(operation, "start process", error))?;
        if let Err(error) = tree.start(&child) {
            let _ = child.kill().await;
            return Err(MemoryError::git_io(operation, "own subprocesses", error));
        }
        let mut stdin = child.stdin.take().ok_or_else(|| {
            MemoryError::git_io(
                operation,
                "open input",
                std::io::Error::other("missing stdin pipe"),
            )
        })?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| {
                MemoryError::git_io(
                    operation,
                    "open output",
                    std::io::Error::other("missing stdout pipe"),
                )
            })?
            .take((MAX_MARKDOWN + 1025) as u64);
        let result: Result<Vec<u8>> = timeout_at(deadline, async {
            let mut output = Vec::new();
            tokio::try_join!(
                async {
                    stdin.write_all(input.as_bytes()).await?;
                    drop(stdin);
                    Ok(())
                },
                stdout.read_to_end(&mut output),
            )
            .map_err(|error| MemoryError::git_io(operation, "exchange process I/O", error))?;
            require!(
                output.len() <= MAX_MARKDOWN + 1024,
                MemoryError::GitOutputLimit {
                    operation: operation.to_owned()
                }
            );
            let status = child
                .wait()
                .await
                .map_err(|error| MemoryError::git_io(operation, "wait for process", error))?;
            require!(
                status.success(),
                MemoryError::GitFailed {
                    operation: operation.to_owned()
                }
            );
            tree.reaped();
            Ok(output)
        })
        .await
        .unwrap_or_else(|_| {
            Err(MemoryError::GitTimeout {
                operation: operation.to_owned(),
            })
        });
        if result.is_err() {
            drop(tree);
            let _ = child.kill().await;
        }
        result
    }

    fn branch(&self) -> String {
        format!("refs/heads/{}", self.config.branch)
    }

    pub(super) async fn fetch(&self, previous: Option<&str>) -> Result<String> {
        self.run(
            &[
                "fetch",
                "--no-tags",
                "--no-recurse-submodules",
                "--no-write-fetch-head",
                "--",
                &self.config.repository,
                &format!("+{}:{REF}", self.branch()),
            ],
            "",
            &[],
        )
        .await?;
        let head = self
            .object(
                &["rev-parse", "--verify", &format!("{REF}^{{commit}}")],
                "",
                &[],
            )
            .await?;
        if let Some(previous) = previous.filter(|previous| *previous != head) {
            self.run(&["merge-base", "--is-ancestor", previous, &head], "", &[])
                .await
                .map_err(|error| MemoryError::BranchDiscontinuity(Box::new(error)))?;
        }
        Ok(head)
    }

    pub(super) fn snapshot(&self, revision: String, detail: Detail) -> Snapshot {
        Snapshot {
            path: self.config.path.clone(),
            revision,
            detail,
            accepted_at: Utc::now(),
        }
    }

    async fn object(&self, args: &[&str], input: &str, env: &[(&str, OsString)]) -> Result<String> {
        let output = self.run(args, input, env).await?;
        let id = output.trim();
        require!(
            is_revision(id),
            MemoryError::GitObject {
                operation: args[0].to_owned()
            }
        );
        Ok(id.to_owned())
    }

    pub(super) async fn markdown(&self, revision: &str) -> Result<Option<String>> {
        let entry = self
            .run(
                &[
                    "ls-tree",
                    "-l",
                    "-z",
                    "--full-tree",
                    revision,
                    "--",
                    &self.config.path,
                ],
                "",
                &[],
            )
            .await?;
        let Some((metadata, name)) = entry.split_once('\t') else {
            return Ok(None);
        };
        let fields: Vec<_> = metadata.split_whitespace().collect();
        if !matches!(fields.as_slice(), ["100644", "blob", id, size]
            if is_revision(id) && size.parse::<usize>().is_ok_and(|size| size <= MAX_MARKDOWN))
            || name.strip_suffix('\0') != Some(&self.config.path)
        {
            return Ok(None);
        }
        let markdown = self
            .run_bytes(&["cat-file", "blob", fields[2]], "", &[])
            .await?;
        if markdown.len() > MAX_MARKDOWN || markdown.contains(&0) {
            return Ok(None);
        }
        Ok(String::from_utf8(markdown).ok())
    }

    async fn replacement_tree(&self, base: &str, updated: &str) -> Result<String> {
        let index: PathBuf = self.dir.path().join("candidate-index");
        let env = [("GIT_INDEX_FILE", index.into_os_string())];
        self.run(&["read-tree", base], "", &env).await?;
        let blob = self
            .object(&["hash-object", "-w", "--stdin"], updated, &[])
            .await?;
        let entry = format!("100644,{blob},{}", self.config.path);
        self.run(&["update-index", "--cacheinfo", &entry], "", &env)
            .await?;
        self.object(&["write-tree"], "", &env).await
    }

    fn candidate_message(&self, candidate: &Candidate, updated: &str) -> String {
        let digest = fingerprint(&[
            &candidate.base,
            &self.config.path,
            &candidate.source,
            &candidate.issue,
            updated,
        ]);
        format!(
            "Update Rio reply detail\n\nDevelopment issue: {}\n\nMemory-Candidate: {} {digest}",
            candidate.issue, candidate.id
        )
    }

    pub(super) async fn receipt(&self, head: &str, candidate: &Candidate) -> Result<Receipt> {
        let grep = format!("--grep=Memory-Candidate: {} ", candidate.id);
        let log = self.run(&[
            "log", "-z", "--format=%H%x09%(trailers:key=Memory-Candidate,valueonly,unfold=true,separator=%x09)",
            "--fixed-strings", &grep, head, "--",
        ], "", &[]).await?;
        let mut found = None;
        for entry in log.split('\0') {
            let Some((commit, values)) = entry.split_once('\t') else {
                continue;
            };
            for value in values.split('\t') {
                if value.trim().split_once(' ').map(|(id, _)| id) == Some(&candidate.id) {
                    if found.is_some() || !is_revision(commit) {
                        return Ok(Receipt::Conflict);
                    }
                    found = Some(commit);
                }
            }
        }
        let Some(revision) = found else {
            return Ok(Receipt::Missing);
        };
        let commit = self
            .run(&["show", "-s", "--format=%P%n%T%n%B", revision], "", &[])
            .await?;
        let fields: Vec<_> = commit.splitn(3, '\n').collect();
        if !matches!(fields.as_slice(), [parent, tree, _] if *parent == candidate.base && is_revision(tree))
        {
            return Ok(Receipt::Conflict);
        }
        let Some(markdown) = self.markdown(&candidate.base).await? else {
            return Ok(Receipt::Conflict);
        };
        let Some(old) = parse_detail(&markdown).filter(|old| *old != candidate.detail) else {
            return Ok(Receipt::Conflict);
        };
        let Some(updated) = replace_detail(&markdown, old, candidate.detail) else {
            return Ok(Receipt::Conflict);
        };
        if fields[2].trim() != self.candidate_message(candidate, &updated)
            || fields[1] != self.replacement_tree(&candidate.base, &updated).await?
        {
            return Ok(Receipt::Conflict);
        }
        Ok(Receipt::Found(revision.to_owned()))
    }

    pub(super) async fn commit(&self, candidate: &Candidate, updated: &str) -> Result<String> {
        let tree = self.replacement_tree(&candidate.base, updated).await?;
        let publisher = self
            .config
            .publisher
            .as_ref()
            .ok_or(MemoryError::PublisherDisabled)?;
        let env = [
            ("GIT_AUTHOR_NAME", publisher.name.clone().into()),
            ("GIT_AUTHOR_EMAIL", publisher.email.clone().into()),
            ("GIT_COMMITTER_NAME", publisher.name.clone().into()),
            ("GIT_COMMITTER_EMAIL", publisher.email.clone().into()),
        ];
        self.object(
            &[
                "commit-tree",
                &tree,
                "-p",
                &candidate.base,
                "-m",
                &self.candidate_message(candidate, updated),
            ],
            "",
            &env,
        )
        .await
    }

    pub(super) async fn push(&self, base: &str, revision: &str) -> Result<()> {
        let branch = self.branch();
        self.run(
            &[
                "push",
                "--porcelain",
                &format!("--force-with-lease={branch}:{base}"),
                "--",
                &self.config.repository,
                &format!("{revision}:{branch}"),
            ],
            "",
            &[],
        )
        .await?;
        Ok(())
    }
}

pub(super) enum Receipt {
    Missing,
    Conflict,
    Found(String),
}

pub(super) fn replace_detail(markdown: &str, old: Detail, desired: Detail) -> Option<String> {
    let before = format!("Reply detail: {}", old.as_str());
    let after = format!("Reply detail: {}", desired.as_str());
    let updated = markdown
        .split_inclusive('\n')
        .fold(String::new(), |mut result, line| {
            if let Some(ending) = line
                .strip_prefix(&before)
                .filter(|ending| matches!(*ending, "" | "\r" | "\n" | "\r\n"))
            {
                result.push_str(&after);
                result.push_str(ending);
            } else {
                result.push_str(line);
            }
            result
        });
    (updated.len() <= MAX_MARKDOWN).then_some(updated)
}
