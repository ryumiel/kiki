//! External steps run only in a disposable full checkout. No user Git configuration.
use super::*;

use sha2::{Digest, Sha256};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn run(root: &Path, args: &[&str]) -> Output {
    let mut git = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            git.env_remove(name);
        }
    }
    git.current_dir(root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_ALLOW_PROTOCOL", "")
        .args([
            "--no-replace-objects",
            "--no-lazy-fetch",
            "--literal-pathspecs",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .unwrap()
}

fn git(root: &Path, args: &[&str]) -> String {
    let out = run(root, args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim_end().into()
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn verify(root: &Path, rev: &str, intake: &str, expected: &str) -> bool {
    let blob = run(root, &["cat-file", "blob", &format!("{rev}:{intake}")]);
    blob.status.success() && digest(&blob.stdout) == expected
}

#[tokio::test]
#[ignore = "explicit feedback qualification requires Git with --no-lazy-fetch"]
async fn feedback_git_publication_and_private_projection() {
    let temp = tempfile::tempdir().unwrap();
    let id = "2b930ec948fe435ea88ed416e2830b07";
    let original = format!("# Settings\n\nRecord: {id}\nCreated: 2026-12-12T03:04:05Z\n\n## Observation\n\nPanel went blank. $Id: original $\n");
    let sha256 = digest(original.as_bytes());
    let handoff = temp.path().join("handoff.md");
    fs::write(&handoff, &original).unwrap();
    let intake = format!("inbox/{id}.md");
    let root = temp.path().join("source");
    fs::create_dir(&root).unwrap();
    let g = |args: &[&str]| git(&root, args);
    g(&["init", "-b", "proposal"]);
    fs::write(root.join("page.md"), "Initial\n").unwrap();
    g(&["add", "page.md"]);
    g(&["commit", "-m", "initial"]);
    let base = g(&["rev-parse", "HEAD"]);
    g(&["branch", "accepted"]);
    let source = Source::grant(MarkdownSource {
        alias: "Fixture".into(),
        repository: root.to_str().unwrap().into(),
        branch: "accepted".into(),
        path: "page.md".into(),
    })
    .await
    .unwrap();
    let first = source.observe().await.unwrap();
    assert_eq!(first.snapshot.commit, base);
    fs::create_dir(root.join("inbox")).unwrap();
    fs::copy(&handoff, root.join(&intake)).unwrap();
    let page = format!("Reported [{id}]({intake})\n");
    fs::write(root.join("page.md"), &page).unwrap();
    let binding = |base: &str| {
        format!(
            "base={base} source={id} {intake}={} page.md={}",
            sha256,
            digest(page.as_bytes())
        )
    };
    let candidate = digest(binding(&base).as_bytes());
    // Git can change an otherwise byte-perfect working copy during staging.
    let attributes = root.join(".git/info/attributes");
    fs::write(&attributes, "inbox/*.md ident\n").unwrap();
    g(&["add", "--", &intake, "page.md"]);
    let converted = g(&["write-tree"]);
    assert!(!verify(&root, &converted, &intake, &sha256));
    assert_eq!(g(&["rev-parse", "accepted"]), base);
    fs::write(attributes, "inbox/*.md -ident\n").unwrap();
    g(&["add", "--renormalize", "--", &intake]);
    g(&[
        "commit",
        "-m",
        &format!("candidate={candidate}\n\n{}", binding(&base)),
    ]);
    let proposed = g(&["rev-parse", "HEAD"]);
    assert!(verify(&root, &proposed, &intake, &sha256));
    assert!(verify(
        &root,
        &proposed,
        "page.md",
        &digest(page.as_bytes())
    ));
    assert!(g(&["log", "-1", "--format=%B"]).contains(&candidate));
    // A replacement must not make the converted tree look byte-identical.
    let converted_blob = g(&["rev-parse", &format!("{converted}:{intake}")]);
    let original_blob = g(&["rev-parse", &format!("{proposed}:{intake}")]);
    g(&["replace", &converted_blob, &original_blob]);
    assert!(!verify(&root, &converted, &intake, &sha256));
    let accepted = "refs/heads/accepted";
    assert!(!g(&["worktree", "list", "--porcelain"]).contains(accepted));
    assert_eq!(
        g(&[
            "for-each-ref",
            "--format=%(refname) %(objectname) %(symref)",
            accepted
        ]),
        format!("{accepted} {base}")
    );
    g(&["update-ref", "--no-deref", accepted, &proposed, &base]);
    let observed = g(&["rev-parse", "--verify", accepted]);
    assert_eq!(observed, proposed);
    assert!(verify(&root, &observed, &intake, &sha256));
    // Reconciliation reads the accepted original, even after the working copy changes.
    fs::write(root.join(&intake), "different").unwrap();
    assert!(verify(&root, accepted, &intake, &sha256));
    assert!(!verify(&root, accepted, &intake, &digest(b"different")));
    assert_ne!(candidate, digest(binding(&proposed).as_bytes()));
    assert_eq!(g(&["rev-list", "--count", accepted, "--", &intake]), "1");
    fs::write(root.join("page.md"), "user edit\n").unwrap();
    let latest = source.observe().await.unwrap();
    assert_eq!(latest.snapshot.commit, proposed);
    assert_eq!(latest.snapshot.blob, g(&["rev-parse", "accepted:page.md"]));
    assert_eq!(latest.text, page);
    let mut state = State {
        projection: Some(latest),
        task: Some(Task {
            owner: PrivateTaskOwner {
                epoch: "old".into(),
                conversation: "owner".into(),
            },
            snapshot: first.snapshot,
            reply: PrivateTaskReply {
                sequence: 1,
                status: PrivateTaskStatus::Completed,
                dispatch: None,
                text: Some("Summary A".into()),
            },
        }),
        ..State::default()
    };
    let result = state.view().result.unwrap();
    assert!(result.old_snapshot);
    assert_eq!(result.snapshot.commit, base);
    assert_eq!(result.text.as_deref(), Some("Summary A"));
    state.retire_task(&ClientState::unavailable(String::new()));
    assert!(state.view().result.is_none());

    g(&["add", "page.md"]);
    g(&["commit", "-m", "human edit"]);
    let human = g(&["rev-parse", "HEAD"]);
    g(&["update-ref", "--no-deref", accepted, &human, &proposed]);
    assert!(!run(
        &root,
        &["update-ref", "--no-deref", accepted, &base, &proposed]
    )
    .status
    .success());
    assert_eq!(source.observe().await.unwrap().text, "user edit\n");
    assert_eq!(fs::read_to_string(root.join(&intake)).unwrap(), "different");
    assert_eq!(digest(&fs::read(handoff).unwrap()), sha256);
}
