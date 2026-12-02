#[cfg(target_os = "macos")]
mod macos {
    use kiki_api::integration_admin::*;
    use serde_json::{json, Value};
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, PermissionsExt},
        path::PathBuf,
        process::{Child, Command, Stdio},
        time::Duration,
    };
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::UnixStream,
        time::{sleep, timeout},
    };

    struct Peer {
        root: PathBuf,
        child: Option<Child>,
    }
    impl Peer {
        async fn new(mode: &str) -> Self {
            // A short canonical path under the private account, never /tmp's writable ancestors.
            let home = std::env::var("HOME").unwrap();
            let root =
                PathBuf::from(home).join(format!(".kiki-ipc-{}", uuid::Uuid::new_v4().simple()));
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            fs::write(
                root.join("credential"),
                "independent-integration-test-credential",
            )
            .unwrap();
            fs::set_permissions(root.join("credential"), fs::Permissions::from_mode(0o600))
                .unwrap();
            let mut peer = Self { root, child: None };
            peer.start(mode).await;
            peer
        }
        async fn start(&mut self, mode: &str) {
            let child = Command::new(env!("CARGO_BIN_EXE_kiki-integration-peer"))
                .arg(&self.root)
                .arg(mode)
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap();
            assert_ne!(child.id(), std::process::id());
            println!(
                "actual processes parent={} peer={}",
                std::process::id(),
                child.id()
            );
            self.child = Some(child);
            timeout(Duration::from_secs(5), async {
                loop {
                    if fs::symlink_metadata(self.root.join("integration.sock"))
                        .is_ok_and(|socket| socket.permissions().mode() & 0o077 == 0)
                    {
                        break;
                    }
                    if let Some(status) = self.child.as_mut().unwrap().try_wait().unwrap() {
                        panic!("peer failed {status}");
                    }
                    sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        }
        fn endpoint(&self) -> Endpoint {
            Endpoint::new(&self.root).unwrap()
        }
        fn credential(&self) -> Credential {
            Credential::load(&self.root.join("credential")).unwrap()
        }
        async fn client(&self) -> AdminClient {
            AdminClient::connect(
                &self.endpoint(),
                "test-target",
                &self.credential(),
                vec!["devices".into()],
            )
            .await
            .unwrap()
        }
        fn stop(&mut self) {
            if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        async fn marker(&self, name: &str) {
            timeout(Duration::from_secs(5), async {
                while !self.root.join(name).exists() {
                    sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        }
    }
    impl Drop for Peer {
        fn drop(&mut self) {
            self.stop();
            let _ = fs::remove_dir_all(&self.root);
        }
    }
    async fn status(client: &AdminClient, desired: ObservationStatus) -> Observation {
        let mut watch = client.observation();
        timeout(Duration::from_secs(6), async {
            loop {
                let value = watch.borrow().clone();
                if value.status == desired {
                    return value;
                }
                watch.changed().await.unwrap();
            }
        })
        .await
        .unwrap()
    }
    async fn count(client: &AdminClient, value: u64) {
        let mut state = client.observation();
        timeout(Duration::from_secs(5), async {
            loop {
                if state
                    .borrow()
                    .projections
                    .get("devices")
                    .is_some_and(|p| p.state["count"] == value)
                {
                    break;
                }
                state.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn dcs_projection_and_history_are_passive_across_real_attachments() {
        let mut peer = Peer::new("dcs_observation").await;
        let attach = |peer: &Peer| {
            let endpoint = peer.endpoint();
            let credential = peer.credential();
            async move {
                AdminClient::connect(
                    &endpoint,
                    "test-target",
                    &credential,
                    vec!["dcs_observation".into()],
                )
                .await
                .unwrap()
            }
        };
        let client = attach(&peer).await;
        let mut observed = client.observation();
        let phase = |observed: &Observation, expected| {
            observed.status == ObservationStatus::Current
                && observed
                    .projections
                    .get("dcs_observation")
                    .is_some_and(|projection| projection.state["flight"]["phase"] == expected)
        };
        timeout(
            Duration::from_secs(5),
            observed.wait_for(|value| phase(value, "parked")),
        )
        .await
        .unwrap()
        .unwrap();
        fs::write(peer.root.join("publish-dcs-transition"), "").unwrap();
        timeout(
            Duration::from_secs(5),
            observed.wait_for(|value| phase(value, "taxi")),
        )
        .await
        .unwrap()
        .unwrap();
        for (source, availability) in [("radio", "unknown"), ("transcript", "unavailable")] {
            let reply = client
                .request("history", json!({"source":source,"cursor":null,"limit":40}))
                .await
                .unwrap();
            assert_eq!(reply["history"]["availability"], availability);
        }
        peer.stop();
        timeout(
            Duration::from_secs(5),
            observed.wait_for(|value| value.status == ObservationStatus::Unavailable),
        )
        .await
        .unwrap()
        .unwrap();
        // Fixture cleanup knows the process is reaped and the old root is private.
        fs::remove_file(peer.root.join("integration.sock")).unwrap();
        fs::remove_file(peer.root.join("publish-dcs-transition")).unwrap();
        peer.start("dcs_observation").await;
        let replacement = attach(&peer).await;
        assert_ne!(
            client.attachment()["instance_id"],
            replacement.attachment()["instance_id"]
        );
        timeout(
            Duration::from_secs(5),
            replacement
                .observation()
                .wait_for(|value| phase(value, "parked")),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(!peer.root.join("effects").exists());
    }

    #[tokio::test]
    async fn closing_a_ready_settings_subscription_leaves_other_observation_active() {
        let mut peer = Peer::new("normal").await;
        let observation = peer.client().await;
        let settings = peer.client().await;
        let observer_identity = observation.ready_identity().await.unwrap();
        let settings_identity = settings.ready_identity().await.unwrap();
        assert_eq!(settings_identity.target_id, observer_identity.target_id);
        assert_eq!(settings_identity.instance_id, observer_identity.instance_id);
        assert_ne!(
            settings_identity.connection_id,
            observer_identity.connection_id
        );
        assert_ne!(
            settings_identity.subscription_id,
            observer_identity.subscription_id
        );

        let closing = settings.close();
        assert!(matches!(
            settings.request("show", json!({})).await,
            Err(AdminError::Unavailable)
        ));
        closing.await.unwrap();
        settings.close().await.unwrap();
        assert_eq!(settings.begin_retirement().await, Some(true));
        status(&settings, ObservationStatus::Unavailable).await;
        observation.request("show", json!({})).await.unwrap();
        count(&observation, 1).await;

        peer.stop();
        status(&observation, ObservationStatus::Unavailable).await;
        assert_eq!(observation.begin_retirement().await, Some(false));
        assert!(matches!(
            observation.close().await,
            Err(AdminError::CleanupUnconfirmed)
        ));
    }

    #[tokio::test]
    async fn actual_process_hydration_commands_history_and_delayed_replies() {
        let peer = Peer::new("delayed_reply").await;
        let client = peer.client().await;
        let initial = status(&client, ObservationStatus::Current).await;
        assert!(initial.history_gap);
        count(&client, 0).await;
        let reply = client.request("show", json!({})).await.unwrap();
        assert_eq!(reply["operation"], "show");
        count(&client, 2).await;
        let history = client
            .request(
                "history",
                json!({"source":"transcript","cursor":null,"limit":20}),
            )
            .await
            .unwrap();
        assert_eq!(history["history"]["availability"], "unknown");
        assert!(client.observation().borrow().history_gap);
        assert!(matches!(
            client.request("arbitrary_invoke", json!({})).await,
            Err(AdminError::InvalidFrame)
        ));
    }
    #[tokio::test]
    async fn event_during_delayed_snapshot_is_not_lost() {
        let peer = Peer::new("delayed_snapshot").await;
        let client = peer.client().await;
        peer.marker("snapshot-start").await;
        client.request("show", json!({})).await.unwrap();
        status(&client, ObservationStatus::Current).await;
        count(&client, 1).await;
        client.request("show", json!({})).await.unwrap();
        count(&client, 2).await;
    }
    #[tokio::test]
    async fn runtime_replacement_requires_snapshot_recovery() {
        let peer = Peer::new("runtime_replacement").await;
        let client = peer.client().await;
        status(&client, ObservationStatus::Current).await;
        client.request("show", json!({})).await.unwrap();
        count(&client, 1).await;
        let state = status(&client, ObservationStatus::Current).await;
        assert_eq!(
            state.projections["devices"].runtime_instance_id.as_deref(),
            Some("replacement-runtime")
        );
    }
    #[tokio::test]
    async fn subscription_failure_and_bounded_churn_remain_not_current() {
        let peer = Peer::new("subscription_failure").await;
        let client = peer.client().await;
        let state = status(&client, ObservationStatus::Unavailable).await;
        assert!(state.last_error.unwrap().contains("unavailable"));
        assert!(state.projections.is_empty());
        let peer = Peer::new("churn").await;
        let client = peer.client().await;
        sleep(Duration::from_secs(3)).await;
        assert_eq!(
            client.observation().borrow().status,
            ObservationStatus::Stale
        );
        assert_eq!(
            fs::read_to_string(peer.root.join("snapshot-start")).unwrap(),
            "2"
        );
        sleep(Duration::from_millis(600)).await;
        assert_eq!(
            fs::read_to_string(peer.root.join("snapshot-start")).unwrap(),
            "2"
        );
    }
    #[tokio::test]
    async fn hydration_and_outbound_overflow_retire_real_attachments() {
        let peer = Peer::new("hydration_overflow").await;
        let client = peer.client().await;
        let state = status(&client, ObservationStatus::Unavailable).await;
        assert!(state.last_error.unwrap().contains("overflow"));
        assert!(state.history_gap);
        let peer = Peer::new("outbound_overflow").await;
        let client = peer.client().await;
        status(&client, ObservationStatus::Current).await;
        let _ = client.request("show", json!({})).await;
        status(&client, ObservationStatus::Unavailable).await;
    }
    #[tokio::test]
    async fn failed_refresh_is_bounded_and_visibly_stale() {
        let peer = Peer::new("failed_recovery").await;
        let client = peer.client().await;
        status(&client, ObservationStatus::Current).await;
        client.request("show", json!({})).await.unwrap();
        sleep(Duration::from_secs(2)).await;
        assert_eq!(
            client.observation().borrow().status,
            ObservationStatus::Stale
        );
        assert_eq!(
            fs::read_to_string(peer.root.join("snapshot-start")).unwrap(),
            "3"
        );
    }
    #[tokio::test]
    async fn request_disconnect_and_peer_exit_have_unknown_outcomes_without_replay() {
        for mode in ["peer_exit", "interrupted_response"] {
            let mut peer = Peer::new(mode).await;
            let client = peer.client().await;
            status(&client, ObservationStatus::Current).await;
            let copy = client.clone();
            let pending = tokio::spawn(async move { copy.request("show", json!({})).await });
            peer.marker("effects").await;
            peer.stop();
            assert!(matches!(
                pending.await.unwrap(),
                Err(AdminError::OutcomeUnknown)
            ));
            assert_eq!(fs::read_to_string(peer.root.join("effects")).unwrap(), "1");
            // The peer is dead: only this test's known private endpoint is removed, never product stale recovery.
            fs::remove_file(peer.root.join("integration.sock")).unwrap();
            fs::remove_file(peer.root.join("snapshot-start")).unwrap();
            peer.start("normal").await;
            let reconnect = peer.client().await;
            status(&reconnect, ObservationStatus::Current).await;
            count(&reconnect, 0).await;
            sleep(Duration::from_millis(200)).await;
            assert_eq!(fs::read_to_string(peer.root.join("effects")).unwrap(), "1");
            assert_eq!(
                client.observation().borrow().status,
                ObservationStatus::Unavailable
            );
        }
    }
    async fn raw_reply(peer: &Peer, value: Value) -> Value {
        let stream = UnixStream::connect(peer.root.join("integration.sock"))
            .await
            .unwrap();
        let (read, mut write) = stream.into_split();
        write
            .write_all(format!("{value}\n").as_bytes())
            .await
            .unwrap();
        let mut line = String::new();
        timeout(
            Duration::from_secs(3),
            BufReader::new(read).read_line(&mut line),
        )
        .await
        .unwrap()
        .unwrap();
        serde_json::from_str(&line).unwrap()
    }
    fn valid_hello() -> Value {
        json!({
            "type":"hello", "request_id":"test", "protocol":"integration-admin",
            "version":5, "role":"frontend", "target_id":"test-target",
            "credential":"independent-integration-test-credential"
        })
    }

    #[tokio::test]
    async fn v5_client_rejects_a_well_formed_v4_hello_reply_before_subscribing() {
        let mut peer = Peer::new("normal").await;
        let mut old_reply = raw_reply(&peer, valid_hello()).await;
        assert_eq!(old_reply["type"], "hello_reply");
        assert_eq!(old_reply["version"], 5);
        assert!(old_reply.get("retirement_event").is_some());
        old_reply["version"] = json!(4);
        peer.stop();
        let socket = peer.root.join("integration.sock");
        fs::remove_file(&socket).unwrap();
        let old_peer = tokio::net::UnixListener::bind(&socket).unwrap();
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
        let legacy_hello = async {
            let (stream, _) = old_peer.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut read = BufReader::new(read);
            let mut line = String::new();
            read.read_line(&mut line).await.unwrap();
            let hello: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(hello["version"], 5);
            old_reply["request_id"] = hello["request_id"].clone();
            write
                .write_all(format!("{old_reply}\n").as_bytes())
                .await
                .unwrap();
            line.clear();
            assert_eq!(read.read_line(&mut line).await.unwrap(), 0);
        };
        let endpoint = peer.endpoint();
        let credential = peer.credential();
        let client = AdminClient::connect(&endpoint, "test-target", &credential, vec![]);
        let (_, result) = timeout(Duration::from_secs(5), async {
            tokio::join!(legacy_hello, client)
        })
        .await
        .unwrap();
        assert!(matches!(result, Err(AdminError::InvalidFrame)));
    }

    #[tokio::test]
    async fn wrong_auth_target_version_and_malformed_messages_have_no_effect() {
        let peer = Peer::new("normal").await;
        for (field, value, code) in [
            ("credential", json!("wrong"), "unauthorized"),
            ("target_id", json!("wrong"), "target_mismatch"),
            ("version", json!(4), "version_mismatch"),
            ("version", json!(6), "version_mismatch"),
        ] {
            let mut hello = valid_hello();
            hello[field] = value;
            assert_eq!(raw_reply(&peer, hello).await["code"], code);
        }
        let wrong = Credential::from_native("wrong".into()).unwrap();
        assert!(matches!(
            AdminClient::connect(
                &peer.endpoint(),
                "test-target",
                &wrong,
                vec!["devices".into()]
            )
            .await,
            Err(AdminError::Rejected(_))
        ));
        for bytes in [b"{bad}\n".to_vec(), vec![0xff, b'\n'], vec![b'x'; 1048577]] {
            let mut stream = UnixStream::connect(peer.root.join("integration.sock"))
                .await
                .unwrap();
            let _ = stream.write_all(&bytes).await;
            use tokio::io::AsyncReadExt;
            let mut byte = [0; 1];
            let result = timeout(Duration::from_secs(3), stream.read(&mut byte))
                .await
                .unwrap();
            assert!(matches!(result, Ok(0) | Err(_)));
        }
        assert!(!peer.root.join("effects").exists());
    }
    #[tokio::test]
    async fn endpoint_refuses_permissions_symlinks_and_unproven_stale_socket() {
        let peer = Peer::new("normal").await;
        fs::set_permissions(&peer.root, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            Endpoint::new(&peer.root),
            Err(AdminError::Security)
        ));
        fs::set_permissions(&peer.root, fs::Permissions::from_mode(0o700)).unwrap();
        let link = peer.root.with_extension("link");
        std::os::unix::fs::symlink(&peer.root, &link).unwrap();
        assert!(matches!(Endpoint::new(&link), Err(AdminError::Security)));
        fs::remove_file(link).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_kiki-integration-peer"))
            .arg(&peer.root)
            .arg("normal")
            .output()
            .unwrap();
        assert!(!output.status.success());
        let client = peer.client().await;
        status(&client, ObservationStatus::Current).await;
        fs::set_permissions(
            peer.root.join("credential"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        assert!(matches!(
            Credential::load(&peer.root.join("credential")),
            Err(AdminError::Security)
        ));
    }
    #[tokio::test]
    async fn request_timeout_never_retries_the_effect() {
        let peer = Peer::new("timeout").await;
        let client = peer.client().await;
        status(&client, ObservationStatus::Current).await;
        assert!(matches!(
            client.request("show", json!({})).await,
            Err(AdminError::OutcomeUnknown)
        ));
        assert_eq!(fs::read_to_string(peer.root.join("effects")).unwrap(), "1");
    }

    #[tokio::test]
    async fn permissive_darwin_acl_is_rejected_even_with_private_mode_bits() {
        let peer = Peer::new("normal").await;
        let added = Command::new("/bin/chmod")
            .args([
                "+a",
                "everyone allow add_file,add_subdirectory,delete_child",
            ])
            .arg(&peer.root)
            .status()
            .unwrap();
        assert!(added.success());
        assert!(matches!(
            Endpoint::new(&peer.root),
            Err(AdminError::Security)
        ));
        assert!(Command::new("/bin/chmod")
            .arg("-N")
            .arg(&peer.root)
            .status()
            .unwrap()
            .success());
        let client = peer.client().await;
        status(&client, ObservationStatus::Current).await;
    }
    #[tokio::test]
    async fn unavailable_endpoint_and_unknown_capability_are_deterministic() {
        let mut peer = Peer::new("normal").await;
        let client = peer.client().await;
        status(&client, ObservationStatus::Current).await;
        assert!(
            matches!(client.request("settings_read",json!({"resource":"runtime_settings"})).await,Err(AdminError::Rejected(ref code)) if code=="unsupported")
        );
        peer.stop();
        fs::remove_file(peer.root.join("integration.sock")).unwrap();
        assert!(AdminClient::connect(
            &peer.endpoint(),
            "test-target",
            &peer.credential(),
            vec!["devices".into()]
        )
        .await
        .is_err());
    }

    #[tokio::test]
    async fn retired_runtime_callback_cannot_replace_current_source() {
        let peer = Peer::new("old_callback").await;
        let client = peer.client().await;
        status(&client, ObservationStatus::Current).await;
        client.request("show", json!({})).await.unwrap();
        count(&client, 1).await;
        peer.marker("old-callback").await;
        assert_eq!(
            fs::read_to_string(peer.root.join("old-callback")).unwrap(),
            "true"
        );
        assert_eq!(
            client.observation().borrow().projections["devices"].state["count"],
            1
        );
    }
    #[tokio::test]
    async fn invalidation_during_pending_refresh_causes_a_second_coalesced_query() {
        let peer = Peer::new("dirty_refresh").await;
        let client = peer.client().await;
        status(&client, ObservationStatus::Current).await;
        client.request("show", json!({})).await.unwrap();
        sleep(Duration::from_secs(2)).await;
        status(&client, ObservationStatus::Current).await;
        assert_eq!(
            fs::read_to_string(peer.root.join("snapshot-start")).unwrap(),
            "2"
        );
    }

    #[tokio::test]
    async fn event_before_snapshot_capture_is_covered_by_owner_revision() {
        let peer = Peer::new("pre_snapshot").await;
        let client = peer.client().await;
        status(&client, ObservationStatus::Current).await;
        count(&client, 1).await;
        assert_eq!(
            fs::read_to_string(peer.root.join("pre-event")).unwrap(),
            "true"
        );
    }

    #[tokio::test]
    async fn review_regression_runtime_retirement_invalidates_all_dependent_domains() {
        let peer = Peer::new("multi_domain_restart").await;
        let all = AdminClient::connect(
            &peer.endpoint(),
            "test-target",
            &peer.credential(),
            vec!["devices".into(), "other".into()],
        )
        .await
        .unwrap();
        let only = AdminClient::connect(
            &peer.endpoint(),
            "test-target",
            &peer.credential(),
            vec!["other".into()],
        )
        .await
        .unwrap();
        status(&all, ObservationStatus::Current).await;
        status(&only, ObservationStatus::Current).await;
        all.request("show", json!({})).await.unwrap();
        sleep(Duration::from_millis(350)).await;
        assert_eq!((all.observation().borrow().status==ObservationStatus::Current,only.observation().borrow().status==ObservationStatus::Current),(false,false),"neither complete hydration nor a subset subscription may claim retired runtime data is current");
        all.request("show", json!({})).await.unwrap();
        for client in [&all, &only] {
            let fresh = status(client, ObservationStatus::Current).await;
            assert_eq!(
                fresh.projections["other"].runtime_instance_id.as_deref(),
                Some("replacement-runtime")
            );
            assert_eq!(fresh.projections["other"].state["count"], 2);
        }
    }
    async fn rejected_mutation_response(mode: &str) {
        let peer = Peer::new(mode).await;
        let client = peer.client().await;
        status(&client, ObservationStatus::Current).await;
        let result = client.request("show", json!({})).await;
        assert!(
            matches!(result, Err(AdminError::OutcomeUnknown)),
            "effect must remain unknown after semantically invalid response: {result:?}"
        );
        assert_eq!(fs::read_to_string(peer.root.join("effects")).unwrap(), "1");
        status(&client, ObservationStatus::Unavailable).await;
    }
    #[tokio::test]
    async fn review_regression_wrong_ack_preserves_unknown_mutation() {
        rejected_mutation_response("wrong_ack").await;
    }
    #[tokio::test]
    async fn review_regression_wrong_reply_family_preserves_unknown_mutation() {
        rejected_mutation_response("wrong_family").await;
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn unsupported_host_rejects_development_peer() {
    assert_eq!(kiki_api::integration_admin::supported_host(), cfg!(windows));
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_kiki-integration-peer"))
        .output()
        .expect("development peer should start");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("requires macOS"));
}
