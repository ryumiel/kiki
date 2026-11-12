use super::super::wire::Reply;
use super::*;
use std::fs;
use std::os::unix::fs::{symlink, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

struct Fixture {
    home: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let home = std::env::var_os("HOME").expect("macOS test home");
        Self {
            home: tempfile::Builder::new()
                .prefix(".ka")
                .tempdir_in(home)
                .unwrap(),
        }
    }

    fn dir(&self) -> PathBuf {
        self.home
            .path()
            .join("Library/Application Support/Kiki/FrontendActivation/v1")
    }

    fn namespace(&self) -> io::Result<Namespace> {
        Namespace::open(&self.dir(), self.home.path(), true)
    }

    async fn primary(&self) -> FrontendInstanceGuard {
        match admit(self.namespace(), Instant::now() + ATTEMPT).await {
            Ok(Admission::Primary(guard)) => guard,
            _ => panic!("fixture must acquire primary custody"),
        }
    }

    async fn peer(&self) -> (UnixStream, Request) {
        let ns = self.namespace().unwrap();
        let capture = ns.capture().unwrap();
        (
            UnixStream::connect(ns.socket_path()).await.unwrap(),
            Request::new(&capture.descriptor),
        )
    }

    fn child(&self, role: &str) -> Process {
        Process(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    concat!(module_path!(), "::subprocess")
                        .split_once("::")
                        .unwrap()
                        .1,
                    "--nocapture",
                ])
                .env("HOME", self.home.path())
                .env("KIKI_DATA_DIR", self.home.path().join("data"))
                .env("KIKI_TEST_ACTIVATION_CHILD", role)
                .stdin(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }
}

struct Process(Child);

impl Process {
    async fn success(&mut self) {
        timeout_at(Instant::now() + ATTEMPT, async {
            loop {
                if let Some(status) = self.0.try_wait().unwrap() {
                    assert!(status.success(), "{status}");
                    return;
                }
                sleep(PUBLICATION_POLL).await;
            }
        })
        .await
        .unwrap();
    }

