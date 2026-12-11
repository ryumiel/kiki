#![doc = "Typed Git-backed preferences and explicit, receipt-based publication."]

mod error;
mod git;
mod process;
mod store;

pub use error::{MemoryError, Result};
pub use git::PreferenceReader;
pub use store::{Capture, Queue, Reservation, Status};

use chrono::{DateTime, Utc};
use error::require;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::LazyLock,
};
use url::Url;

const MAX_MARKDOWN: usize = 16 * 1024;

static BRANCH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_./-]{0,119}$").unwrap());
static MARKDOWN_PATH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_./-]{0,199}\.md$").unwrap());
static CANDIDATE_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,79}$").unwrap());
static ISSUE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https://github\.com/[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+/issues/[1-9][0-9]*$").unwrap()
});

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    repository: String,
    branch: String,
    path: String,
    state_file: PathBuf,
    publisher: Option<Publisher>,
    ssh: Option<Ssh>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Publisher {
    name: String,
    email: String,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ssh {
    identity_file: String,
    known_hosts_file: String,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        File::open(path)
            .map_err(|error| MemoryError::io("open memory configuration", path, error))?
            .take(8193)
            .read_to_end(&mut bytes)
            .map_err(|error| MemoryError::io("read memory configuration", path, error))?;
        require!(
            bytes.len() <= 8192,
            MemoryError::Configuration("memory configuration exceeds 8 KiB")
        );
        let config: Self = serde_json::from_slice(&bytes)
            .map_err(|error| MemoryError::json_file("decode memory configuration", path, error))?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        require!(
            !self.repository.contains(['\0', '\r', '\n']),
            MemoryError::Configuration("invalid memory repository")
        );
        if Path::new(&self.repository).is_absolute() {
            require!(
                self.ssh.is_none(),
                MemoryError::Configuration("SSH settings require an SSH repository")
            );
        } else {
            let remote = Url::parse(&self.repository).map_err(MemoryError::RepositoryUrl)?;
            require!(
                remote.scheme() == "ssh"
                    && remote.host().is_some()
                    && !matches!(remote.path(), "" | "/")
                    && remote.query().is_none()
                    && remote.fragment().is_none()
                    && remote.password().is_none(),
                MemoryError::Configuration(
                    "memory repository must be an SSH URL or absolute fixture path"
                )
            );
            let ssh = self.ssh.as_ref().ok_or(MemoryError::Configuration(
                "an SSH repository requires explicit SSH files",
            ))?;
            for file in [&ssh.identity_file, &ssh.known_hosts_file] {
                require!(
                    Path::new(file).is_absolute()
                        && !file
                            .replace('\\', "/")
                            .contains(['\0', '\r', '\n', '"', '$', '%']),
                    MemoryError::Configuration("SSH files must use absolute literal paths")
                );
            }
        }
        require!(
            BRANCH.is_match(&self.branch)
                && MARKDOWN_PATH.is_match(&self.path)
                && !self.path.contains("..")
                && self
                    .path
                    .split('/')
                    .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with('.')),
            MemoryError::Configuration("memory requires a branch and one literal Markdown path")
        );
        require!(
            self.state_file.is_absolute(),
            MemoryError::Configuration("memory state_file must be absolute")
        );
        if let Some(publisher) = &self.publisher {
            require!(
                !publisher.name.is_empty()
                    && publisher.name.len() <= 120
                    && publisher.name.trim() == publisher.name
                    && !publisher.name.contains(['\0', '\r', '\n', '<', '>'])
                    && publisher
                        .email
                        .split_once('@')
                        .is_some_and(|(local, domain)| !local.is_empty()
                            && !domain.is_empty()
                            && !domain.contains('@'))
                    && !publisher.email.contains(|c: char| c.is_whitespace()
                        || c.is_control()
                        || "<>(),;".contains(c)),
                MemoryError::Configuration("invalid memory publisher name or email")
            );
        }
        Ok(())
    }

    pub fn scope(&self) -> String {
        fingerprint(&[&self.repository, &self.branch, &self.path])
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Detail {
    Brief,
    Detailed,
}

impl Detail {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Brief => "brief",
            Self::Detailed => "detailed",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Snapshot {
    pub path: String,
    pub revision: String,
    pub detail: Detail,
    pub accepted_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Observation {
    pub id: String,
    #[serde(flatten)]
    pub snapshot: Snapshot,
    pub observed_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission: Option<Admission>,
}

/// Protected native turn evidence. The token identifies a local immutable source.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Admission {
    pub conversation_id: String,
    pub incarnation: String,
    pub revision: String,
    pub source_token: String,
    pub turn: String,
    pub input_id: i32,
}

impl Admission {
    pub fn observation_id(&self) -> String {
        format!(
            "native-v1-{}",
            fingerprint(&[
                &self.conversation_id,
                &self.incarnation,
                &self.revision,
                &self.source_token,
                &self.turn,
                &self.input_id.to_string(),
            ])
        )
    }

    fn valid(&self) -> bool {
        valid_turn(&self.turn)
            && self.input_id > 0
            && [
                &self.conversation_id,
                &self.incarnation,
                &self.revision,
                &self.source_token,
            ]
            .into_iter()
            .all(|id| !id.is_empty() && id.len() <= 128 && !id.contains('\0'))
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Candidate {
    pub id: String,
    pub base: String,
    pub source: String,
    pub issue: String,
    pub detail: Detail,
}

fn valid_turn(sequence: &str) -> bool {
    sequence
        .parse::<u64>()
        .is_ok_and(|turn| turn != 0 && turn.to_string() == sequence)
}

fn is_revision(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn parse_detail(markdown: &str) -> Option<Detail> {
    let mut lines = markdown
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter_map(|line| line.strip_prefix("Reply detail: "));
    let detail = match lines.next()? {
        "brief" => Detail::Brief,
        "detailed" => Detail::Detailed,
        _ => return None,
    };
    lines.next().is_none().then_some(detail)
}

fn fingerprint(fields: &[&str]) -> String {
    // Match Go encoding/json's default HTML escaping for existing scope and receipts.
    let encoded = serde_json::to_string(fields)
        .expect("strings are JSON serializable")
        .replace('<', r"\u003c")
        .replace('>', r"\u003e")
        .replace('&', r"\u0026")
        .replace('\u{2028}', r"\u2028")
        .replace('\u{2029}', r"\u2029");
    hex::encode(Sha256::digest(encoded.as_bytes()))
}
