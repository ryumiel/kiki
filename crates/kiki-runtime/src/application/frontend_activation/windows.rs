//! Private Windows implementation components, not selected by product builds.

mod wire;

mod native;

/// Offline probe: hold custody while proving exclusive ownership of the exact
/// Show name. Neither handle serves traffic or touches application resources.
fn probe_names(custody: &str, show: &str) -> Result<(), super::FrontendActivationFailure> {
    use super::FrontendActivationFailure as Failure;
    let custody = match native::Pipe::claim(custody) {
        Ok(pipe) => pipe,
        Err(native::NativeError::Owned(pipe)) => {
            if pipe.disconnect().is_err() {
                std::mem::forget(pipe);
                return Err(Failure::CleanupUnconfirmed);
            }
            return Err(Failure::Custody);
        }
        Err(_) => return Err(Failure::Custody),
    };
    let show_result = native::Pipe::claim(show);
    let show_clean = match show_result {
        Ok(pipe) => {
            if pipe.disconnect().is_err() {
                std::mem::forget(pipe);
                std::mem::forget(custody);
                return Err(Failure::CleanupUnconfirmed);
            }
            true
        }
        Err(native::NativeError::Owned(pipe)) => {
            if pipe.disconnect().is_err() {
                std::mem::forget(pipe);
                std::mem::forget(custody);
                return Err(Failure::CleanupUnconfirmed);
            }
            false
        }
        Err(_) => false,
    };
    if custody.disconnect().is_err() {
        std::mem::forget(custody);
        return Err(Failure::CleanupUnconfirmed);
    }
    if show_clean {
        Ok(())
    } else {
        Err(Failure::Namespace)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::frontend_activation::FrontendActivationFailure as Failure;

    fn signal(path: impl AsRef<std::path::Path>, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
        let path = path.as_ref();
        let temporary = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
        std::fs::write(&temporary, bytes)?;
        std::fs::rename(temporary, path)
    }
    const CHILD: &str = "application::frontend_activation::windows::tests::process_child";
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    #[test]
    fn process_child() {
        let Ok(root) = std::env::var("KIKI_FRONTEND_TEST_ROOT") else {
            return;
        };
        let id = std::env::var("KIKI_FRONTEND_TEST_ID").unwrap();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        if std::env::var_os("KIKI_FRONTEND_TEST_CUSTODY_PROBE").is_some() {
            let result = match native::Pipe::claim(&custody) {
                Err(native::NativeError::Io(error)) => {
                    error.raw_os_error().unwrap_or(-1).to_string()
                }
                Err(_) => "security".to_string(),
                Ok(_) => "free".to_string(),
            };
            signal(std::path::Path::new(&root).join("probe"), result).unwrap();
            return;
        }
        if let Ok(index) = std::env::var("KIKI_FRONTEND_TEST_RACER") {
            let deadline = Instant::now() + Duration::from_secs(12);
            while !std::path::Path::new(&root).join("go").exists() && Instant::now() < deadline {
                std::thread::sleep(POLL);
            }
            let result = claim_names(&custody, &show);
            match result {
                Admission::Primary(mut guard) => {
                    assert!(guard.set_show_dispatcher(|request| request.run(|| true)));
                    signal(
                        std::path::Path::new(&root).join(format!("result-{index}")),
                        b"primary",
                    )
                    .unwrap();
                    while !std::path::Path::new(&root).join("release").exists()
                        && Instant::now() < deadline
                    {
                        std::thread::sleep(POLL);
                    }
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .unwrap();
                    runtime.block_on(guard.finish()).unwrap();
                }
                _ => {
                    signal(
                        std::path::Path::new(&root).join(format!("result-{index}")),
                        b"secondary",
                    )
                    .unwrap();
                }
            }
            return;
        }
        if let Ok(index) = std::env::var("KIKI_FRONTEND_TEST_OVERLAP") {
            let result = claim_names_after_corroboration(&custody, &show, || {
                signal(
                    std::path::Path::new(&root).join(format!("overlap-{index}")),
                    b"ready",
                )
                .unwrap();
            });
            assert!(matches!(result, Admission::ActivatedExisting));
            return;
        }
        if std::env::var_os("KIKI_FRONTEND_TEST_SECONDARY").is_some() {
            let result = claim_names_after_corroboration(&custody, &show, || {
                signal(std::path::Path::new(&root).join("corroborated"), b"yes").unwrap();
                let deadline = Instant::now() + Duration::from_secs(10);
                while !std::path::Path::new(&root).join("continue").exists()
                    && Instant::now() < deadline
                {
                    std::thread::sleep(POLL);
                }
            });
            assert!(matches!(
                result,
                Admission::Unproven(Failure::ShowUnconfirmed)
            ));
            return;
        }
        if std::env::var_os("KIKI_FRONTEND_TEST_STALLED").is_some() {
            let client = native::connect(&show).unwrap();
            let request = wire::Request {
                nonce: [5; 16],
                expires_at: native::tick() + 1_000,
            };
            native::write_message(client.as_raw_handle(), &request.encode()).unwrap();
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn PeekNamedPipe(
                    pipe: *mut std::ffi::c_void,
                    buffer: *mut std::ffi::c_void,
                    size: u32,
                    read: *mut u32,
                    available: *mut u32,
                    left: *mut u32,
                ) -> i32;
            }
            let mut available = 0;
            while available == 0 && native::tick() < request.expires_at {
                // SAFETY: this guarded child inspects its live handle without consuming the reply.
                assert_ne!(
                    unsafe {
                        PeekNamedPipe(
                            client.as_raw_handle(),
                            std::ptr::null_mut(),
                            0,
                            std::ptr::null_mut(),
                            &mut available,
                            std::ptr::null_mut(),
                        )
                    },
                    0
                );
                if available == 0 {
                    std::thread::sleep(POLL);
                }
            }
            assert_eq!(
                available, 23,
                "successful callback must have written the reply"
            );
            signal(std::path::Path::new(&root).join("ready"), b"ready").unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while !std::path::Path::new(&root).join("check").exists() && Instant::now() < deadline {
                std::thread::sleep(POLL);
            }
            let disconnected = native::read_message(client.as_raw_handle(), 23).is_err();
            signal(
                std::path::Path::new(&root).join("disconnected"),
                if disconnected {
                    b"yes".as_slice()
                } else {
                    b"no".as_slice()
                },
            )
            .unwrap();
            while !std::path::Path::new(&root).join("stop").exists() && Instant::now() < deadline {
                std::thread::sleep(POLL);
            }
            return;
        }
        let Admission::Primary(mut guard) = claim_names(&custody, &show) else {
            panic!("child primary");
        };
        let delayed = std::env::var_os("KIKI_FRONTEND_TEST_DELAYED").is_some();
        let shown = std::env::var_os("KIKI_FRONTEND_TEST_FALSE").is_none();
        let mut installed = false;
        let (setup_tx, setup_rx) = std::sync::mpsc::channel();
        if delayed {
            guard.lifecycle.observe_setup_wait(setup_tx);
        }
        if !delayed {
            assert!(guard.set_show_dispatcher(move |request| request.run(|| shown)));
            installed = true;
        }
        signal(std::path::Path::new(&root).join("ready"), b"ready").unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while !std::path::Path::new(&root).join("stop").exists() && Instant::now() < deadline {
            if setup_rx.try_recv().is_ok() {
                signal(std::path::Path::new(&root).join("setup-wait"), b"ready").unwrap();
            }
            if !installed && std::path::Path::new(&root).join("install").exists() {
                assert!(guard.set_show_dispatcher(move |request| request.run(|| shown)));
                installed = true;
            }
            std::thread::sleep(POLL);
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = runtime.block_on(guard.finish());
        if std::env::var_os("KIKI_FRONTEND_TEST_FAILED_RETIREMENT").is_some() {
            assert_eq!(result, Err(Failure::CleanupUnconfirmed));
            signal(std::path::Path::new(&root).join("failed"), b"failed").unwrap();
            while !std::path::Path::new(&root).join("release").exists() && Instant::now() < deadline
            {
                std::thread::sleep(POLL);
            }
        } else {
            result.unwrap();
        }
    }
    #[test]
    fn separate_process_primary_confirms_show_and_reclaims_after_exit() {
        let root = tempfile::tempdir().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let mut child = Child(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", CHILD, "--nocapture"])
                .env("KIKI_FRONTEND_TEST_ROOT", root.path())
                .env("KIKI_FRONTEND_TEST_ID", &id)
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !root.path().join("ready").exists() {
            assert!(Instant::now() < deadline, "child did not become ready");
            assert!(child.0.try_wait().unwrap().is_none(), "child exited early");
            std::thread::sleep(POLL);
        }
        assert_eq!(probe_names(&custody, &show), Err(Failure::Custody));
        assert!(matches!(
            claim_names(&custody, &show),
            Admission::ActivatedExisting
        ));
        signal(root.path().join("stop"), b"stop").unwrap();
        while child.0.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "child did not retire");
            std::thread::sleep(POLL);
        }
        assert!(child.0.wait().unwrap().success());
        assert_eq!(probe_names(&custody, &show), Ok(()));
    }
    #[test]
    fn separate_primary_supports_delayed_setup_and_false_result() {
        for shown in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let id = uuid::Uuid::new_v4().to_string();
            let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
            let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args(["--exact", CHILD, "--nocapture"])
                .env("KIKI_FRONTEND_TEST_ROOT", root.path())
                .env("KIKI_FRONTEND_TEST_ID", &id)
                .env("KIKI_FRONTEND_TEST_DELAYED", "1");
            if !shown {
                command.env("KIKI_FRONTEND_TEST_FALSE", "1");
            }
            let mut child = Child(command.spawn().unwrap());
            let deadline = Instant::now() + Duration::from_secs(10);
            while !root.path().join("ready").exists() {
                assert!(Instant::now() < deadline && child.0.try_wait().unwrap().is_none());
                std::thread::sleep(POLL);
            }
            let caller = std::thread::spawn(move || claim_names(&custody, &show));
            while !root.path().join("setup-wait").exists() {
                assert!(Instant::now() < deadline && child.0.try_wait().unwrap().is_none());
                std::thread::sleep(POLL);
            }
            signal(root.path().join("install"), b"install").unwrap();
            let result = caller.join().unwrap();
            assert!(if shown {
                matches!(result, Admission::ActivatedExisting)
            } else {
                matches!(result, Admission::Unproven(Failure::ShowUnconfirmed))
            });
            signal(root.path().join("stop"), b"stop").unwrap();
            while child.0.try_wait().unwrap().is_none() {
                assert!(Instant::now() < deadline);
                std::thread::sleep(POLL);
            }
            assert!(child.0.wait().unwrap().success());
        }
    }
    #[test]
    fn forced_process_exit_reclaims_both_names() {
        let root = tempfile::tempdir().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let mut child = Child(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", CHILD, "--nocapture"])
                .env("KIKI_FRONTEND_TEST_ROOT", root.path())
                .env("KIKI_FRONTEND_TEST_ID", &id)
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !root.path().join("ready").exists() {
            assert!(Instant::now() < deadline && child.0.try_wait().unwrap().is_none());
            std::thread::sleep(POLL);
        }
        assert_eq!(probe_names(&custody, &show), Err(Failure::Custody));
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        assert_eq!(probe_names(&custody, &show), Ok(()));
    }
    #[test]
    fn failed_retirement_keeps_exact_custody_until_process_exit() {
        let root = tempfile::tempdir().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let mut child = Child(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", CHILD, "--nocapture"])
                .env("KIKI_FRONTEND_TEST_ROOT", root.path())
                .env("KIKI_FRONTEND_TEST_ID", &id)
                .env("KIKI_FRONTEND_TEST_FAILED_RETIREMENT", "1")
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !root.path().join("ready").exists() {
            assert!(Instant::now() < deadline && child.0.try_wait().unwrap().is_none());
            std::thread::sleep(POLL);
        }
        let foreign_show = native::Pipe::show(&show, false).unwrap();
        signal(root.path().join("stop"), b"stop").unwrap();
        while !root.path().join("failed").exists() {
            assert!(Instant::now() < deadline && child.0.try_wait().unwrap().is_none());
            std::thread::sleep(POLL);
        }
        drop(foreign_show);
        // This independent probe checks only custody, after Show is no longer occupied.
        assert!(native::Pipe::claim(&show).is_ok());
        assert!(child.0.try_wait().unwrap().is_none());
        let mut probe = Child(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", CHILD, "--nocapture"])
                .env("KIKI_FRONTEND_TEST_ROOT", root.path())
                .env("KIKI_FRONTEND_TEST_ID", &id)
                .env("KIKI_FRONTEND_TEST_CUSTODY_PROBE", "1")
                .spawn()
                .unwrap(),
        );
        while probe.0.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline && child.0.try_wait().unwrap().is_none());
            std::thread::sleep(POLL);
        }
        assert!(probe.0.wait().unwrap().success());
        assert!(child.0.try_wait().unwrap().is_none());
        assert_eq!(std::fs::read(root.path().join("probe")).unwrap(), b"231");
        signal(root.path().join("release"), b"release").unwrap();
        while child.0.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(POLL);
        }
        assert!(child.0.wait().unwrap().success());
        let Admission::Primary(fresh) = claim_names(&custody, &show) else {
            panic!("fresh primary after process exit");
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(fresh.finish()).unwrap();
    }
    #[test]
    fn simultaneous_separate_process_claims_have_one_primary() {
        let root = tempfile::tempdir().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let mut children = Vec::new();
        for index in 0..2 {
            children.push(Child(
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", CHILD, "--nocapture"])
                    .env("KIKI_FRONTEND_TEST_ROOT", root.path())
                    .env("KIKI_FRONTEND_TEST_ID", &id)
                    .env("KIKI_FRONTEND_TEST_RACER", index.to_string())
                    .spawn()
                    .unwrap(),
            ));
        }
        signal(root.path().join("go"), b"go").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !(root.path().join("result-0").exists() && root.path().join("result-1").exists()) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(POLL);
        }
        let results = [
            std::fs::read(root.path().join("result-0")).unwrap(),
            std::fs::read(root.path().join("result-1")).unwrap(),
        ];
        assert_eq!(
            results
                .iter()
                .filter(|result| result.as_slice() == b"primary")
                .count(),
            1
        );
        signal(root.path().join("release"), b"release").unwrap();
        for child in &mut children {
            while child.0.try_wait().unwrap().is_none() {
                assert!(Instant::now() < deadline);
                std::thread::sleep(POLL);
            }
            assert!(child.0.wait().unwrap().success());
        }
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn overlapping_separate_secondaries_corroborate_while_show_is_pending() {
        let root = tempfile::tempdir().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let Admission::Primary(mut guard) = claim_names(&custody, &show) else {
            panic!("primary claim");
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        assert!(guard.set_show_dispatcher(move |request| {
            sender.send(request).unwrap();
        }));
        let spawn = |index: &str| {
            Child(
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", CHILD, "--nocapture"])
                    .env("KIKI_FRONTEND_TEST_ROOT", root.path())
                    .env("KIKI_FRONTEND_TEST_ID", &id)
                    .env("KIKI_FRONTEND_TEST_OVERLAP", index)
                    .spawn()
                    .unwrap(),
            )
        };
        let mut first = spawn("1");
        let first_request = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut second = spawn("2");
        let deadline = Instant::now() + Duration::from_secs(4);
        while !root.path().join("overlap-2").exists() {
            assert!(Instant::now() < deadline && second.0.try_wait().unwrap().is_none());
            tokio::time::sleep(POLL).await;
        }
        first_request.run(|| true);
        let second_request = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        second_request.run(|| true);
        for child in [&mut first, &mut second] {
            while child.0.try_wait().unwrap().is_none() {
                assert!(Instant::now() < deadline);
                tokio::time::sleep(POLL).await;
            }
            assert!(child.0.wait().unwrap().success());
        }
        guard.finish().await.unwrap();
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn separate_secondary_never_promotes_after_primary_leaves() {
        let root = tempfile::tempdir().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let Admission::Primary(guard) = claim_names(&custody, &show) else {
            panic!("primary claim");
        };
        let mut child = Child(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", CHILD, "--nocapture"])
                .env("KIKI_FRONTEND_TEST_ROOT", root.path())
                .env("KIKI_FRONTEND_TEST_ID", &id)
                .env("KIKI_FRONTEND_TEST_SECONDARY", "1")
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !root.path().join("corroborated").exists() {
            assert!(Instant::now() < deadline && child.0.try_wait().unwrap().is_none());
            tokio::time::sleep(POLL).await;
        }
        guard.finish().await.unwrap();
        signal(root.path().join("continue"), b"continue").unwrap();
        while child.0.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline);
            tokio::time::sleep(POLL).await;
        }
        assert!(child.0.wait().unwrap().success());
        assert_eq!(probe_names(&custody, &show), Ok(()));
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn stalled_separate_peer_is_disconnected_before_global_fence() {
        let root = tempfile::tempdir().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let Admission::Primary(mut guard) = claim_names(&custody, &show) else {
            panic!("primary claim");
        };
        assert!(guard.set_show_dispatcher(|request| request.run(|| true)));
        let mut child = Child(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", CHILD, "--nocapture"])
                .env("KIKI_FRONTEND_TEST_ROOT", root.path())
                .env("KIKI_FRONTEND_TEST_ID", &id)
                .env("KIKI_FRONTEND_TEST_STALLED", "1")
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while !root.path().join("ready").exists() {
            assert!(Instant::now() < deadline && child.0.try_wait().unwrap().is_none());
            tokio::time::sleep(POLL).await;
        }
        tokio::time::sleep(Duration::from_millis(1_100)).await;
        signal(root.path().join("check"), b"check").unwrap();
        while !root.path().join("disconnected").exists() {
            assert!(Instant::now() < deadline && child.0.try_wait().unwrap().is_none());
            tokio::time::sleep(POLL).await;
        }
        assert_eq!(
            std::fs::read(root.path().join("disconnected")).unwrap(),
            b"yes"
        );
        let rebound_before_fence = native::Pipe::show(&show, false).unwrap();
        drop(rebound_before_fence);
        assert!(
            notify(&show),
            "listener must accept a fresh exact-name connection while peer lives"
        );
        assert!(child.0.try_wait().unwrap().is_none());
        guard.finish().await.unwrap();
        let rebound = native::Pipe::show(&show, true).unwrap();
        assert!(child.0.try_wait().unwrap().is_none());
        drop(rebound);
        signal(root.path().join("stop"), b"stop").unwrap();
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn primary_serves_one_correlated_show_and_retires() {
        let id = uuid::Uuid::new_v4();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let Admission::Primary(mut guard) = claim_names(&custody, &show) else {
            panic!("primary claim");
        };
        assert!(guard.set_show_dispatcher(|request| request.run(|| true)));
        assert!(matches!(
            claim_names(&custody, &show),
            Admission::ActivatedExisting
        ));
        guard.finish().await.unwrap();
        assert_eq!(probe_names(&custody, &show), Ok(()));
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn false_show_is_unconfirmed_and_never_promotes() {
        let id = uuid::Uuid::new_v4();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let Admission::Primary(mut guard) = claim_names(&custody, &show) else {
            panic!("primary claim");
        };
        assert!(guard.set_show_dispatcher(|request| request.run(|| false)));
        assert!(matches!(
            claim_names(&custody, &show),
            Admission::Unproven(Failure::ShowUnconfirmed)
        ));
        guard.finish().await.unwrap();
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn secondary_waits_for_dispatcher_without_constructing_a_primary() {
        let id = uuid::Uuid::new_v4();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let Admission::Primary(mut guard) = claim_names(&custody, &show) else {
            panic!("primary claim");
        };
        let caller = std::thread::spawn(move || claim_names(&custody, &show));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(guard.set_show_dispatcher(|request| request.run(|| true)));
        assert!(matches!(
            caller.join().unwrap(),
            Admission::ActivatedExisting
        ));
        guard.finish().await.unwrap();
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn running_callback_keeps_custody_after_request_expiry() {
        let id = uuid::Uuid::new_v4();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let Admission::Primary(mut guard) = claim_names(&custody, &show) else {
            panic!("primary claim");
        };
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Arc::new(Mutex::new(Some(release_rx)));
        assert!(guard.set_show_dispatcher(move |request| {
            let release_rx = release_rx.lock().take().unwrap();
            let started_tx = started_tx.clone();
            std::thread::spawn(move || {
                request.run(|| {
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    true
                })
            });
        }));
        let client = native::connect(&show).unwrap();
        let request = wire::Request {
            nonce: [3; 16],
            expires_at: native::tick() + 300,
        };
        native::write_message(client.as_raw_handle(), &request.encode()).unwrap();
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        tokio::time::sleep(Duration::from_millis(350)).await;
        assert!(
            native::read_message(client.as_raw_handle(), 23).is_err(),
            "expired caller must observe disconnection"
        );
        let finish = tokio::spawn(guard.finish());
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(!finish.is_finished());
        assert!(native::Pipe::claim(&custody).is_err());
        release_tx.send(()).unwrap();
        finish.await.unwrap().unwrap();
        drop(client);
        assert!(native::Pipe::claim(&custody).is_ok());
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn disconnected_queued_callback_cannot_run_after_retirement() {
        let id = uuid::Uuid::new_v4();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let Admission::Primary(mut guard) = claim_names(&custody, &show) else {
            panic!("primary claim");
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        assert!(guard.set_show_dispatcher(move |request| {
            sender.send(request).unwrap();
        }));
        let client = native::connect(&show).unwrap();
        let request = wire::Request {
            nonce: [4; 16],
            expires_at: native::tick() + 2_000,
        };
        native::write_message(client.as_raw_handle(), &request.encode()).unwrap();
        let queued = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(client);
        queued.run(|| panic!("disconnected queued callback ran"));
        guard.finish().await.unwrap();
        assert!(native::Pipe::claim(&custody).is_ok());
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn extra_native_record_is_rejected_before_dispatch() {
        let id = uuid::Uuid::new_v4();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let Admission::Primary(mut guard) = claim_names(&custody, &show) else {
            panic!("primary claim");
        };
        let client = native::connect(&show).unwrap();
        let request = wire::Request {
            nonce: [6; 16],
            expires_at: native::tick() + 2_000,
        };
        native::write_message(client.as_raw_handle(), &request.encode()).unwrap();
        native::write_message(client.as_raw_handle(), &[9]).unwrap();
        tokio::time::sleep(Duration::from_millis(40)).await;
        let called = Arc::new(AtomicBool::new(false));
        let observed = called.clone();
        assert!(guard.set_show_dispatcher(move |request| {
            observed.store(true, Ordering::SeqCst);
            request.run(|| true);
        }));
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(!called.load(Ordering::SeqCst));
        assert!(native::read_message(client.as_raw_handle(), 23).is_err());
        guard.finish().await.unwrap();
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn simultaneous_claims_have_only_one_primary() {
        let id = uuid::Uuid::new_v4();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let barrier = Arc::new(std::sync::Barrier::new(3));
        let mut callers = Vec::new();
        for _ in 0..2 {
            let (custody, show, barrier) = (custody.clone(), show.clone(), barrier.clone());
            callers.push(std::thread::spawn(move || {
                barrier.wait();
                claim_names(&custody, &show)
            }));
        }
        barrier.wait();
        let mut primary = None;
        for caller in callers {
            if let Admission::Primary(guard) = caller.join().unwrap() {
                assert!(primary.replace(guard).is_none());
            }
        }
        primary.expect("one primary").finish().await.unwrap();
        assert_eq!(probe_names(&custody, &show), Ok(()));
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn corroboration_consumes_the_same_secondary_deadline() {
        let id = uuid::Uuid::new_v4();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let Admission::Primary(mut guard) = claim_names(&custody, &show) else {
            panic!("primary claim");
        };
        let called = Arc::new(AtomicBool::new(false));
        let observed = called.clone();
        assert!(guard.set_show_dispatcher(move |request| {
            observed.store(true, Ordering::SeqCst);
            request.run(|| true);
        }));
        let start = Instant::now();
        let result = claim_names_after_corroboration(&custody, &show, || {
            std::thread::sleep(Duration::from_millis(5_100))
        });
        assert!(matches!(
            result,
            Admission::Unproven(Failure::ShowUnconfirmed)
        ));
        assert!(start.elapsed() < Duration::from_secs(7));
        assert!(!called.load(Ordering::SeqCst));
        guard.finish().await.unwrap();
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn queued_native_request_waits_for_callback_and_returns_correlated_result() {
        for shown in [true, false] {
            let id = uuid::Uuid::new_v4();
            let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
            let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
            let Admission::Primary(mut guard) = claim_names(&custody, &show) else {
                panic!("primary claim");
            };
            let (setup_tx, setup_rx) = std::sync::mpsc::channel();
            guard.lifecycle.observe_setup_wait(setup_tx);
            let client = native::connect(&show).unwrap();
            let request = wire::Request {
                nonce: [8; 16],
                expires_at: native::tick() + 2_000,
            };
            native::write_message(client.as_raw_handle(), &request.encode()).unwrap();
            setup_rx.recv_timeout(Duration::from_secs(1)).unwrap();
            assert_eq!(
                native::read_message(client.as_raw_handle(), 23).unwrap(),
                None
            );
            let (sender, receiver) = std::sync::mpsc::channel();
            assert!(guard.set_show_dispatcher(move |request| {
                sender.send(request).unwrap();
            }));
            let queued = receiver.recv_timeout(Duration::from_secs(1)).unwrap();
            assert_eq!(
                native::read_message(client.as_raw_handle(), 23).unwrap(),
                None
            );
            queued.run(|| shown);
            let deadline = Instant::now() + Duration::from_secs(1);
            let bytes = loop {
                match native::read_message(client.as_raw_handle(), 23).unwrap() {
                    Some(bytes) => break bytes,
                    None => {
                        assert!(Instant::now() < deadline);
                        std::thread::sleep(POLL);
                    }
                }
            };
            assert_eq!(
                wire::Reply::decode(&bytes, &request.nonce).unwrap().shown,
                shown
            );
            drop(client);
            guard.finish().await.unwrap();
        }
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn true_callback_fenced_before_commit_sends_no_positive_frame() {
        let id = uuid::Uuid::new_v4();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let Admission::Primary(mut guard) = claim_names(&custody, &show) else {
            panic!("primary claim");
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        assert!(guard.set_show_dispatcher(move |request| {
            sender.send(request).unwrap();
        }));
        let client = native::connect(&show).unwrap();
        let request = wire::Request {
            nonce: [2; 16],
            expires_at: native::tick() + 2_000,
        };
        native::write_message(client.as_raw_handle(), &request.encode()).unwrap();
        let queued = receiver.recv_timeout(Duration::from_secs(1)).unwrap();
        queued.run(|| {
            guard.fence();
            true
        });
        guard.finish().await.unwrap();
        assert!(native::read_message(client.as_raw_handle(), 23).is_err());
    }
    #[test]
    fn worker_detected_native_extra_is_sticky_before_callback() {
        for extra in [Vec::new(), vec![7]] {
            let name = format!(
                r"\\.\pipe\kiki-frontend-extra-test-{}",
                uuid::Uuid::new_v4()
            );
            let pipe = Arc::new(native::Pipe::show(&name, true).unwrap());
            let client = native::connect(&name).unwrap();
            assert!(pipe.accept().unwrap());
            let life = lifecycle::Lifecycle::new();
            let weak = Arc::downgrade(&pipe);
            let (reservation, request, _reply) = life
                .reserve(
                    native::tick() + 1_000,
                    Arc::new(move || weak.upgrade().is_some_and(|p| p.connected())),
                )
                .unwrap();
            native::write_message(client.as_raw_handle(), &extra).unwrap();
            assert!(!reservation.observe(|| pipe.connected()));
            assert!(
                pipe.connected(),
                "the destructive read consumed the extra record"
            );
            request.run(|| panic!("worker-detected extra record was masked"));
            pipe.disconnect().unwrap();
        }
    }
    #[test]
    fn fenced_unpolled_listener_disconnects_existing_client() {
        let id = uuid::Uuid::new_v4();
        let custody_name = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show_name = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let custody = Arc::new(native::Pipe::claim(&custody_name).unwrap());
        let listener = native::Pipe::show(&show_name, true).unwrap();
        let client = native::connect(&show_name).unwrap();
        assert!(serve(
            custody,
            listener,
            show_name.clone(),
            Arc::new(AtomicBool::new(true)),
            lifecycle::Lifecycle::new(),
            Arc::new(Mutex::new(None))
        ));
        assert!(native::read_message(client.as_raw_handle(), 23).is_err());
        assert!(native::Pipe::show(&show_name, true).is_ok());
    }
    #[test]
    fn running_show_cannot_reply_after_earlier_setup_cutoff() {
        let name = format!(
            r"\\.\pipe\kiki-frontend-cutoff-test-{}",
            uuid::Uuid::new_v4()
        );
        let server = Arc::new(native::Pipe::show(&name, true).unwrap());
        let client = native::connect(&name).unwrap();
        assert!(server.accept().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let life = lifecycle::Lifecycle::new();
        let (queued_tx, queued_rx) = std::sync::mpsc::channel();
        let dispatcher: Dispatch = Arc::new(move |request| {
            queued_tx.send(request).unwrap();
        });
        let dispatch = Arc::new(Mutex::new(Some(dispatcher)));
        let cutoff = native::tick() + 300;
        let wire_expiry = native::tick() + 1_500;
        let request = wire::Request {
            nonce: [7; 16],
            expires_at: wire_expiry,
        };
        native::write_message(client.as_raw_handle(), &request.encode()).unwrap();
        let worker =
            std::thread::spawn(move || handle_show_until(server, &stop, &life, &dispatch, cutoff));
        let queued = queued_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let callback = std::thread::spawn(move || {
            queued.run(|| {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                true
            })
        });
        started_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let disconnected = loop {
            match native::read_message(client.as_raw_handle(), 23) {
                Err(_) => break true,
                Ok(Some(_)) => panic!("reply after the effective cutoff"),
                Ok(None) if native::tick() < wire_expiry => std::thread::sleep(POLL),
                Ok(None) => break false,
            }
        };
        assert!(
            disconnected && native::tick() < wire_expiry,
            "disconnect must precede the later wire expiry"
        );
        release_tx.send(()).unwrap();
        callback.join().unwrap();
        assert!(worker.join().unwrap());
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn committed_reply_survives_fence_until_client_reads() {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn PeekNamedPipe(
                pipe: *mut std::ffi::c_void,
                buffer: *mut std::ffi::c_void,
                size: u32,
                read: *mut u32,
                available: *mut u32,
                left: *mut u32,
            ) -> i32;
        }
        let id = uuid::Uuid::new_v4();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let Admission::Primary(mut guard) = claim_names(&custody, &show) else {
            panic!("primary claim");
        };
        assert!(guard.set_show_dispatcher(|request| request.run(|| true)));
        let client = native::connect(&show).unwrap();
        let request = wire::Request {
            nonce: [11; 16],
            expires_at: native::tick() + 2_000,
        };
        native::write_message(client.as_raw_handle(), &request.encode()).unwrap();
        let mut available = 0;
        while available == 0 && native::tick() < request.expires_at {
            // SAFETY: only this test observes its live connected client; no bytes are consumed.
            assert_ne!(
                unsafe {
                    PeekNamedPipe(
                        client.as_raw_handle(),
                        std::ptr::null_mut(),
                        0,
                        std::ptr::null_mut(),
                        &mut available,
                        std::ptr::null_mut(),
                    )
                },
                0
            );
            if available == 0 {
                tokio::time::sleep(POLL).await;
            }
        }
        assert_eq!(available, 23);
        guard.fence();
        let finish = tokio::spawn(guard.finish());
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !finish.is_finished(),
            "committed reply must drain after fence"
        );
        let bytes = native::read_message(client.as_raw_handle(), 23)
            .unwrap()
            .unwrap();
        assert!(wire::Reply::decode(&bytes, &request.nonce).unwrap().shown);
        drop(client);
        finish.await.unwrap().unwrap();
    }
    #[test]
    fn owned_custody_validation_failure_disconnects_without_touching_foreign_show() {
        let id = uuid::Uuid::new_v4();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let foreign = native::Pipe::claim(&show).unwrap();
        let mut client = None;
        let result = claim_names_with_custody(
            &custody,
            &show,
            || panic!("must not attempt secondary"),
            |name| {
                native::Pipe::claim_failing_validation(name, || {
                    client = Some(native::connect(name).unwrap());
                })
            },
        );
        assert!(matches!(result, Admission::Unproven(Failure::Custody)));
        let client = client.unwrap();
        assert!(native::read_message(client.as_raw_handle(), 23).is_err());
        assert!(native::Pipe::claim(&custody).is_ok());
        drop(client);
        assert!(native::Pipe::claim(&show).is_err());
        drop(foreign);
        assert_eq!(probe_names(&custody, &show), Ok(()));
    }
    #[test]
    fn failed_worker_spawn_disconnects_attached_unpolled_client() {
        let id = uuid::Uuid::new_v4();
        let custody_name = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show_name = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let custody = Arc::new(native::Pipe::claim(&custody_name).unwrap());
        let show = native::Pipe::show(&show_name, true).unwrap();
        let mut client = None;
        let result = start_worker(
            custody,
            show,
            &show_name,
            Arc::new(AtomicBool::new(false)),
            lifecycle::Lifecycle::new(),
            Arc::new(Mutex::new(None)),
            |work| {
                client = Some(native::connect(&show_name).unwrap());
                drop(work);
                Err(std::io::Error::other("injected spawn failure"))
            },
        );
        assert!(matches!(result, Err(Failure::Custody)));
        let client = client.unwrap();
        assert!(native::read_message(client.as_raw_handle(), 23).is_err());
        assert_eq!(probe_names(&custody_name, &show_name), Ok(()));
    }
    #[test]
    fn post_create_validation_failure_rolls_back_owned_show_under_custody() {
        let id = uuid::Uuid::new_v4();
        let custody_name = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show_name = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let custody = Arc::new(native::Pipe::claim(&custody_name).unwrap());
        let Err(native::NativeError::Owned(show)) =
            native::Pipe::show_failing_validation(&show_name)
        else {
            panic!("owned validation failure");
        };
        assert_eq!(
            rollback_owned_show(custody, &show_name, show),
            Failure::Namespace
        );
        assert_eq!(probe_names(&custody_name, &show_name), Ok(()));
    }
    #[test]
    fn offline_probe_refuses_owned_custody_and_foreign_show() {
        let id = uuid::Uuid::new_v4();
        let custody = format!(r"\\.\pipe\kiki-frontend-test-custody-{id}");
        let show = format!(r"\\.\pipe\kiki-frontend-test-show-{id}");
        let owner = native::Pipe::claim(&custody).unwrap();
        assert_eq!(probe_names(&custody, &show), Err(Failure::Custody));
        drop(owner);
        let foreign = native::Pipe::claim(&show).unwrap();
        assert_eq!(probe_names(&custody, &show), Err(Failure::Namespace));
        assert!(matches!(
            claim_names(&custody, &show),
            Admission::Unproven(Failure::Namespace)
        ));
        assert!(native::Pipe::claim(&custody).is_ok());
        assert!(native::Pipe::claim(&show).is_err());
        drop(foreign);
        assert_eq!(probe_names(&custody, &show), Ok(()));
    }
}
mod lifecycle;

use super::{FrontendActivationAdmission as Admission, FrontendActivationFailure as Failure};
pub use lifecycle::ShowRequest;
use parking_lot::Mutex;
use std::{
    os::windows::io::AsRawHandle,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
type Dispatch = Arc<dyn Fn(ShowRequest) + Send + Sync>;
const ATTEMPT_MS: u64 = 5_000;
const POLL: Duration = Duration::from_millis(5);

pub struct FrontendInstanceGuard {
    custody: Option<Arc<native::Pipe>>,
    show_name: String,
    stop: Arc<AtomicBool>,
    lifecycle: Arc<lifecycle::Lifecycle>,
    dispatch: Arc<Mutex<Option<Dispatch>>>,
    worker: Option<std::thread::JoinHandle<bool>>,
}
impl FrontendInstanceGuard {
    pub fn set_show_dispatcher(
        &mut self,
        dispatch: impl Fn(ShowRequest) + Send + Sync + 'static,
    ) -> bool {
        let mut slot = self.dispatch.lock();
        if self.stop.load(Ordering::SeqCst) || slot.is_some() {
            return false;
        }
        *slot = Some(Arc::new(dispatch));
        true
    }
    pub fn fence(&self) {
        self.lifecycle.fence();
        self.stop.store(true, Ordering::SeqCst);
    }
    pub async fn finish(mut self) -> Result<(), Failure> {
        self.fence();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let worker = self.worker.take().ok_or(Failure::CleanupUnconfirmed)?;
        let joined =
            tokio::time::timeout_at(deadline, tokio::task::spawn_blocking(move || worker.join()))
                .await
                .map_err(|_| Failure::CleanupUnconfirmed)?
                .map_err(|_| Failure::CleanupUnconfirmed)?;
        if !matches!(joined, Ok(true)) {
            return Err(Failure::CleanupUnconfirmed);
        }
        tokio::time::timeout_at(deadline, self.lifecycle.wait_idle())
            .await
            .map_err(|_| Failure::CleanupUnconfirmed)?;
        if !confirm_retired(&self.show_name) {
            return Err(Failure::CleanupUnconfirmed);
        }
        self.custody.take();
        Ok(())
    }
}
impl Drop for FrontendInstanceGuard {
    fn drop(&mut self) {
        self.fence();
        // An unconfirmed exit retains custody until the operating system reaps us.
        if let Some(custody) = self.custody.take() {
            std::mem::forget(custody);
        }
    }
}

pub async fn recover_stale() -> Result<(), Failure> {
    let (custody, show) = native::names().map_err(|_| Failure::Namespace)?;
    probe_names(&custody, &show)
}

pub async fn claim_or_notify() -> Admission {
    let Ok((custody, show)) = native::names() else {
        return Admission::Unproven(Failure::Namespace);
    };
    tokio::task::spawn_blocking(move || claim_names(&custody, &show))
        .await
        .unwrap_or(Admission::Unproven(Failure::Custody))
}
fn claim_names(custody_name: &str, show_name: &str) -> Admission {
    claim_names_after_corroboration(custody_name, show_name, || {})
}
fn claim_names_after_corroboration(
    custody_name: &str,
    show_name: &str,
    after: impl FnOnce(),
) -> Admission {
    claim_names_with_custody(custody_name, show_name, after, native::Pipe::claim)
}
fn claim_names_with_custody(
    custody_name: &str,
    show_name: &str,
    after: impl FnOnce(),
    claim: impl FnOnce(&str) -> Result<native::Pipe, native::NativeError>,
) -> Admission {
    let deadline = native::tick().saturating_add(ATTEMPT_MS);
    let custody = match claim(custody_name) {
        Ok(pipe) => Arc::new(pipe),
        Err(native::NativeError::Io(error)) if matches!(error.raw_os_error(), Some(5 | 231)) => {
            // The native name is corroborated without connecting or authenticating;
            // Show still performs connected-handle and live-peer authorization.
            if !native::wait_custody(custody_name, deadline) {
                return Admission::Unproven(Failure::Custody);
            }
            after();
            return if notify_until(show_name, deadline) {
                Admission::ActivatedExisting
            } else {
                Admission::Unproven(Failure::ShowUnconfirmed)
            };
        }
        Err(native::NativeError::Owned(pipe)) => {
            // This attempt owns the exact custody handle; no secondary probe is valid.
            if pipe.disconnect().is_err() {
                std::mem::forget(pipe);
                return Admission::Unproven(Failure::CleanupUnconfirmed);
            }
            drop(pipe);
            return Admission::Unproven(Failure::Custody);
        }
        Err(_) => return Admission::Unproven(Failure::Custody),
    };
    let show = match native::Pipe::show(show_name, true) {
        Ok(show) => show,
        Err(native::NativeError::Owned(pipe)) => {
            return Admission::Unproven(rollback_owned_show(custody, show_name, pipe));
        }
        Err(_) => return Admission::Unproven(Failure::Namespace),
    };
    let lifecycle = lifecycle::Lifecycle::new();
    let stop = Arc::new(AtomicBool::new(false));
    let dispatch = Arc::new(Mutex::new(None));
    let worker = match start_worker(
        custody.clone(),
        show,
        show_name,
        stop.clone(),
        lifecycle.clone(),
        dispatch.clone(),
        |work| {
            std::thread::Builder::new()
                .name("frontend-activation".into())
                .spawn(work)
        },
    ) {
        Ok(worker) => worker,
        Err(failure) => return Admission::Unproven(failure),
    };
    Admission::Primary(FrontendInstanceGuard {
        custody: Some(custody),
        show_name: show_name.to_owned(),
        stop,
        lifecycle,
        dispatch,
        worker: Some(worker),
    })
}
fn start_worker(
    custody: Arc<native::Pipe>,
    show: native::Pipe,
    name: &str,
    stop: Arc<AtomicBool>,
    lifecycle: Arc<lifecycle::Lifecycle>,
    dispatch: Arc<Mutex<Option<Dispatch>>>,
    spawn: impl FnOnce(
        Box<dyn FnOnce() -> bool + Send>,
    ) -> std::io::Result<std::thread::JoinHandle<bool>>,
) -> Result<std::thread::JoinHandle<bool>, Failure> {
    // The caller retains the single listener slot until the worker takes it.
    let slot = Arc::new(Mutex::new(Some(show)));
    let worker_slot = slot.clone();
    let worker_custody = custody.clone();
    let name_owned = name.to_owned();
    let work = Box::new(move || {
        let show = worker_slot
            .lock()
            .take()
            .expect("worker listener ownership");
        serve(worker_custody, show, name_owned, stop, lifecycle, dispatch)
    });
    match spawn(work) {
        Ok(worker) => Ok(worker),
        Err(_) => {
            let show = slot.lock().take().expect("failed spawn retains listener");
            let failure = rollback_owned_show(custody, name, show);
            Err(if failure == Failure::Namespace {
                Failure::Custody
            } else {
                failure
            })
        }
    }
}
fn confirm_retired(name: &str) -> bool {
    match native::Pipe::claim(name) {
        Ok(probe) => {
            let clean = probe.disconnect().is_ok();
            drop(probe);
            clean
        }
        Err(native::NativeError::Owned(probe)) => {
            let _ = probe.disconnect();
            drop(probe);
            false
        }
        Err(_) => false,
    }
}
fn rollback_owned_show(custody: Arc<native::Pipe>, name: &str, pipe: native::Pipe) -> Failure {
    let disconnected = pipe.disconnect().is_ok();
    drop(pipe);
    if !disconnected || !confirm_retired(name) {
        std::mem::forget(custody);
        Failure::CleanupUnconfirmed
    } else {
        Failure::Namespace
    }
}
fn notify(name: &str) -> bool {
    notify_until(name, native::tick().saturating_add(ATTEMPT_MS))
}
fn notify_until(name: &str, deadline: u64) -> bool {
    let client = loop {
        if native::tick() >= deadline {
            return false;
        }
        match native::connect(name) {
            Ok(client) => break client,
            Err(native::NativeError::Io(error))
                if matches!(error.raw_os_error(), Some(2 | 3 | 231))
                    && native::tick() < deadline =>
            {
                std::thread::sleep(POLL)
            }
            Err(_) => return false,
        }
    };
    let nonce = *uuid::Uuid::new_v4().as_bytes();
    let request = wire::Request {
        nonce,
        expires_at: deadline,
    };
    if native::tick() >= deadline
        || native::write_message(client.as_raw_handle(), &request.encode()).is_err()
    {
        return false;
    }
    while native::tick() < deadline {
        match native::read_message(client.as_raw_handle(), 23) {
            Ok(Some(bytes)) => {
                return native::tick() < deadline
                    && matches!(native::read_message(client.as_raw_handle(), 0), Ok(None))
                    && wire::Reply::decode(&bytes, &nonce).is_some_and(|r| r.shown)
                    && native::tick() < deadline;
            }
            Ok(None) => std::thread::sleep(POLL),
            Err(_) => return false,
        }
    }
    false
}
fn serve(
    _custody: Arc<native::Pipe>,
    listener: native::Pipe,
    name: String,
    stop: Arc<AtomicBool>,
    lifecycle: Arc<lifecycle::Lifecycle>,
    dispatch: Arc<Mutex<Option<Dispatch>>>,
) -> bool {
    let mut listener = Some(listener);
    let mut clean = true;
    while !stop.load(Ordering::SeqCst) {
        match listener.as_ref().expect("listener owned").accept() {
            Ok(false) => std::thread::sleep(POLL),
            accepted => {
                // Transfer ownership before any fallible listener renewal.
                let instance = listener.take().expect("listener owned");
                match native::Pipe::show(&name, false) {
                    Ok(next) => listener = Some(next),
                    Err(native::NativeError::Owned(next)) => {
                        let _ = next.disconnect();
                        let _ = instance.disconnect();
                        clean = false;
                        break;
                    }
                    Err(_) => {
                        let _ = instance.disconnect();
                        clean = false;
                        break;
                    }
                }
                if accepted.is_ok() {
                    if !handle_show(Arc::new(instance), &stop, &lifecycle, &dispatch) {
                        clean = false;
                        break;
                    }
                } else if instance.disconnect().is_err() {
                    clean = false;
                    break;
                }
            }
        }
    }
    // A client can have opened this exact listener without our polling it.
    if let Some(listener) = listener {
        clean &= listener.disconnect().is_ok();
        drop(listener);
    }
    clean
}
fn handle_show(
    pipe: Arc<native::Pipe>,
    stop: &AtomicBool,
    lifecycle: &Arc<lifecycle::Lifecycle>,
    dispatch: &Arc<Mutex<Option<Dispatch>>>,
) -> bool {
    handle_show_until(
        pipe,
        stop,
        lifecycle,
        dispatch,
        native::tick().saturating_add(ATTEMPT_MS),
    )
}
fn handle_show_until(
    pipe: Arc<native::Pipe>,
    stop: &AtomicBool,
    lifecycle: &Arc<lifecycle::Lifecycle>,
    dispatch: &Arc<Mutex<Option<Dispatch>>>,
    setup_deadline: u64,
) -> bool {
    let request = loop {
        if stop.load(Ordering::SeqCst) || native::tick() >= setup_deadline {
            return pipe.disconnect().is_ok();
        }
        match pipe.read(30) {
            Ok(Some(bytes)) => break wire::Request::decode(&bytes, native::tick(), ATTEMPT_MS),
            Ok(None) => std::thread::sleep(POLL),
            Err(_) => {
                return pipe.disconnect().is_ok();
            }
        }
    };
    let Some(request) = request else {
        return pipe.disconnect().is_ok();
    };
    let dispatcher = loop {
        if stop.load(Ordering::SeqCst)
            || native::tick() >= request.expires_at.min(setup_deadline)
            || !pipe.connected()
        {
            return pipe.disconnect().is_ok();
        }
        if let Some(dispatcher) = dispatch.lock().clone() {
            break dispatcher;
        }
        lifecycle.signal_setup_wait();
        std::thread::sleep(POLL);
    };
    if !matches!(pipe.read(0), Ok(None)) {
        return pipe.disconnect().is_ok();
    }
    let evidence_pipe = Arc::downgrade(&pipe);
    let cutoff = request.expires_at.min(setup_deadline);
    let evidence = Arc::new(move || {
        native::tick() < cutoff
            && evidence_pipe.upgrade().is_some_and(|pipe| pipe.connected())
            && native::tick() < cutoff
    });
    let Some((reservation, show, mut reply)) = lifecycle.reserve(cutoff, evidence) else {
        return pipe.disconnect().is_ok();
    };
    if native::tick() >= cutoff {
        return pipe.disconnect().is_ok();
    }
    dispatcher(show);
    let result = loop {
        if stop.load(Ordering::SeqCst)
            || native::tick() >= cutoff
            || !reservation.observe(|| pipe.connected())
        {
            break None;
        }
        match reply.try_recv() {
            Ok(shown) => break Some(shown),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => std::thread::sleep(POLL),
            Err(_) => break None,
        }
    };
    drop(reservation);
    if let Some(shown) = result {
        let reply = wire::Reply {
            nonce: request.nonce,
            shown,
        }
        .encode();
        if lifecycle.commit(|| {
            native::tick() < cutoff
                && pipe.connected()
                && native::tick() < cutoff
                && pipe.write(&reply).is_ok()
        }) {
            while native::tick() < cutoff && pipe.connected() {
                std::thread::sleep(POLL);
            }
        }
    }
    pipe.disconnect().is_ok()
}
