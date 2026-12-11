//! Resolves a literal Markdown path at an explicitly granted local branch.
use kiki_desktop_contracts::markdown_inspector::{MarkdownSnapshot, MarkdownSource};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};

const LIMIT: usize = 12_000;
type SourceResult<T> = Result<T, &'static str>;

pub(super) struct Source {
    alias: String,
    root: PathBuf,
    executable: PathBuf,
    branch: String,
    path: String,
}

pub(super) struct Projection {
    pub(super) snapshot: MarkdownSnapshot,
    pub(super) text: String,
}

impl Source {
    pub(super) async fn grant(input: MarkdownSource) -> SourceResult<Self> {
        let root = PathBuf::from(&input.repository);
        if !root.is_absolute()
            || input.alias.trim().is_empty()
            || input.alias.len() > 80
            || input.alias.chars().any(char::is_control)
            || input.branch.len() > 255
            || !input.branch.split('/').all(|segment| {
                !segment.is_empty()
                    && !segment.starts_with('.')
                    && !segment.ends_with(".lock")
                    && segment.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                    })
            })
            || input.branch.contains("..")
            || input.path.len() > 1024
            || !(input.path.ends_with(".md") || input.path.ends_with(".markdown"))
            || input.path.split('/').any(|segment| {
                matches!(segment, "" | "." | "..")
                    || segment.contains(['\\', ':'])
                    || segment.chars().any(char::is_control)
            })
        {
            return Err("Enter an alias, an absolute local repository, a branch and a literal Markdown path");
        }

        let root = tokio::fs::canonicalize(root)
            .await
            .map_err(|_| "Cannot resolve the local repository")?;
        let executable = if cfg!(windows) { "git.exe" } else { "git" };
        let paths = std::env::var_os("PATH").unwrap_or_default();
        let executable = std::env::split_paths(&paths)
            .filter(|directory| directory.is_absolute())
            .map(|directory| directory.join(executable))
            .find(|path| path.is_file())
            .ok_or("Install Git and add it to the application PATH")?;
        let source = Self {
            alias: input.alias,
            root,
            executable,
            branch: input.branch,
            path: input.path,
        };
        let mut probe = source.git_command();
        probe.args(["--no-lazy-fetch", "--version"]);
        let status = timeout(Duration::from_secs(5), probe.status())
            .await
            .map_err(|_| "Local Git took too long to respond")?
            .map_err(|_| "Cannot start local Git")?;
        if !status.success() {
            return Err(
                "Private Markdown summaries require Git 2.45 or a Git build with --no-lazy-fetch",
            );
        }
        Ok(source)
    }

    pub(super) async fn observe(&self) -> SourceResult<Projection> {
        let git_dir = self.root.join(".git");
        let invalid_store = "Select a local Git checkout with its own refs and objects";
        for path in [
            git_dir.clone(),
            git_dir.join("objects"),
            git_dir.join("refs"),
            git_dir.join("objects/info"),
            git_dir.join("objects/pack"),
        ] {
            let actual = tokio::fs::canonicalize(&path)
                .await
                .map_err(|_| invalid_store)?;
            if actual != path || !actual.is_dir() {
                return Err(invalid_store);
            }
        }
        for relative in [
            "commondir",
            "objects/info/alternates",
            "objects/info/http-alternates",
        ] {
            match tokio::fs::symlink_metadata(git_dir.join(relative)).await {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                _ => return Err(invalid_store),
            }
        }
        let branch_path = git_dir.join("refs/heads").join(&self.branch);
        for path in [git_dir.join("packed-refs"), branch_path] {
            match tokio::fs::canonicalize(&path).await {
                Ok(actual) if actual == path => (),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                _ => return Err(invalid_store),
            }
        }

        let reference = format!("refs/heads/{}", self.branch);
        let commit = self
            .git(&["show-ref", "--verify", "--hash", &reference], 66)
            .await?;
        let commit = oid(commit.trim_end())?;

        let entry = self
            .git(&["ls-tree", "-z", &commit, "--", &self.path], 1200)
            .await?;
        let (header, path) = entry
            .strip_suffix('\0')
            .and_then(|entry| entry.split_once('\t'))
            .ok_or("The selected Markdown path is absent from the branch commit")?;
        let blob = header
            .strip_prefix("100644 blob ")
            .or_else(|| header.strip_prefix("100755 blob "))
            .filter(|_| path == self.path)
            .ok_or("The selected Markdown path must be a regular committed file")?;
        let blob = oid(blob)?;
        let text = self.git(&["cat-file", "blob", &blob], LIMIT).await?;
        if text.contains('\0') {
            return Err("The committed Markdown contains a NUL byte");
        }
        if text.trim().is_empty() {
            return Err("The committed Markdown is empty");
        }

        Ok(Projection {
            snapshot: MarkdownSnapshot {
                alias: self.alias.clone(),
                branch: self.branch.clone(),
                path: self.path.clone(),
                commit,
                blob,
                observed_at: chrono::Utc::now().to_rfc3339(),
                bytes: text.len() as u32,
            },
            text,
        })
    }

    fn git_command(&self) -> Command {
        let mut command = Command::new(&self.executable);
        #[cfg(windows)]
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        command
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for (key, _) in std::env::vars_os() {
            if key
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("GIT_")
            {
                command.env_remove(key);
            }
        }
        command.env("GIT_CONFIG_NOSYSTEM", "1");
        command.env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        );
        command.env("GIT_TERMINAL_PROMPT", "0");
        command.env("GIT_ALLOW_PROTOCOL", "");
        command
    }

    async fn git(&self, args: &[&str], max_bytes: usize) -> SourceResult<String> {
        let mut command = self.git_command();
        command
            .args([
                "--no-optional-locks",
                "--no-replace-objects",
                "--no-lazy-fetch",
                "--literal-pathspecs",
                "--git-dir=.git",
            ])
            .args(args)
            .stdout(Stdio::piped());
        let mut child = command.spawn().map_err(|_| "Cannot start local Git")?;
        timeout(Duration::from_secs(5), async {
            let mut bytes = Vec::new();
            child
                .stdout
                .take()
                .expect("piped Git output")
                .take((max_bytes + 1) as u64)
                .read_to_end(&mut bytes)
                .await
                .map_err(|_| "Cannot read the Git object")?;
            if bytes.len() > max_bytes {
                return Err("The committed Markdown exceeds the 12,000-byte limit");
            }
            if !child.wait().await.is_ok_and(|status| status.success()) {
                return Err("Cannot resolve the selected branch or Git object");
            }
            String::from_utf8(bytes).map_err(|_| "The committed Markdown must be UTF-8")
        })
        .await
        .map_err(|_| "Local Git took too long to respond")?
    }
}

fn oid(value: &str) -> SourceResult<String> {
    if matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(value.to_owned())
    } else {
        Err("Git returned an invalid object ID")
    }
}
