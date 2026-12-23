use super::*;
use std::{
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::{
    net::TcpStream,
    process::{Child, Command},
};

pub(crate) struct ManagedFixture {
    binary: PathBuf,
    child: Child,
    endpoint: SocketAddr,
    instance: String,
    pid: u32,
}

impl ManagedFixture {
    pub(crate) async fn start(binary: PathBuf) -> Self {
        let prior = timeout(
            WAIT,
            Command::new(&binary)
                .arg("status")
                .kill_on_drop(true)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(!prior.status.success());
        assert!(String::from_utf8_lossy(&prior.stderr).contains("no local Rio endpoint"));
        let reservation = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = reservation.local_addr().unwrap();
        drop(reservation);
        let child = Command::new(&binary)
            .args([
                "-listen",
                &endpoint.to_string(),
                "-provider",
                "deterministic",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = child.id().unwrap();
        let mut fixture = Self {
            binary,
            child,
            endpoint,
            instance: String::new(),
            pid,
        };
        fixture.instance = fixture.wait_for_clients(0).await["instance"]
            .as_str()
            .unwrap()
            .into();
        fixture
    }

    pub(crate) fn connector(&self) -> crate::application::ManagedRioConnector {
        let (binary, endpoint, instance, pid) = (
            self.binary.clone(),
            self.endpoint,
            self.instance.clone(),
            self.pid,
        );
        Arc::new(move || {
            Box::pin(fixture_voice_stream(
                binary.clone(),
                endpoint,
                instance.clone(),
                pid,
            ))
        })
    }

    pub(crate) async fn wait_for_clients(&mut self, count: usize) -> Value {
        timeout(WAIT, async {
            loop {
                assert!(
                    self.child.try_wait().unwrap().is_none(),
                    "fixture Rio exited"
                );
                if let Ok(status) = managed_status(&self.binary).await {
                    if status["state"] == "starting" && self.instance.is_empty() {
                        sleep(Duration::from_millis(25)).await;
                        continue;
                    }
                    assert_eq!(status["address"], self.endpoint.to_string());
                    if !self.instance.is_empty() {
                        assert_eq!(status["instance"], self.instance);
                    }
                    if status["state"] == "ready"
                        && status["clients"]
                            .as_array()
                            .is_some_and(|clients| clients.len() == count)
                    {
                        return status;
                    }
                }
                sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("expected fixture Rio client count")
    }
}

async fn managed_status(binary: &Path) -> io::Result<Value> {
    let status = Command::new(binary)
        .arg("status")
        .kill_on_drop(true)
        .output()
        .await?;
    if !status.status.success() {
        return Err(io::Error::other("fixture Rio has no ready status"));
    }
    serde_json::from_slice(&status.stdout).map_err(io::Error::other)
}

// The desktop executable exercises the protected-pipe verifier separately.
// Here, the connector independently checks the owned child's established tuple
// before handing the real service socket to the same runtime entry point.
async fn fixture_voice_stream(
    binary: PathBuf,
    endpoint: SocketAddr,
    instance: String,
    pid: u32,
) -> io::Result<(TcpStream, String)> {
    let status = managed_status(&binary).await?;
    if status["instance"] != instance || status["address"] != endpoint.to_string() {
        return Err(io::Error::other("fixture Rio identity changed"));
    }
    let stream = TcpStream::connect(endpoint).await?;
    let netstat =
        PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/netstat.exe");
    let table = Command::new(netstat)
        .args(["-ano", "-p", "TCP"])
        .kill_on_drop(true)
        .output()
        .await?;
    let peer = stream.peer_addr()?.to_string();
    let local = stream.local_addr()?.to_string();
    let owner = pid.to_string();
    let table = String::from_utf8_lossy(&table.stdout);
    let mut matching = table.lines().filter_map(|line| {
        let mut columns = line.split_whitespace();
        if columns.next() == Some("TCP")
            && columns.next() == Some(peer.as_str())
            && columns.next() == Some(local.as_str())
            && columns.next() == Some("ESTABLISHED")
        {
            columns.next()
        } else {
            None
        }
    });
    if matching.next() != Some(owner.as_str()) || matching.next().is_some() {
        return Err(io::Error::other("TCP stream belongs to another process"));
    }
    Ok((stream, instance))
}

async fn observe_voice(rio: &ManagedFixture) -> (VoicePeer, Value) {
    let (stream, _) = fixture_voice_stream(
        rio.binary.clone(),
        rio.endpoint,
        rio.instance.clone(),
        rio.pid,
    )
    .await
    .unwrap();
    let mut peer = VoicePeer::client(stream).await.unwrap();
    send(
        &mut peer,
        json!({"type":"hello","request_id":1,"version":4}),
    )
    .await;
    assert_eq!(next(&mut peer).await["result"], "ok");
    send(
        &mut peer,
        json!({"type":"media_ready","request_id":2,"ready":true}),
    )
    .await;
    loop {
        let frame = next(&mut peer).await;
        if frame["type"] == "reply" && frame["request_id"] == 2 {
            assert_eq!(frame["result"], "ok");
            break;
        }
    }
    loop {
        let frame = next(&mut peer).await;
        if frame["type"] == "status" {
            return (peer, frame);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires an idle same-account management endpoint and a built managed Rio"]
async fn normal_integration_host_sends_tx4_to_managed_rio() {
    let binary = PathBuf::from(std::env::var_os("KIKI_TEST_MANAGED_RIO_EXE").unwrap());
    let mut rio = ManagedFixture::start(binary).await;
    let (mut seed, status) = observe_voice(&rio).await;
    assert!(status["operation_id"].is_null());
    send(&mut seed, json!({"type":"start","request_id":3})).await;
    let started = next(&mut seed).await;
    assert_eq!(started["result"], "ok");
    let operation = started["operation_id"].as_str().unwrap().to_owned();
    drop(seed);
    rio.wait_for_clients(0).await;

    let (_temp, host) = direct_runtime_host().await;
    let (binary, endpoint, instance, pid) = (
        rio.binary.clone(),
        rio.endpoint,
        rio.instance.clone(),
        rio.pid,
    );
    let app = host
        .start_with_managed_rio(
            Arc::new(CollectingEventSink::new()),
            Arc::new(crate::event_bus::LoggingEventBus),
            move || fixture_voice_stream(binary.clone(), endpoint, instance.clone(), pid),
        )
        .unwrap();
    let startup = timeout(WAIT, app.startup()).await.unwrap();
    assert!(matches!(startup, HeadlessStartup::Ready), "{startup:?}");
    rio.wait_for_clients(1).await;
    let wiring = app.wiring().unwrap();
    let mut pcm = wiring
        .audio_capture
        .start_with_direct_test_callback()
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx4 = bind_direct_tx4(handler);
    sleep(Duration::from_millis(250)).await;
    handler.on_joystick_button_down(&tx4).unwrap();
    // Inject at the native PCM callback while production TX4 remains held.
    for _ in 0..10 {
        pcm(&[0.25; 480]);
        sleep(Duration::from_millis(15)).await;
    }
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    sleep(Duration::from_secs(1)).await;
    drop(wiring);
    assert_eq!(app.quit().wait().await, HeadlessRetirement::Complete);
    assert!(host.retire().await);
    rio.wait_for_clients(0).await;
    let (observer, status) = observe_voice(&rio).await;
    assert_eq!(
        status["operation_id"], operation,
        "Integration should detach its voice only"
    );
    assert_eq!(
        status["next_utterance_id"], 2,
        "Rio should have admitted exactly one TX4 utterance"
    );
    assert_eq!(status["input_active"], false);
    assert_eq!(status["output_active"], false);
    println!(
        "managed Rio {} PID {} retained operation {operation} after one TX4 utterance and detach",
        rio.instance, rio.pid
    );
    drop(observer);
    rio.wait_for_clients(0).await;
    // Cleanup is limited to our child even if management is replaced.
    rio.child.kill().await.unwrap();
}