    fn kill(&mut self) {
        self.0.kill().unwrap();
        assert!(!self.0.wait().unwrap().success());
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn wait_for_file(path: &Path) {
    timeout_at(Instant::now() + ATTEMPT, async {
        while !path.exists() {
            sleep(PUBLICATION_POLL).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn subprocess() {
    let Ok(role) = std::env::var("KIKI_TEST_ACTIVATION_CHILD") else {
        return;
    };
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    match role.as_str() {
        "primary" => {
            let Admission::Primary(mut guard) = claim_or_notify().await else {
                panic!("expected Primary")
            };
            let (tx, mut rx) = mpsc::unbounded_channel::<ShowRequest>();
            assert!(guard.set_show_dispatcher(move |request| {
                tx.send(request).unwrap();
            }));
            fs::write(home.join("ready"), []).unwrap();
            let show = rx.recv().await.unwrap();
            show.run(|| {
                fs::write(home.join("shown"), []).unwrap();
                true
            });
            wait_for_file(&home.join("stop")).await;
            guard.finish().await.unwrap();
        }
        "crash" => {
            let Admission::Primary(_guard) = claim_or_notify().await else {
                panic!("expected Primary")
            };
            fs::write(home.join("ready"), []).unwrap();
            std::future::pending::<()>().await;
        }
        "secondary" => assert!(matches!(
            claim_or_notify().await,
            Admission::ActivatedExisting
        )),
        "stale" => assert!(matches!(
            claim_or_notify().await,
            Admission::Unproven(Failure::Custody)
        )),
        "recover" => recover_stale().await.unwrap(),
        _ => panic!("unrecognized subprocess role"),
    }
}

#[tokio::test]
async fn concurrent_processes_share_one_owner_and_clean_up() {
    let fixture = Fixture::new();
    let mut primary = fixture.child("primary");
    wait_for_file(&fixture.home.path().join("ready")).await;
    let lock = fixture.dir().join(".owner.lock");
    let inode = fs::metadata(&lock).unwrap().ino();
    assert_eq!(recover(fixture.namespace()).await, Err(Failure::Custody));
    fixture.child("secondary").success().await;
    assert!(fixture.home.path().join("shown").exists());
    fs::write(fixture.home.path().join("stop"), []).unwrap();
    primary.success().await;
    assert_eq!(fs::metadata(lock).unwrap().ino(), inode);
    assert!(!fixture.dir().join("activation.sock").exists());
    assert!(!fixture.dir().join("descriptor.json").exists());
    fixture.primary().await.finish().await.unwrap();
}

#[tokio::test]
async fn recovery_requires_free_lock_and_complete_matching_stale_evidence() {
    let fixture = Fixture::new();
    let mut primary = fixture.child("crash");
    wait_for_file(&fixture.home.path().join("ready")).await;
    let lock = fixture.dir().join(".owner.lock");
    let inode = fs::metadata(&lock).unwrap().ino();
    assert_eq!(recover(fixture.namespace()).await, Err(Failure::Custody));
    primary.kill();
    fixture.child("stale").success().await;

    let descriptor = fixture.dir().join("descriptor.json");
    let bytes = fs::read(&descriptor).unwrap();
    fs::write(&descriptor, b"{}").unwrap();
    assert_eq!(recover(fixture.namespace()).await, Err(Failure::Custody));
    assert!(fixture.dir().join("activation.sock").exists());
    fs::write(&descriptor, bytes).unwrap();

    fixture.child("recover").success().await;
    assert_eq!(fs::metadata(lock).unwrap().ino(), inode);
    assert!(!descriptor.exists());
    assert!(!fixture.dir().join("activation.sock").exists());
    fixture.primary().await.finish().await.unwrap();
}

#[tokio::test]
async fn malformed_and_unauthenticated_peers_never_dispatch() {
    let fixture = Fixture::new();
    let mut guard = fixture.primary().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    assert!(guard.set_show_dispatcher(move |show| {
        tx.send(show).unwrap();
    }));

    let (_, request) = fixture.peer().await;
    let valid = serde_json::to_value(&request).unwrap();
    let mut wrong_credential = valid.clone();
    wrong_credential["credential"] =
        serde_json::json!(format!("{}.{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4()));
    let mut wrong_nonce = valid.clone();
    wrong_nonce["process_nonce"] = serde_json::json!(uuid::Uuid::new_v4().to_string());
    let mut wrong_action = valid.clone();
    wrong_action["type"] = serde_json::json!("quit");
    let mut unknown = valid.clone();
    unknown["target"] = serde_json::json!("other");
    let valid_line = serde_json::to_string(&valid).unwrap();
    let duplicate = format!("{{\"type\":\"show\",{}", &valid_line[1..]);
    let mut frames = vec![wrong_credential, wrong_nonce, wrong_action, unknown]
        .into_iter()
        .map(|message| serde_json::to_vec(&message).unwrap())
        .collect::<Vec<_>>();
    frames.extend([duplicate.into_bytes(), vec![0xff], vec![b' '; 1024]]);

    for mut bytes in frames {
        let (mut stream, _) = fixture.peer().await;
        bytes.push(b'\n');
        stream.write_all(&bytes).await.unwrap();
        assert!(timeout_at(
            Instant::now() + READ * 2,
            wire::read_frame::<Reply>(&mut stream)
        )
        .await
        .unwrap()
        .is_none());
    }
    assert!(rx.try_recv().is_err());

    let (mut stream, request) = fixture.peer().await;
    let mut bytes = wire::encode_frame(&request).unwrap();
    bytes.extend_from_within(..);
    stream.write_all(&bytes).await.unwrap();
    let show = timeout_at(Instant::now() + READ, rx.recv())
        .await
        .unwrap()
        .unwrap();
    show.run(|| true);
    assert!(request.confirms(wire::read_frame(&mut stream).await.unwrap()));
    assert!(wire::read_frame::<Reply>(&mut stream).await.is_none());
    assert!(rx.try_recv().is_err());
    guard.finish().await.unwrap();
}

#[tokio::test]
async fn delayed_setup_and_retirement_fence_queued_show() {
    let fixture = Fixture::new();
    let mut guard = fixture.primary().await;
    let (mut first, request) = fixture.peer().await;
    wire::write_frame(&mut first, &request).await.unwrap();

    // A second authenticated peer can observe that the first owns the slot
    // even though setup has not published the dispatcher yet.
    sleep(PUBLICATION_POLL * 4).await;
    let (mut second, other) = fixture.peer().await;
    wire::write_frame(&mut second, &other).await.unwrap();
    let reply = timeout_at(Instant::now() + READ, wire::read_frame(&mut second))
        .await
        .unwrap()
        .unwrap();
    assert!(!other.confirms(reply));

    let (tx, mut rx) = mpsc::unbounded_channel();
    assert!(guard.set_show_dispatcher(move |show| {
        tx.send(show).unwrap();
    }));
    let show = timeout_at(Instant::now() + READ, rx.recv())
        .await
        .unwrap()
        .unwrap();
    show.run(|| true);
    assert!(request.confirms(wire::read_frame(&mut first).await.unwrap()));

    let (mut peer, request) = fixture.peer().await;
    wire::write_frame(&mut peer, &request).await.unwrap();
    let late = timeout_at(Instant::now() + READ, rx.recv())
        .await
        .unwrap()
        .unwrap();
    guard.fence();
    late.run(|| panic!("retired callback must not run"));
    guard.finish().await.unwrap();
    assert!(!wire::read_frame(&mut peer)
        .await
        .is_some_and(|reply| request.confirms(reply)));
}

#[tokio::test]
async fn cleanup_preserves_replacement_and_quarantines_lock() {
    let fixture = Fixture::new();
    let guard = fixture.primary().await;
    let descriptor = fixture.dir().join("descriptor.json");
    // Keep the original inode allocated while substituting a foreign name.
    fs::rename(&descriptor, fixture.dir().join("previous")).unwrap();
    let target = fixture.home.path().join("foreign");
    fs::write(&target, b"preserve").unwrap();
    symlink(&target, &descriptor).unwrap();
    assert_eq!(guard.finish().await, Err(Failure::CleanupUnconfirmed));
    assert_eq!(fs::read_link(descriptor).unwrap(), target);
    assert!(!fixture.dir().join("activation.sock").exists());
    assert_eq!(recover(fixture.namespace()).await, Err(Failure::Custody));
}

#[tokio::test]
async fn active_show_keeps_capacity_and_custody_after_reply_expires() {
    let fixture = Fixture::new();
    let mut guard = fixture.primary().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    assert!(guard.set_show_dispatcher(move |show| {
        tx.send(show).unwrap();
    }));
    let (mut first, request) = fixture.peer().await;
    wire::write_frame(&mut first, &request).await.unwrap();
    let show = timeout_at(Instant::now() + READ, rx.recv())
        .await
        .unwrap()
        .unwrap();
    let (started, began) = oneshot::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let callback = std::thread::spawn(move || {
        show.run(|| {
            started.send(()).unwrap();
            resume.recv().is_ok()
        })
    });
    timeout_at(Instant::now() + READ, began)
        .await
        .unwrap()
        .unwrap();

    let reply = timeout_at(Instant::now() + ATTEMPT, wire::read_frame(&mut first))
        .await
        .unwrap()
        .unwrap();
    assert!(!request.confirms(reply));

    let (mut second, other) = fixture.peer().await;
    wire::write_frame(&mut second, &other).await.unwrap();
    let reply = timeout_at(Instant::now() + READ, wire::read_frame(&mut second))
        .await
        .unwrap()
        .unwrap();
    assert!(!other.confirms(reply));
    assert!(rx.try_recv().is_err());

    guard.fence();
    let finish = tokio::spawn(guard.finish());
    tokio::task::yield_now().await;
    assert!(!finish.is_finished());
    assert!(fixture.dir().join("activation.sock").exists());
    assert_eq!(recover(fixture.namespace()).await, Err(Failure::Custody));

    release.send(()).unwrap();
    callback.join().unwrap();
    timeout_at(Instant::now() + READ, finish)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!fixture.dir().join("activation.sock").exists());
}

#[tokio::test]
async fn ready_socket_frame_cannot_win_an_elapsed_read_deadline() {
    use super::super::wire::Identity;

    let (mut sender, receiver) = UnixStream::pair().unwrap();
    let identity = Identity::Darwin { dev: 1, ino: 2 };
    let descriptor = Arc::new(Descriptor::new(identity, identity));
    wire::write_frame(&mut sender, &Request::new(&descriptor))
        .await
        .unwrap();

    let dispatch: Dispatch = Arc::new(|_| panic!("expired frame must not dispatch"));
    let (_ready, setup) = watch::channel(Some(dispatch));
    handle_peer(
        receiver,
        Instant::now() - READ,
        descriptor,
        setup,
        Arc::new(Lifecycle::new()),
    )
    .await;
    assert!(wire::read_frame::<Reply>(&mut sender).await.is_none());
}

#[tokio::test(start_paused = true)]
async fn stalled_client_cannot_write_when_capacity_returns_after_deadline() {
    use tokio::io::AsyncReadExt;

    let (sender, mut peer) = UnixStream::pair().unwrap();
    sender.writable().await.unwrap();
    let filler = [b' '; 4096];
    let mut filled = 0;
    loop {
        match sender.try_write(&filler) {
            Ok(written) => filled += written,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
            Err(e) => panic!("socket fill failed: {e}"),
        }
        assert!(filled < 4 * 1024 * 1024);
    }
    assert!(filled > 0);

    let sending = send_before(&sender, b"frame\n", Instant::now() + READ);
    tokio::pin!(sending);
    assert!(futures_util::poll!(&mut sending).is_pending());
    tokio::time::advance(READ * 2).await;
    let mut drained = vec![0; filled];
    peer.read_exact(&mut drained).await.unwrap();
    assert!(drained.iter().all(|&byte| byte == b' '));
    assert_eq!(sending.await.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert_eq!(
        peer.try_read(&mut [0]).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}
