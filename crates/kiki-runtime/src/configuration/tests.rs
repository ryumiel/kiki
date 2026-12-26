use super::{test_fixture::storage_test_directory, *};

#[test]
fn vr_preview_requires_the_complete_known_draft_tree() {
    let mut value = serde_json::to_value(VrSettingsCompat::default()).unwrap();
    value["cylinder_vertical_offset_m"] = serde_json::json!(f64::from(1.2_f32));
    value["comms_card"]["width_m"] = serde_json::json!(9.0);
    assert!(validate_vr_preview_draft(&value).is_ok());

    for (path, invalid) in [
        ("/cylinder_vertical_offset_m", serde_json::json!(1.20000001)),
        ("/cylinder_radius_m", serde_json::json!(0.4999999999)),
        ("/style_overrides/comms_font_size", serde_json::json!(1e100)),
        ("/subtitle/max_stack", serde_json::json!(0)),
        ("/comms_card/depth_m", serde_json::json!(0)),
        ("/checklist/slice_count", serde_json::json!(65)),
        ("/earcons", serde_json::json!([true, 1])),
    ] {
        let mut draft = value.clone();
        *draft.pointer_mut(path).unwrap() = invalid;
        assert!(validate_vr_preview_draft(&draft).is_err(), "{path}");
    }

    for path in [
        "",
        "/style_overrides",
        "/subtitle",
        "/earcons",
        "/accessibility",
    ] {
        let mut draft = value.clone();
        draft
            .pointer_mut(path)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("unknown".into(), serde_json::json!(true));
        assert!(validate_vr_preview_draft(&draft).is_err(), "{path}");
    }

    value["style_overrides"]
        .as_object_mut()
        .unwrap()
        .remove("padding_px");
    assert!(validate_vr_preview_draft(&value).is_err());
}

#[cfg(windows)]
fn windows_paths(root: std::path::PathBuf) -> kiki_core::paths::AppPaths {
    use kiki_core::paths::{AppMode, AppPaths};
    AppPaths {
        config: root.join("config"),
        frontend_settings_root: root.join("frontend"),
        logs: root.join("logs"),
        dcs_backups: root.join("dcs-backups"),
        dcs_patcher: root.join("dcs-patcher"),
        runtime: root.join("runtime"),
        sessions: root.join("sessions"),
        mode: AppMode::Custom(root.clone()),
        root,
    }
}

#[cfg(windows)]
#[test]
fn migration_interrupted_child() {
    let Some(root) = std::env::var_os("KIKI_MIGRATION_CHILD_ROOT") else {
        return;
    };
    let paths = windows_paths(root.into());
    let (owner, _) = ConfigurationOwner::open_integration(&paths).unwrap();
    *owner.after_migration_retention.lock() = Some(Box::new(move || {
        std::fs::write(paths.root.join("ready"), b"ready").unwrap();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }));
    owner.prepare_migration();
}

#[cfg(windows)]
#[test]
fn killed_guarded_migration_retries_retained_original() {
    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let temp = storage_test_directory();
    let paths = windows_paths(temp.path().join("Kiki"));
    crate::application::integration::windows_tests::fixture::dir(&paths.root);
    crate::application::integration::windows_tests::fixture::dir(&paths.config);
    let original = serde_json::to_vec(&legacy_fixture()).unwrap();
    crate::application::integration::windows_tests::fixture::write(
        &paths.config.join("settings.json"),
        &original,
    );
    crate::application::identity::run_stopped_identity_action(
        &paths,
        crate::application::identity::IdentityAction::InitializeLegacy,
    )
    .unwrap();
    let mut child = ChildGuard(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "configuration::tests::migration_interrupted_child",
            ])
            .env("KIKI_MIGRATION_CHILD_ROOT", &paths.root)
            .spawn()
            .unwrap(),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while !paths.root.join("ready").exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "child readiness timed out"
        );
        assert!(child.0.try_wait().unwrap().is_none(), "child exited early");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    assert_eq!(
        std::fs::read(paths.config.join("settings.json")).unwrap(),
        original
    );
    assert_eq!(
        std::fs::read(paths.config.join("settings.legacy-recovery.json")).unwrap(),
        original
    );
    let (owner, _) = ConfigurationOwner::open_integration(&paths).unwrap();
    let report = owner.prepare_migration();
    assert_eq!(report.resources[0].status, "migrated");
    assert_eq!(report.resources[0].durability_confirmed, Some(true));
    assert_ne!(
        std::fs::read(paths.config.join("settings.json")).unwrap(),
        original
    );
    assert_eq!(
        std::fs::read(paths.config.join("settings.legacy-recovery.json")).unwrap(),
        original
    );
}

#[cfg(windows)]
#[test]
fn guarded_windows_orphan_and_invalid_authority_preserve_repair_evidence() {
    for authority in [None, Some(b"{broken".as_slice())] {
        let temp = storage_test_directory();
        let paths = windows_paths(temp.path().join("Kiki"));
        crate::application::integration::windows_tests::fixture::dir(&paths.root);
        crate::application::integration::windows_tests::fixture::dir(&paths.config);
        let original = serde_json::to_vec(&legacy_fixture()).unwrap();
        let recovery = paths.config.join("settings.legacy-recovery.json");
        let current = paths.config.join("settings.json");
        crate::application::integration::windows_tests::fixture::write(&recovery, &original);
        if let Some(bytes) = authority {
            crate::application::integration::windows_tests::fixture::write(&current, bytes);
        }
        crate::application::identity::run_stopped_identity_action(
            &paths,
            crate::application::identity::IdentityAction::InitializeLegacy,
        )
        .unwrap();
        let (owner, _) = ConfigurationOwner::open_integration(&paths).unwrap();
        let report = owner.prepare_migration();
        let item = &report.resources[0];
        assert_eq!(item.status, "blocked");
        assert_eq!(item.code.as_deref(), Some("recovery_required"));
        assert_eq!(
            item.recovery_location.as_deref(),
            Some("config/settings.legacy-recovery.json")
        );
        assert_eq!(std::fs::read(&recovery).unwrap(), original);
        match authority {
            Some(bytes) => assert_eq!(std::fs::read(&current).unwrap(), bytes),
            None => assert!(!current.exists()),
        }
    }
}

#[cfg(windows)]
#[test]
fn guarded_windows_migration_retains_and_reconfirms_without_replay() {
    use kiki_core::paths::{AppMode, AppPaths};
    let temp = storage_test_directory();
    let root = temp.path().join("Kiki");
    let paths = AppPaths {
        config: root.join("config"),
        frontend_settings_root: root.join("frontend"),
        logs: root.join("logs"),
        dcs_backups: root.join("dcs-backups"),
        dcs_patcher: root.join("dcs-patcher"),
        runtime: root.join("runtime"),
        sessions: root.join("sessions"),
        mode: AppMode::Custom(root.clone()),
        root: root.clone(),
    };
    crate::application::integration::windows_tests::fixture::dir(&root);
    crate::application::integration::windows_tests::fixture::dir(&root.join("config"));
    crate::application::integration::windows_tests::fixture::dir(&root.join("aircraft"));
    crate::application::integration::windows_tests::fixture::dir(&root.join("aircraft/F-14"));
    let old = br#"{ "version":2,"audio":{"input_volume":0.6,"output_volume":0.8,"agent_volume":0.7},"ptt":{"enabled":true,"bindings":{"Radio1":{"device_name":"stick","button_code":4,"display_name":"trigger"}}},"dcs":{"auto_detect":false},"services":{"auto_start":false,"start_on_boot":true} }"#;
    let aircraft = br#"{"TX1":{"device_name":"stick","button_code":1,"display_name":"trigger"}}"#;
    crate::application::identity::run_stopped_identity_action(
        &paths,
        crate::application::identity::IdentityAction::InitializeLegacy,
    )
    .unwrap();
    let (owner, _) = ConfigurationOwner::open_integration(&paths).unwrap();
    crate::application::integration::windows_tests::fixture::write(
        &root.join("config/settings.json"),
        old,
    );
    crate::application::integration::windows_tests::fixture::write(
        &root.join("aircraft/F-14/ptt-bindings.json"),
        aircraft,
    );
    let environment = b"CORE_HTTP_PORT=7201\nCORE_WS_PORT=7202\n";
    crate::application::integration::windows_tests::fixture::write(
        &root.join("config/.env"),
        environment,
    );
    let stale = owner
        .read(ConfigurationResource::AircraftBindings {
            resource_key: "F-14".into(),
        })
        .unwrap();
    let report = owner.prepare_migration();
    assert_eq!(report.resources[0].status, "migrated");
    assert_eq!(report.resources[0].durability_confirmed, Some(true));
    assert!(report.resources[0].ptt_rebind_required);
    let aircraft_report = report.resources.iter().find(|r| matches!(&r.resource, ConfigurationResource::AircraftBindings { resource_key } if resource_key == "F-14")).unwrap();
    assert_eq!(
        aircraft_report.status, "migrated",
        "{:?}",
        aircraft_report.code
    );
    assert_eq!(aircraft_report.durability_confirmed, Some(true));
    let aircraft_installed = std::fs::read(root.join("aircraft/F-14/ptt-bindings.json")).unwrap();
    let aircraft_generation = serde_json::from_slice::<Value>(&aircraft_installed).unwrap()
        ["_kiki_configuration"]["generation"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        aircraft_report.generation.as_deref(),
        Some(aircraft_generation.as_str())
    );
    assert_eq!(
        std::fs::read(root.join("config/settings.legacy-recovery.json")).unwrap(),
        old
    );
    assert_eq!(
        std::fs::read(root.join("aircraft/F-14/ptt-bindings.legacy-recovery.json")).unwrap(),
        aircraft
    );
    let installed = std::fs::read(root.join("config/settings.json")).unwrap();
    let rejected = owner.update(ConfigurationUpdate {
        resource: stale.resource,
        expected_revision: stale.revision,
        document: stale.document,
    });
    assert_eq!(rejected.error.unwrap().code, "stale_revision");
    drop(owner);
    let (owner, _) = ConfigurationOwner::open_integration(&paths).unwrap();
    let retry = owner.prepare_migration();
    assert_eq!(retry.resources[0].status, "unchanged");
    assert!(retry.resources[0].ptt_rebind_required);
    let aircraft_retry = retry.resources.iter().find(|r| matches!(&r.resource, ConfigurationResource::AircraftBindings { resource_key } if resource_key == "F-14")).unwrap();
    assert_eq!(aircraft_retry.status, "unchanged");
    assert_eq!(
        std::fs::read(root.join("aircraft/F-14/ptt-bindings.json")).unwrap(),
        aircraft_installed
    );
    assert_eq!(
        std::fs::read(root.join("aircraft/F-14/ptt-bindings.legacy-recovery.json")).unwrap(),
        aircraft
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&aircraft_installed).unwrap()["_kiki_configuration"]
            ["generation"],
        aircraft_generation
    );
    assert_eq!(
        std::fs::read(root.join("config/settings.json")).unwrap(),
        installed
    );
    assert_eq!(
        std::fs::read(root.join("config/.env")).unwrap(),
        environment
    );
    let environment_entries: Vec<_> = std::fs::read_dir(root.join("config"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.to_string_lossy().starts_with(".env"))
        .collect();
    assert_eq!(environment_entries, vec![std::ffi::OsString::from(".env")]);
    let recovery = root.join("config/settings.legacy-recovery.json");
    *owner.after_consumed_recovery_read.lock() =
        Some(Box::new(move || std::fs::remove_file(recovery).unwrap()));
    let missing = owner.prepare_migration();
    assert_eq!(missing.resources[0].status, "blocked");
    assert_eq!(
        missing.resources[0].code.as_deref(),
        Some("recovery_required")
    );
    assert!(!root.join("config/settings.legacy-recovery.json").exists());
    assert_eq!(
        std::fs::read(root.join("config/settings.json")).unwrap(),
        installed
    );
}

#[test]
fn v3_inspection_and_owner_reject_raw_out_of_range_value() {
    let root = storage_test_directory();
    let root = root.path().canonicalize().unwrap();
    let config = root.join("config");
    std::fs::create_dir(&config).unwrap();
    let mut value = serde_json::to_value(Settings {
        version: 3,
        ..Settings::default()
    })
    .unwrap();
    value["audio"]["input_volume"] = serde_json::json!(1.00000001);
    let bytes = serde_json::to_vec(&value).unwrap();
    let path = config.join("settings.json");
    std::fs::write(&path, &bytes).unwrap();

    assert!(read_persisted_settings(&root).is_err());
    let owner = ConfigurationOwner::open(&root).unwrap();
    assert!(owner.read(ConfigurationResource::RuntimeSettings).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert!(owner
        .change_settings(|settings| {
            settings.audio.rio_volume = 0.5;
            Ok(())
        })
        .is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(owner.prepare_migration().resources[0].status, "blocked");
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    assert!(!config.join("settings.legacy-recovery.json").exists());
}

#[test]
fn current_global_bindings_keep_existing_admission() {
    let root = storage_test_directory();
    let config = root.path().join("config");
    std::fs::create_dir(&config).unwrap();
    let mut settings = Settings {
        version: 3,
        ..Settings::default()
    };
    settings.ptt.bindings.insert(
        PttTxSlot::TX1,
        PttBindingConfig {
            device_uuid: None,
            device_name: "joystick".into(),
            button_code: 1,
            display_name: "a".repeat(257),
        },
    );
    std::fs::write(
        config.join("settings.json"),
        serde_json::to_vec(&settings).unwrap(),
    )
    .unwrap();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    assert_eq!(owner.prepare_migration().resources[0].status, "unchanged");
    let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    assert_eq!(
        edit(&owner, &snapshot, |s| s.audio.rio_volume = 0.5).status,
        "committed"
    );
    let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    assert_eq!(
        self::settings(&snapshot).ptt.bindings[&PttTxSlot::TX1].display_name,
        settings.ptt.bindings[&PttTxSlot::TX1].display_name
    );
}

#[test]
fn invalid_authority_reports_existing_recovery_without_replay() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let resource_paths = [
        (
            ConfigurationResource::RuntimeSettings,
            "config/settings.json",
            "config/settings.legacy-recovery.json",
            serde_json::to_vec(&legacy_fixture()).unwrap(),
        ),
        (
            ConfigurationResource::AircraftBindings {
                resource_key: "F-14".into(),
            },
            "aircraft/F-14/ptt-bindings.json",
            "aircraft/F-14/ptt-bindings.legacy-recovery.json",
            b"{}".to_vec(),
        ),
    ];
    for (resource, authority_path, recovery_path, original) in resource_paths {
        let authority = root.path().join(authority_path);
        let recovery = root.path().join(recovery_path);
        std::fs::create_dir_all(authority.parent().unwrap()).unwrap();
        std::fs::write(&authority, b"{broken").unwrap();
        let find = |report: MigrationReport| {
            report
                .resources
                .into_iter()
                .find(|item| item.resource == resource)
                .unwrap()
        };

        let without_copy = find(owner.prepare_migration());
        assert_eq!(without_copy.status, "blocked");
        assert_eq!(without_copy.code.as_deref(), Some("invalid_resource"));
        assert!(without_copy.recovery_location.is_none());
        assert!(!recovery.exists());
        assert_eq!(std::fs::read(&authority).unwrap(), b"{broken");

        std::fs::write(&recovery, &original).unwrap();
        let with_copy = find(owner.prepare_migration());
        assert_eq!(with_copy.status, "blocked");
        assert_eq!(with_copy.code.as_deref(), Some("recovery_required"));
        assert_eq!(with_copy.recovery_location.as_deref(), Some(recovery_path));
        assert!(with_copy.revision.is_none());
        assert!(with_copy.generation.is_none());
        assert_eq!(std::fs::read(authority).unwrap(), b"{broken");
        assert_eq!(std::fs::read(recovery).unwrap(), original);
    }
}

#[test]
fn absent_authority_with_orphan_recovery_blocks_only_preparation() {
    let temp = storage_test_directory();
    let root = temp.path().canonicalize().unwrap();
    let owner = ConfigurationOwner::open(&root).unwrap();
    for (resource, authority_path, recovery_path, original) in [
        (
            ConfigurationResource::RuntimeSettings,
            "config/settings.json",
            "config/settings.legacy-recovery.json",
            serde_json::to_vec(&legacy_fixture()).unwrap(),
        ),
        (
            ConfigurationResource::AircraftBindings {
                resource_key: "F-14".into(),
            },
            "aircraft/F-14/ptt-bindings.json",
            "aircraft/F-14/ptt-bindings.legacy-recovery.json",
            b"{}".to_vec(),
        ),
    ] {
        let recovery = root.join(recovery_path);
        std::fs::create_dir_all(recovery.parent().unwrap()).unwrap();
        for bytes in [original.as_slice(), b"{broken"] {
            std::fs::write(&recovery, bytes).unwrap();
            let item = owner
                .prepare_migration()
                .resources
                .into_iter()
                .find(|item| item.resource == resource)
                .unwrap();
            assert_eq!(item.status, "blocked");
            assert_eq!(item.code.as_deref(), Some("recovery_required"));
            assert_eq!(item.recovery_location.as_deref(), Some(recovery_path));
            assert!(item.revision.is_none());
            assert!(owner.read(resource.clone()).unwrap().defaults);
            assert!(read_persisted_settings(&root).unwrap().1);
            assert!(!root.join(authority_path).exists());
            assert_eq!(std::fs::read(&recovery).unwrap(), bytes);
        }
    }
}

#[cfg(unix)]
#[test]
fn current_authority_reports_malformed_recovery() {
    use std::os::unix::fs::PermissionsExt;
    let root = storage_test_directory();
    let config = root.path().join("config");
    std::fs::create_dir(&config).unwrap();
    let path = config.join("settings.json");
    let recovery = config.join("settings.legacy-recovery.json");
    let bytes = serde_json::to_vec(&Settings {
        version: 3,
        ..Settings::default()
    })
    .unwrap();
    std::fs::write(&path, &bytes).unwrap();
    std::fs::write(&recovery, b"{broken").unwrap();
    std::fs::set_permissions(&recovery, std::fs::Permissions::from_mode(0o600)).unwrap();
    let owner = ConfigurationOwner::open(root.path()).unwrap();

    let report = owner.prepare_migration();
    let resource = &report.resources[0];
    assert_eq!(resource.status, "blocked");
    assert_eq!(resource.code.as_deref(), Some("recovery_required"));
    assert_eq!(
        resource.recovery_location.as_deref(),
        Some("config/settings.legacy-recovery.json")
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(std::fs::read(&recovery).unwrap(), b"{broken");

    let older = serde_json::to_vec(&legacy_fixture()).unwrap();
    std::fs::write(&recovery, &older).unwrap();
    assert_eq!(owner.prepare_migration().resources[0].status, "unchanged");
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    assert_eq!(std::fs::read(recovery).unwrap(), older);
}

#[cfg(unix)]
#[test]
fn mismatching_migration_readback_has_no_revision() {
    let root = storage_test_directory();
    std::fs::create_dir(root.path().join("config")).unwrap();
    let path = root.path().join("config/settings.json");
    std::fs::write(&path, serde_json::to_vec(&legacy_fixture()).unwrap()).unwrap();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let changed_path = path.clone();
    *owner.after_migration_replace.lock() = Some(Box::new(move || {
        let mut value: Value =
            serde_json::from_slice(&std::fs::read(&changed_path).unwrap()).unwrap();
        value["audio"]["input_volume"] = serde_json::json!(0.4);
        std::fs::write(changed_path, serde_json::to_vec(&value).unwrap()).unwrap();
    }));
    let report = owner.prepare_migration();
    let item = &report.resources[0];
    assert_eq!(item.status, "migrated");
    assert_eq!(item.code.as_deref(), Some("readback_failed"));
    assert!(item.generation.is_some());
    assert!(item.revision.is_none());
    let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    let update = edit(&owner, &snapshot, |settings| {
        settings.audio.rio_volume = 0.5
    });
    assert_eq!(update.status, "committed");
}

#[cfg(unix)]
#[test]
fn reader_waits_for_migration_observation_publication() {
    use std::sync::mpsc;
    use std::time::Duration;
    let root = storage_test_directory();
    std::fs::create_dir(root.path().join("config")).unwrap();
    std::fs::write(
        root.path().join("config/settings.json"),
        serde_json::to_vec(&legacy_fixture()).unwrap(),
    )
    .unwrap();
    let owner = Arc::new(ConfigurationOwner::open(root.path()).unwrap());
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    *owner.after_migration_replace.lock() = Some(Box::new(move || {
        entered_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    }));
    let migrating = owner.clone();
    let migration = std::thread::spawn(move || migrating.prepare_migration());
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        owner.state.try_lock().is_none(),
        "migration must hold observation lock after replacement"
    );
    let reading = owner.clone();
    let (read_tx, read_rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        read_tx
            .send(reading.read(ConfigurationResource::RuntimeSettings))
            .unwrap();
    });
    release_tx.send(()).unwrap();
    let report = migration.join().unwrap();
    let snapshot = read_rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap();
    reader.join().unwrap();
    assert_eq!(
        report.resources[0].revision.as_deref(),
        Some(snapshot.revision.as_str())
    );
}

#[cfg(unix)]
#[test]
fn committed_migration_readback_failure_has_no_fabricated_revision() {
    let root = storage_test_directory();
    std::fs::create_dir(root.path().join("config")).unwrap();
    let bytes = serde_json::to_vec(&legacy_fixture()).unwrap();
    let path = root.path().join("config/settings.json");
    std::fs::write(&path, bytes).unwrap();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    owner
        .fail_migration_readback
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let report = owner.prepare_migration();
    let item = &report.resources[0];
    assert_eq!(item.status, "migrated");
    assert_eq!(item.code.as_deref(), Some("readback_failed"));
    let installed = strict_json(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(item.generation, Some(generation(&installed).unwrap()));
    assert!(item.revision.is_none());
    assert_eq!(item.durability_confirmed, Some(true));
    assert!(item.ptt_rebind_required);
    let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    let update = edit(&owner, &snapshot, |settings| {
        settings.audio.rio_volume = 0.5
    });
    assert_eq!(update.status, "committed");
}

#[cfg(unix)]
#[test]
fn fifo_migration_is_bounded_and_independent() {
    use std::time::{Duration, Instant};
    const CHILD: &str = "KIKI_FIFO_MIGRATION_CHILD";
    if let Some(root) = std::env::var_os(CHILD) {
        let owner = ConfigurationOwner::open(Path::new(&root)).unwrap();
        let report = owner.prepare_migration();
        assert_eq!(report.resources[0].status, "blocked");
        let aircraft = report
            .resources
            .iter()
            .find(|r| {
                r.resource
                    == ConfigurationResource::AircraftBindings {
                        resource_key: "F-14".into(),
                    }
            })
            .unwrap();
        assert_eq!(aircraft.status, "migrated");
        return;
    }
    let root = storage_test_directory();
    std::fs::create_dir(root.path().join("config")).unwrap();
    let fifo = root.path().join("config/settings.json");
    assert!(std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    let aircraft = root.path().join("aircraft/F-14/ptt-bindings.json");
    std::fs::create_dir_all(aircraft.parent().unwrap()).unwrap();
    std::fs::write(
        &aircraft,
        br#"{"TX1":{"device_name":"stick","button_code":1,"display_name":"trigger"}}"#,
    )
    .unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "configuration::tests::fifo_migration_is_bounded_and_independent",
        ])
        .env(CHILD, root.path())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("FIFO migration blocked");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!root
        .path()
        .join("config/settings.legacy-recovery.json")
        .exists());
    use std::os::unix::fs::FileTypeExt;
    assert!(std::fs::symlink_metadata(fifo)
        .unwrap()
        .file_type()
        .is_fifo());
}

#[cfg(unix)]
#[test]
fn later_recovery_mismatch_preserves_earlier_commit() {
    use std::os::unix::fs::PermissionsExt;
    let root = storage_test_directory();
    let settings_path = root.path().join("config/settings.json");
    let aircraft_path = root.path().join("aircraft/F-14/ptt-bindings.json");
    std::fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
    std::fs::create_dir_all(aircraft_path.parent().unwrap()).unwrap();
    std::fs::write(
        &settings_path,
        serde_json::to_vec(&legacy_fixture()).unwrap(),
    )
    .unwrap();
    let original = br#"{"TX1":{"device_name":"stick","button_code":1,"display_name":"trigger"}}"#;
    std::fs::write(&aircraft_path, original).unwrap();
    let recovery = aircraft_path.with_file_name("ptt-bindings.legacy-recovery.json");
    std::fs::write(&recovery, b"partial").unwrap();
    std::fs::set_permissions(&recovery, std::fs::Permissions::from_mode(0o600)).unwrap();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let report = owner.prepare_migration();
    assert_eq!(report.resources[0].status, "migrated");
    let aircraft = report
        .resources
        .iter()
        .find(|r| {
            r.resource
                == ConfigurationResource::AircraftBindings {
                    resource_key: "F-14".into(),
                }
        })
        .unwrap();
    assert_eq!(aircraft.status, "blocked");
    assert_eq!(std::fs::read(aircraft_path).unwrap(), original);
    assert_eq!(std::fs::read(recovery).unwrap(), b"partial");
    assert!(owner.read(ConfigurationResource::RuntimeSettings).is_ok());
}

#[cfg(unix)]
#[test]
fn direct_channel_spellings_retain_original_and_require_rebind() {
    for channel in ["JarvisDirect", "KikiDirect"] {
        let root = storage_test_directory();
        std::fs::create_dir(root.path().join("config")).unwrap();
        let mut input = legacy_fixture();
        let binding = input["ptt"]["bindings"]
            .as_object_mut()
            .unwrap()
            .remove("Radio1")
            .unwrap();
        input["ptt"]["bindings"][channel] = binding;
        let bytes = serde_json::to_vec(&input).unwrap();
        std::fs::write(root.path().join("config/settings.json"), &bytes).unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let report = owner.prepare_migration();
        assert_eq!(report.resources[0].status, "migrated");
        assert!(report.resources[0].ptt_rebind_required);
        assert_eq!(
            std::fs::read(root.path().join("config/settings.legacy-recovery.json")).unwrap(),
            bytes
        );
        assert!(
            settings(&owner.read(ConfigurationResource::RuntimeSettings).unwrap())
                .ptt
                .bindings
                .is_empty()
        );
        drop(owner);
        let reopened = ConfigurationOwner::open(root.path()).unwrap();
        assert_eq!(
            reopened.prepare_migration().resources[0].status,
            "unchanged"
        );
    }
}

#[cfg(unix)]
#[test]
fn legacy_vr_f32_maximum_migrates_and_overflow_is_preserved() {
    let historical_max = serde_json::to_string(&f32::MAX).unwrap();
    assert_eq!(historical_max, "3.4028235e+38");
    for (number, should_migrate) in [(historical_max.as_str(), true), ("3.402824e38", false)] {
        let root = storage_test_directory();
        let path = root.path().join("config/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut value = legacy_fixture();
        value["vr"] = serde_json::json!({"subtitle":{"width_m":"NUMBER"},"style_overrides":{"padding_px":"NUMBER"}});
        let bytes = serde_json::to_string(&value)
            .unwrap()
            .replace("\"NUMBER\"", number)
            .into_bytes();
        std::fs::write(&path, &bytes).unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let report = owner.prepare_migration();
        if should_migrate {
            assert_eq!(report.resources[0].status, "migrated");
            let settings = settings(&owner.read(ConfigurationResource::RuntimeSettings).unwrap());
            assert_eq!(settings.vr.subtitle.width_m, f32::MAX);
            assert_eq!(settings.vr.style_overrides.padding_px, Some(f32::MAX));
            assert_eq!(
                std::fs::read(root.path().join("config/settings.legacy-recovery.json")).unwrap(),
                bytes
            );
        } else {
            assert_eq!(report.resources[0].status, "blocked");
            assert_eq!(std::fs::read(path).unwrap(), bytes);
            assert!(!root
                .path()
                .join("config/settings.legacy-recovery.json")
                .exists());
        }
    }
}

#[cfg(unix)]
#[test]
fn legacy_and_current_boundary_offsets_round_trip() {
    for offset in [-1.2, 1.2] {
        let root = storage_test_directory();
        let path = root.path().join("config/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut value = legacy_fixture();
        value["vr"] = serde_json::json!({"cylinder_vertical_offset_m": offset});
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        assert_eq!(owner.prepare_migration().resources[0].status, "migrated");
        let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        assert_eq!(
            settings(&snapshot).vr.cylinder_vertical_offset_m,
            offset as f32
        );
        assert_eq!(owner.prepare_migration().resources[0].status, "unchanged");
        let commit = edit(&owner, &snapshot, |s| s.audio.rio_volume = 0.5);
        assert_eq!(commit.status, "committed");
        assert_eq!(
            settings(&owner.read(ConfigurationResource::RuntimeSettings).unwrap())
                .vr
                .cylinder_vertical_offset_m,
            offset as f32
        );
    }
}

#[cfg(unix)]
#[test]
fn unconfirmed_migration_durability_reports_committed_generation_and_revision() {
    let root = storage_test_directory();
    let path = root.path().join("config/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, serde_json::to_vec(&legacy_fixture()).unwrap()).unwrap();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    owner
        .unconfirm_migration_durability
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let report = owner.prepare_migration();
    let item = &report.resources[0];
    assert_eq!(item.status, "migrated");
    assert_eq!(item.durability_confirmed, Some(false));
    assert_eq!(item.code.as_deref(), Some("durability_unconfirmed"));
    assert!(item.ptt_rebind_required);
    let stored = strict_json(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(
        item.generation.as_ref(),
        Some(&generation(&stored).unwrap())
    );
    assert_eq!(
        item.revision.as_deref(),
        Some(
            owner
                .read(ConfigurationResource::RuntimeSettings)
                .unwrap()
                .revision
                .as_str()
        )
    );
}

#[cfg(windows)]
#[test]
fn windows_audio_endpoint_settings_reopen_and_preserve_backup() {
    let resource = ConfigurationResource::RuntimeSettings;
    let mut legacy = document_value(&decode(&resource, None).unwrap().0);
    legacy["audio"]["input_device"] = serde_json::json!("Unique microphone");
    let backup = serde_json::to_vec(&legacy).unwrap();
    let (legacy_doc, _, _) = classify_settings(&backup).unwrap();
    let mut first = legacy.clone();
    first["audio"]["input_device"] = serde_json::json!({ "wasapi_endpoint_id": "{capture-id-a}" });
    let bytes = serde_json::to_vec(&first).unwrap();
    let (reopened, _, _) = classify_settings(&bytes).unwrap();
    assert_eq!(
        document_value(&reopened)["audio"]["input_device"],
        first["audio"]["input_device"]
    );
    assert_eq!(
        changed_fields(&legacy_doc, &reopened),
        ["audio.input_device"]
    );

    let mut second = first;
    second["audio"]["input_device"] = serde_json::json!({ "wasapi_endpoint_id": "{capture-id-b}" });
    let (switched, _, _) = classify_settings(&serde_json::to_vec(&second).unwrap()).unwrap();
    assert_eq!(changed_fields(&reopened, &switched), ["audio.input_device"]);

    let (restored, _) = decode(&resource, Some(&backup)).unwrap();
    assert_eq!(
        document_value(&restored)["audio"]["input_device"],
        serde_json::json!("Unique microphone")
    );
    assert!(document_value(&restored)["audio"]["output_device"].is_null());
    second["audio"]["input_device"]["wasapi_endpoint_id"] = serde_json::json!("");
    assert!(classify_settings(&serde_json::to_vec(&second).unwrap()).is_err());
}

#[test]
fn raw_legacy_numeric_bounds_and_string_values() {
    let mut value = legacy_fixture();
    value["audio"]["input_volume"] = serde_json::json!(1.0);
    value["audio"]["input_device"] = serde_json::json!("inf");
    let (doc, _, _) = classify_settings(&serde_json::to_vec(&value).unwrap()).unwrap();
    let ConfigurationDocument::RuntimeSettings(settings) = doc else {
        panic!("settings")
    };
    assert_eq!(
        settings
            .audio
            .input_device
            .as_ref()
            .map(|device| device.configured_value()),
        Some("inf")
    );
    value["audio"]["input_volume"] = serde_json::json!(1.0000000001);
    let root = storage_test_directory();
    let path = root.path().join("config/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes = serde_json::to_vec(&value).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    assert_eq!(owner.prepare_migration().resources[0].status, "blocked");
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    assert!(!root
        .path()
        .join("config/settings.legacy-recovery.json")
        .exists());
}

#[test]
fn aircraft_activation_replaces_obsolete_failed_field_results() {
    use crate::ptt::{ptt_config_to_bindings, PttHandler, PttTxSlot};
    let owner = ConfigurationOwner::fixture();
    let ptt = Arc::new(PttHandler::new());
    let applied = ptt.clone();
    owner.set_application_handler(Arc::new(move |_, document, keys| {
        let ConfigurationDocument::AircraftBindings(bindings) = document else {
            unreachable!()
        };
        let ok = applied.try_apply_bindings(ptt_config_to_bindings(bindings));
        keys.iter()
            .map(|key| FieldApplication {
                key: key.clone(),
                applied_revision: None,
                application: if ok {
                    ConfigurationApplication::Applied
                } else {
                    ConfigurationApplication::ApplyFailed
                },
            })
            .collect()
    }));
    let resource = ConfigurationResource::AircraftBindings {
        resource_key: "F-14".into(),
    };
    let initial = owner.read(resource.clone()).unwrap();
    let mut bindings = std::collections::HashMap::from([(
        PttTxSlot::TX1,
        crate::settings::PttBindingConfig {
            device_uuid: None,
            device_name: "HOTAS".into(),
            button_code: 1,
            display_name: "PTT".into(),
        },
    )]);
    let seed = owner.update(ConfigurationUpdate {
        resource: resource.clone(),
        expected_revision: initial.revision,
        document: ConfigurationDocument::AircraftBindings(bindings.clone()),
    });
    assert_eq!(seed.application, ConfigurationApplication::Applied);
    ptt.simulate_press(PttTxSlot::TX1).unwrap();
    bindings.get_mut(&PttTxSlot::TX1).unwrap().button_code = 2;
    let pending = owner.update(ConfigurationUpdate {
        resource: resource.clone(),
        expected_revision: seed.revision.unwrap(),
        document: ConfigurationDocument::AircraftBindings(bindings),
    });
    assert_eq!(pending.status, "committed");
    assert_eq!(pending.application, ConfigurationApplication::ApplyFailed);
    assert_eq!(
        ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
        1
    );
    ptt.simulate_release(PttTxSlot::TX1);
    let activated = owner.activate_ptt(resource).unwrap();
    assert_eq!(
        ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
        2
    );
    assert_eq!(activated.application, ConfigurationApplication::Applied);
    assert!(activated.fields.iter().all(|field| field.application
        == ConfigurationApplication::Applied
        && field.applied_revision == pending.revision));
}
#[test]
fn delayed_automatic_application_cannot_undo_newer_commit() {
    use crate::ptt::{ptt_config_to_bindings, PttHandler, PttTxSlot};
    let owner = ConfigurationOwner::fixture();
    let ptt = Arc::new(PttHandler::new());
    let applied = ptt.clone();
    owner.set_application_handler(Arc::new(move |_, document, keys| {
        let ConfigurationDocument::RuntimeSettings(settings) = document else {
            unreachable!()
        };
        let ok = applied.try_apply_bindings(ptt_config_to_bindings(&settings.ptt.bindings));
        keys.iter()
            .map(|key| FieldApplication {
                key: key.clone(),
                application: if ok {
                    ConfigurationApplication::Applied
                } else {
                    ConfigurationApplication::ApplyFailed
                },
                applied_revision: None,
            })
            .collect()
    }));
    let initial = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    let binding = |button_code| crate::settings::PttBindingConfig {
        device_uuid: None,
        device_name: "HOTAS".into(),
        button_code,
        display_name: "PTT".into(),
    };
    assert_eq!(
        edit(&owner, &initial, |s| {
            s.ptt.bindings.insert(PttTxSlot::TX1, binding(1));
        })
        .status,
        "committed"
    );
    let delayed = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    let newer = edit(&owner, &delayed, |s| {
        s.ptt.bindings.insert(PttTxSlot::TX1, binding(2));
    });
    assert_eq!(newer.application, ConfigurationApplication::Applied);
    // A delayed watcher activation must reobserve under owner admission.
    let activated = owner
        .activate_ptt(ConfigurationResource::RuntimeSettings)
        .unwrap();
    assert_eq!(activated.revision, newer.revision);
    assert_eq!(
        ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
        2
    );
    assert_eq!(
        owner
            .read(ConfigurationResource::RuntimeSettings)
            .unwrap()
            .revision,
        newer.revision.unwrap()
    );
    assert!(owner
        .activate_ptt(ConfigurationResource::AircraftBindings {
            resource_key: "F-14".into()
        })
        .is_err());
    assert_eq!(
        ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
        2
    );
}
fn settings(snapshot: &ConfigurationSnapshot) -> Settings {
    match &snapshot.document {
        ConfigurationDocument::RuntimeSettings(s) => (**s).clone(),
        _ => panic!("settings expected"),
    }
}
fn edit(
    owner: &ConfigurationOwner,
    snapshot: &ConfigurationSnapshot,
    change: impl FnOnce(&mut Settings),
) -> ConfigurationCommit {
    let mut settings = settings(snapshot);
    change(&mut settings);
    owner.update(ConfigurationUpdate {
        resource: snapshot.resource.clone(),
        expected_revision: snapshot.revision.clone(),
        document: ConfigurationDocument::RuntimeSettings(Box::new(settings)),
    })
}
#[cfg(unix)]
#[test]
fn preparation_retains_v2_and_never_replays_it() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let path = root.path().join("config/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let old = br#"{ "version":2,"audio":{"input_volume":0.6,"output_volume":0.8,"agent_volume":0.7},"ptt":{"enabled":true,"bindings":{"Radio1":{"device_name":"stick","button_code":4,"display_name":"trigger"}}},"dcs":{"auto_detect":false},"services":{"auto_start":false,"start_on_boot":true} }"#;
    std::fs::write(&path, old).unwrap();
    let report = owner.prepare_migration();
    let item = report
        .resources
        .iter()
        .find(|r| r.resource == ConfigurationResource::RuntimeSettings)
        .unwrap();
    assert_eq!(item.status, "migrated");
    assert_eq!(item.code.as_deref(), Some("ptt_rebind_required"));
    assert_eq!(
        std::fs::read(root.path().join("config/settings.legacy-recovery.json")).unwrap(),
        old
    );
    let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    let settings = settings(&snapshot);
    assert_eq!(settings.audio.rio_volume, 0.7);
    assert!(settings.ptt.bindings.is_empty());
    let bytes = std::fs::read(&path).unwrap();
    drop(owner);
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let retry = owner.prepare_migration();
    let item = &retry.resources[0];
    assert_eq!(item.status, "unchanged");
    assert!(item.ptt_rebind_required);
    assert_eq!(item.code.as_deref(), Some("ptt_rebind_required"));
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    let update = edit(&owner, &snapshot, |settings| {
        settings.ptt.bindings.insert(
            PttTxSlot::TX1,
            PttBindingConfig {
                device_uuid: None,
                device_name: "stick".into(),
                button_code: 4,
                display_name: "trigger".into(),
            },
        );
    });
    assert_eq!(update.status, "committed");
    let rebound = owner.prepare_migration();
    assert_eq!(rebound.resources[0].status, "unchanged");
    assert!(!rebound.resources[0].ptt_rebind_required);
    assert!(rebound.resources[0].code.is_none());
    assert_eq!(
        std::fs::read(root.path().join("config/settings.legacy-recovery.json")).unwrap(),
        old
    );
}
#[test]
fn preparation_blocks_nested_duplicates_before_copy() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let path = root.path().join("config/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let old = br#"{"version":1,"audio":{"input_volume":1,"input_volume":1,"output_volume":1},"ptt":{"enabled":true},"dcs":{"auto_detect":true},"services":{"auto_start":true,"start_on_boot":false}}"#;
    std::fs::write(&path, old).unwrap();
    assert_eq!(owner.prepare_migration().resources[0].status, "blocked");
    assert_eq!(std::fs::read(&path).unwrap(), old);
    assert!(!root
        .path()
        .join("config/settings.legacy-recovery.json")
        .exists());
}
#[cfg(unix)]
#[test]
fn recognized_empty_legacy_binding_forms_convert_without_rebind() {
    for (version, binding) in [(1, None), (1, Some(Value::Null)), (2, None)] {
        let root = storage_test_directory();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let mut v = legacy_fixture();
        v["version"] = version.into();
        v["ptt"].as_object_mut().unwrap().remove("bindings");
        if let Some(binding) = binding {
            v["ptt"]["binding"] = binding;
        }
        let path = root.path().join("config/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_vec(&v).unwrap()).unwrap();
        let report = owner.prepare_migration();
        assert_eq!(report.resources[0].status, "migrated");
        assert!(!report.resources[0].ptt_rebind_required);
        assert!(
            settings(&owner.read(ConfigurationResource::RuntimeSettings).unwrap())
                .ptt
                .bindings
                .is_empty()
        );
    }
}
#[test]
fn v3_binding_map_and_generation_are_not_rewritten() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let mut v = legacy_fixture();
    v["version"] = 3.into();
    v["ptt"]["bindings"]["TX1"] = v["ptt"]["bindings"]
        .as_object_mut()
        .unwrap()
        .remove("Radio1")
        .unwrap();
    v["_kiki_configuration"] =
        serde_json::json!({"generation":"e560cb8e-2686-4d94-b91c-ab3f838e5fd1"});
    let bytes = serde_json::to_vec(&v).unwrap();
    let path = root.path().join("config/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    assert_eq!(owner.prepare_migration().resources[0].status, "unchanged");
    assert_eq!(
        owner
            .read(ConfigurationResource::RuntimeSettings)
            .unwrap()
            .revision,
        snapshot.revision
    );
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}
#[cfg(unix)]
#[test]
fn absent_version_v1_preserves_fields_and_reports_rebind() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let mut v = legacy_fixture();
    v.as_object_mut().unwrap().remove("version");
    v["ptt"] =
        serde_json::json!({"enabled":false,"binding":{"binding_type":"keyboard","key":"F1"}});
    v["vr"] = serde_json::json!({"subtitle":{"width_m":1.25},"earcons":{"volume":0.4},"accessibility":{"shape_coding":true}});
    v["speech_session_timeout_secs"] = 45.into();
    let bytes = serde_json::to_vec(&v).unwrap();
    let path = root.path().join("config/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let report = owner.prepare_migration();
    assert_eq!(report.resources[0].status, "migrated");
    assert!(report.resources[0].ptt_rebind_required);
    let s = settings(&owner.read(ConfigurationResource::RuntimeSettings).unwrap());
    assert!(!s.ptt.enabled);
    assert_eq!(
        s.audio
            .input_device
            .as_ref()
            .map(|device| device.configured_value()),
        Some("mic")
    );
    assert_eq!(s.vr.subtitle.width_m, 1.25);
    assert!(s.vr.accessibility.shape_coding);
    assert_eq!(s.speech_session_timeout_secs, 45);
    assert_eq!(
        std::fs::read(root.path().join("config/settings.legacy-recovery.json")).unwrap(),
        bytes
    );
}
#[cfg(unix)]
#[test]
fn interruption_after_retention_retries_without_replacing_early() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let path = root.path().join("config/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes = serde_json::to_vec(&legacy_fixture()).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    owner
        .fail_next_commit
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(owner.prepare_migration().resources[0].status, "blocked");
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(
        std::fs::read(root.path().join("config/settings.legacy-recovery.json")).unwrap(),
        bytes
    );
    use std::os::unix::fs::PermissionsExt;
    let recovery = root.path().join("config/settings.legacy-recovery.json");
    std::fs::set_permissions(&recovery, std::fs::Permissions::from_mode(0o400)).unwrap();
    let retry = owner.prepare_migration();
    assert_eq!(retry.resources[0].status, "migrated");
    assert_eq!(std::fs::read(&recovery).unwrap(), bytes);
    assert_eq!(
        std::fs::metadata(recovery).unwrap().permissions().mode() & 0o777,
        0o400
    );
    assert!(retry.resources[0].generation.is_some());
    assert!(retry.resources[0].revision.is_some());
}
#[test]
fn mismatched_recovery_blocks_and_keeps_both_inputs() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let path = root.path().join("config/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes = serde_json::to_vec(&legacy_fixture()).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let recovery = root.path().join("config/settings.legacy-recovery.json");
    std::fs::write(&recovery, b"partial").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&recovery, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert_eq!(owner.prepare_migration().resources[0].status, "blocked");
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    assert_eq!(std::fs::read(recovery).unwrap(), b"partial");
}
#[cfg(unix)]
#[test]
fn aircraft_preparation_retires_existing_editor_revision() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let path = root.path().join("aircraft/F-14/ptt-bindings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes = br#"{"TX1":{"device_name":"stick","button_code":1,"display_name":"trigger"}}"#;
    std::fs::write(&path, bytes).unwrap();
    let resource = ConfigurationResource::AircraftBindings {
        resource_key: "F-14".into(),
    };
    let before = owner.read(resource.clone()).unwrap();
    let report = owner.prepare_migration();
    assert_eq!(
        report
            .resources
            .iter()
            .find(|r| r.resource == resource)
            .unwrap()
            .status,
        "migrated"
    );
    let stale = owner.update(ConfigurationUpdate {
        resource,
        expected_revision: before.revision,
        document: before.document,
    });
    assert_eq!(stale.error.unwrap().code, "stale_revision");
    assert_eq!(
        std::fs::read(
            root.path()
                .join("aircraft/F-14/ptt-bindings.legacy-recovery.json")
        )
        .unwrap(),
        bytes
    );
}
#[cfg(windows)]
#[test]
fn unsupported_durability_blocks_legacy_without_retiring_revision() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let settings_path = root.path().join("config/settings.json");
    std::fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
    let settings_bytes = serde_json::to_vec(&legacy_fixture()).unwrap();
    std::fs::write(&settings_path, &settings_bytes).unwrap();
    let aircraft_path = root.path().join("aircraft/F-14/ptt-bindings.json");
    std::fs::create_dir_all(aircraft_path.parent().unwrap()).unwrap();
    let aircraft_bytes =
        br#"{"TX1":{"device_name":"stick","button_code":1,"display_name":"trigger"}}"#;
    std::fs::write(&aircraft_path, aircraft_bytes).unwrap();
    let resource = ConfigurationResource::AircraftBindings {
        resource_key: "F-14".into(),
    };
    let before = owner.read(resource.clone()).unwrap();
    let report = owner.prepare_migration();
    assert_eq!(report.resources[0].status, "blocked");
    assert_eq!(
        report
            .resources
            .iter()
            .find(|r| r.resource == resource)
            .unwrap()
            .status,
        "blocked"
    );
    assert_eq!(std::fs::read(&settings_path).unwrap(), settings_bytes);
    assert_eq!(std::fs::read(&aircraft_path).unwrap(), aircraft_bytes);
    assert_eq!(
        owner.read(resource.clone()).unwrap().revision,
        before.revision
    );
    for (path, expected) in [
        (
            root.path().join("config/settings.legacy-recovery.json"),
            settings_bytes.as_slice(),
        ),
        (
            root.path()
                .join("aircraft/F-14/ptt-bindings.legacy-recovery.json"),
            aircraft_bytes.as_slice(),
        ),
    ] {
        if path.exists() {
            assert_eq!(std::fs::read(path).unwrap(), expected);
        }
    }
    let result = owner.update(ConfigurationUpdate {
        resource,
        expected_revision: before.revision.clone(),
        document: before.document,
    });
    assert_eq!(result.status, "committed");
    assert_ne!(
        owner
            .read(ConfigurationResource::AircraftBindings {
                resource_key: "F-14".into()
            })
            .unwrap()
            .revision,
        before.revision
    );
    let committed = strict_json(&std::fs::read(&aircraft_path).unwrap()).unwrap();
    assert_eq!(committed["format_version"], 1);
    assert_eq!(
        std::fs::read(aircraft_path.with_extension("legacy-recovery.json")).unwrap(),
        aircraft_bytes
    );
}
fn legacy_fixture() -> serde_json::Value {
    serde_json::json!({"version":2,"settings_folder":null,"audio":{"input_device":"mic","output_device":"headset","input_volume":0.6,"output_volume":0.8},"ptt":{"enabled":true,"bindings":{"Radio1":{"device_uuid":"id","device_name":"stick","button_code":4,"display_name":"trigger"}}},"dcs":{"install_path":"dcs","saved_games_path":"saved","auto_detect":false},"services":{"auto_start":false,"start_on_boot":true}})
}
#[test]
fn preparation_rejects_each_unclassified_or_invalid_family() {
    let mut cases = Vec::new();
    let mut v = legacy_fixture();
    v["version"] = 4.into();
    cases.push(v);
    let mut v = legacy_fixture();
    v["version"] = Value::Null;
    cases.push(v);
    let mut v = legacy_fixture();
    v["audio"]["unknown"] = true.into();
    cases.push(v);
    let mut v = legacy_fixture();
    v["audio"]["input_volume"] = 2.into();
    cases.push(v);
    let mut v = legacy_fixture();
    v["audio"]["agent_volume"] = 1.into();
    v["audio"]["rio_volume"] = 1.into();
    cases.push(v);
    let mut v = legacy_fixture();
    v["ptt"]["bindings"]["JarvisDirect"] = v["ptt"]["bindings"]["Radio1"].clone();
    v["ptt"]["bindings"]["KikiDirect"] = v["ptt"]["bindings"]["Radio1"].clone();
    cases.push(v);
    let mut v = legacy_fixture();
    v["ptt"]["bindings"]["Radio1"]["secret"] = "do not copy".into();
    cases.push(v);
    let mut v = legacy_fixture();
    v["_kiki_configuration"] = serde_json::json!({"generation":"invalid"});
    cases.push(v);
    let mut v = legacy_fixture();
    v["services"]
        .as_object_mut()
        .unwrap()
        .remove("start_on_boot");
    cases.push(v);
    for v in cases {
        let root = storage_test_directory();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let path = root.path().join("config/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = serde_json::to_vec(&v).unwrap();
        std::fs::write(&path, &original).unwrap();
        assert_eq!(
            owner.prepare_migration().resources[0].status,
            "blocked",
            "{v}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(!root
            .path()
            .join("config/settings.legacy-recovery.json")
            .exists());
    }
}
#[test]
fn preparation_preserves_v3_and_missing_and_environment_bytes() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let missing = owner.prepare_migration();
    assert_eq!(missing.resources[0].code.as_deref(), Some("defaults"));
    assert!(!root.path().join("config/settings.json").exists());
    let mut v = legacy_fixture();
    v["version"] = 3.into();
    v["ptt"]["bindings"] = serde_json::json!({});
    let bytes = serde_json::to_vec(&v).unwrap();
    let path = root.path().join("config/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let env = b"# preserved\nXAI_API_KEY=private\n";
    std::fs::write(root.path().join("config/.env"), env).unwrap();
    let report = owner.prepare_migration();
    assert_eq!(report.resources[0].status, "unchanged");
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    assert_eq!(std::fs::read(root.path().join("config/.env")).unwrap(), env);
}
#[test]
fn preparation_accepts_parsed_quoted_literal_environment_value() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let path = root.path().join("config/.env");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let original = b"XAI_API_KEY='\"quoted\"'\n";
    std::fs::write(&path, original).unwrap();
    assert_eq!(owner.prepare_migration().resources[1].status, "unchanged");
    assert_eq!(std::fs::read(path).unwrap(), original);
}
#[test]
fn preparation_blocks_struct_sequences_before_retention() {
    let mut v1 = legacy_fixture();
    v1["version"] = 1.into();
    v1["ptt"] = serde_json::json!({"enabled":true,"binding":["keyboard","F1"]});
    let mut v2 = legacy_fixture();
    v2["ptt"]["bindings"]["Radio1"] = serde_json::json!(["id", "stick", 4, "trigger"]);
    let mut services = legacy_fixture();
    services["services"] = serde_json::json!([false, true]);
    let mut vr = legacy_fixture();
    vr["vr"] = serde_json::json!({"accessibility":[true,"readable"]});
    let mut outcomes = Vec::new();
    for value in [v1, v2, services, vr] {
        let root = storage_test_directory();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let path = root.path().join("config/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = serde_json::to_vec(&value).unwrap();
        std::fs::write(&path, &original).unwrap();
        let status = owner.prepare_migration().resources[0].status.clone();
        outcomes.push((
            status,
            std::fs::read(&path).unwrap() == original,
            root.path()
                .join("config/settings.legacy-recovery.json")
                .exists(),
        ));
    }
    assert_eq!(outcomes, vec![("blocked".into(), true, false); 4]);
}
#[test]
fn current_and_aircraft_struct_sequences_are_rejected_without_changes() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let mut current = legacy_fixture();
    current["version"] = 3.into();
    current["ptt"]["bindings"] = serde_json::json!({});
    current["dcs"] = serde_json::json!([null, null, true]);
    let settings_path = root.path().join("config/settings.json");
    std::fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
    let settings_bytes = serde_json::to_vec(&current).unwrap();
    std::fs::write(&settings_path, &settings_bytes).unwrap();
    let aircraft_path = root.path().join("aircraft/F-14/ptt-bindings.json");
    std::fs::create_dir_all(aircraft_path.parent().unwrap()).unwrap();
    let aircraft_bytes = br#"{"TX1":["id","stick",4,"trigger"]}"#;
    std::fs::write(&aircraft_path, aircraft_bytes).unwrap();
    let report = owner.prepare_migration();
    assert_eq!(report.resources[0].status, "blocked");
    assert_eq!(report.resources[2].status, "blocked");
    assert_eq!(std::fs::read(settings_path).unwrap(), settings_bytes);
    assert_eq!(std::fs::read(aircraft_path).unwrap(), aircraft_bytes);
    assert!(!root
        .path()
        .join("config/settings.legacy-recovery.json")
        .exists());
    assert!(!root
        .path()
        .join("aircraft/F-14/ptt-bindings.legacy-recovery.json")
        .exists());
}
#[test]
fn preparation_accepts_reader_normalized_environment_values() {
    for value in ["", "   ", "\"   \"", "\" 7201 \"", "' 7201 '"] {
        let root = storage_test_directory();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let path = root.path().join("config/.env");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = format!("CORE_HTTP_PORT={value}\n");
        std::fs::write(&path, &original).unwrap();
        assert_eq!(
            owner.prepare_migration().resources[1].status,
            "unchanged",
            "{value:?}"
        );
        assert_eq!(std::fs::read(path).unwrap(), original.as_bytes());
    }
}
#[test]
fn preparation_preserves_historical_capability_stream_spellings() {
    for value in ["1", "yes", "on", "YES", "other"] {
        let root = storage_test_directory();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let path = root.path().join("config/.env");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let bytes = format!("CORE_ENABLE_CAPABILITY_STREAM={value}\n");
        std::fs::write(&path, &bytes).unwrap();
        let report = owner.prepare_migration();
        assert_eq!(report.resources[1].status, "unchanged", "{value}");
        assert_eq!(std::fs::read(&path).unwrap(), bytes.as_bytes());
    }
}
#[cfg(unix)]
#[test]
fn blocked_resource_does_not_undo_independent_commit() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let path = root.path().join("config/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, serde_json::to_vec(&legacy_fixture()).unwrap()).unwrap();
    let env = b"CORE_HTTP_PORT=not-a-port\n";
    std::fs::write(root.path().join("config/.env"), env).unwrap();
    let report = owner.prepare_migration();
    assert_eq!(report.resources[0].status, "migrated");
    assert_eq!(report.resources[1].status, "blocked");
    assert_eq!(std::fs::read(root.path().join("config/.env")).unwrap(), env);
    assert!(owner.read(ConfigurationResource::RuntimeSettings).is_ok());
}
#[test]
fn two_editors_and_non_ui_writer_reject_stale_without_changes() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let a = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    let b = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    assert_eq!(a.revision, b.revision);
    assert!(!root.path().join("config/settings.json").exists());
    assert_eq!(
        edit(&owner, &a, |s| s.audio.rio_volume = 0.6).status,
        "committed"
    );
    let after = std::fs::read(root.path().join("config/settings.json")).unwrap();
    let stale = edit(&owner, &b, |s| s.dcs.auto_detect = false);
    assert_eq!(stale.error.unwrap().code, "stale_revision");
    assert_eq!(
        std::fs::read(root.path().join("config/settings.json")).unwrap(),
        after
    );
    let current = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    assert_eq!(
        owner
            .change_settings(|s| {
                s.audio.system_volume = 0.4;
                Ok(())
            })
            .unwrap()
            .status,
        "committed"
    );
    assert_eq!(
        edit(&owner, &current, |s| s.services.auto_start = false)
            .error
            .unwrap()
            .code,
        "stale_revision"
    );
    let fresh = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    assert_eq!(settings(&fresh).audio.rio_volume, 0.6);
    assert_eq!(settings(&fresh).audio.system_volume, 0.4);
}
#[test]
fn equivalent_grok_model_persists_without_adding_restart_work() {
    for pending in [false, true] {
        let root = storage_test_directory();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let read = || owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        let initial = edit(&owner, &read(), |s| {
            s.xai.model = Some("grok-2-realtime".into());
            if pending {
                s.xai.voice = Some("Ara".into());
            }
        });
        let canonical = edit(&owner, &read(), |s| {
            s.xai.model = Some("grok-voice-3.0".into());
        });
        assert_eq!(canonical.status, "committed");
        assert_ne!(canonical.revision, initial.revision);
        assert_eq!(
            settings(&read()).xai.model.as_deref(),
            Some("grok-voice-3.0")
        );
        assert_eq!(canonical.fields.len(), usize::from(pending));
        if pending {
            assert_eq!(canonical.fields[0].key, "xai.voice");
            assert_eq!(
                canonical.application,
                ConfigurationApplication::RestartRequired
            );
        } else {
            assert_eq!(
                canonical.application,
                ConfigurationApplication::NotApplicable
            );
        }
    }
}

#[test]
fn grok_model_restart_matches_rio_whitespace() {
    for (model, application) in [
        (
            "\u{feff}grok-2-realtime",
            ConfigurationApplication::NotApplicable,
        ),
        (
            "\u{0085}grok-2-realtime",
            ConfigurationApplication::RestartRequired,
        ),
    ] {
        let root = storage_test_directory();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let read = || owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        let result = edit(&owner, &read(), |s| s.xai.model = Some(model.into()));
        assert_eq!(result.status, "committed");
        assert_eq!(settings(&read()).xai.model.as_deref(), Some(model));
        assert_eq!(result.application, application, "{model:?}");
    }
}

#[test]
fn invalid_failed_save_and_failed_apply_are_distinct() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let read = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    assert_eq!(
        edit(&owner, &read, |s| s.audio.rio_volume = 2.0)
            .error
            .unwrap()
            .code,
        "invalid_request"
    );
    assert_eq!(
        owner
            .read(ConfigurationResource::RuntimeSettings)
            .unwrap()
            .revision,
        read.revision
    );
    owner
        .fail_next_commit
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        edit(&owner, &read, |s| s.audio.rio_volume = 0.7)
            .error
            .unwrap()
            .code,
        "persistence_failed"
    );
    assert!(!root.path().join("config/settings.json").exists());
    assert_eq!(
        owner
            .read(ConfigurationResource::RuntimeSettings)
            .unwrap()
            .revision,
        read.revision
    );
    owner.set_application_handler(Arc::new(|_, _, keys| {
        keys.iter()
            .map(|key| FieldApplication {
                applied_revision: None,
                key: key.clone(),
                application: if key == "audio.rio_volume" {
                    ConfigurationApplication::ApplyFailed
                } else {
                    ConfigurationApplication::RestartRequired
                },
            })
            .collect()
    }));
    let result = edit(&owner, &read, |s| {
        s.audio.rio_volume = 0.7;
        s.dcs.auto_detect = false;
    });
    assert_eq!(result.status, "committed");
    assert_eq!(result.application, ConfigurationApplication::ApplyFailed);
    assert!(result
        .fields
        .iter()
        .any(|f| f.application == ConfigurationApplication::RestartRequired));
    let current = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    assert_eq!(current.revision, result.revision.unwrap());
    assert!(!settings(&current).dcs.auto_detect);
    owner.set_application_handler(Arc::new(|_, _, keys| {
        keys.iter()
            .map(|key| FieldApplication {
                key: key.clone(),
                application: ConfigurationApplication::Applied,
                applied_revision: None,
            })
            .collect()
    }));
    let retried = edit(&owner, &current, |_| {});
    assert_eq!(retried.status, "committed");
    assert!(retried.fields.iter().any(|f| f.key == "audio.rio_volume"
        && f.application == ConfigurationApplication::Applied
        && f.applied_revision == retried.revision));
    assert!(retried.fields.iter().any(|f| f.key == "dcs.auto_detect"
        && f.application == ConfigurationApplication::RestartRequired));
}
#[test]
fn restart_and_external_restoration_retire_tokens() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let read = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    edit(&owner, &read, |s| s.dcs.auto_detect = false);
    let first = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    let bytes = std::fs::read(root.path().join("config/settings.json")).unwrap();
    edit(&owner, &first, |s| s.audio.sfx_volume = 0.3);
    std::fs::write(root.path().join("config/settings.json"), bytes).unwrap();
    let restored = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    assert_ne!(first.revision, restored.revision);
    drop(owner);
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    assert_ne!(
        restored.revision,
        owner
            .read(ConfigurationResource::RuntimeSettings)
            .unwrap()
            .revision
    );
}
#[test]
fn retained_environment_values_do_not_block_unrelated_or_secret_updates() {
    for spelling in ["1", "yes", "on", "YES"] {
        let root = storage_test_directory();
        std::fs::create_dir(root.path().join("config")).unwrap();
        let path = root.path().join("config/.env");
        std::fs::write(&path, format!("CORE_ENABLE_CAPABILITY_STREAM={spelling}\nXAI_API_KEY=private-fixture\nCUSTOM_RAW=preserve\n")).unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let read = owner
            .read(ConfigurationResource::RuntimeEnvironment)
            .unwrap();
        let ConfigurationDocument::RuntimeEnvironment(mut values) = read.document else {
            unreachable!()
        };
        values.insert("core.http-port".into(), Some("7301".into()));
        let unrelated = owner.update(ConfigurationUpdate {
            resource: read.resource.clone(),
            expected_revision: read.revision,
            document: ConfigurationDocument::RuntimeEnvironment(values),
        });
        assert_eq!(unrelated.status, "committed");
        let replaced = owner.credential(
            "xai.api-key",
            unrelated.revision.unwrap(),
            Some("replacement-fixture"),
        );
        assert_eq!(replaced.status, "committed");
        assert!(owner.credential_status("xai.api-key").unwrap().configured);
        let removed = owner.credential("xai.api-key", replaced.revision.unwrap(), None);
        assert_eq!(removed.status, "committed");
        assert!(!owner.credential_status("xai.api-key").unwrap().configured);
        let stored = std::fs::read_to_string(&path).unwrap();
        assert!(stored.contains(&format!("CORE_ENABLE_CAPABILITY_STREAM={spelling}\n")));
        assert!(stored.contains("CUSTOM_RAW=preserve\n"));
        assert!(!stored.contains("private-fixture"));
        assert!(!stored.contains("replacement-fixture"));
        let read = owner
            .read(ConfigurationResource::RuntimeEnvironment)
            .unwrap();
        assert!(!serde_json::to_string(&read).unwrap().contains("fixture"));
        let ConfigurationDocument::RuntimeEnvironment(mut values) = read.document else {
            unreachable!()
        };
        values.insert("core.enable-capability-stream".into(), Some("true".into()));
        let canonical = owner.update(ConfigurationUpdate {
            resource: read.resource.clone(),
            expected_revision: read.revision,
            document: ConfigurationDocument::RuntimeEnvironment(values.clone()),
        });
        assert_eq!(canonical.status, "committed");
        let before = std::fs::read(&path).unwrap();
        values.insert(
            "core.enable-capability-stream".into(),
            Some(spelling.into()),
        );
        let rejected = owner.update(ConfigurationUpdate {
            resource: read.resource,
            expected_revision: canonical.revision.clone().unwrap(),
            document: ConfigurationDocument::RuntimeEnvironment(values),
        });
        assert_eq!(rejected.status, "rejected");
        assert_eq!(rejected.error.unwrap().code, "invalid_request");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(
            owner
                .read(ConfigurationResource::RuntimeEnvironment)
                .unwrap()
                .revision,
            canonical.revision.unwrap()
        );
    }
}

#[test]
fn secret_status_environment_preservation_and_corrupt_input() {
    let root = storage_test_directory();
    std::fs::create_dir(root.path().join("config")).unwrap();
    let original = "# unrelated\nXAI_API_KEY='private-fixture'\nCUSTOM_RAW = preserve-me\n";
    std::fs::write(root.path().join("config/.env"), original).unwrap();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let status = owner.credential_status("xai.api-key").unwrap();
    assert!(status.configured);
    let read = owner
        .read(ConfigurationResource::RuntimeEnvironment)
        .unwrap();
    assert!(!serde_json::to_string(&read)
        .unwrap()
        .contains("private-fixture"));
    assert_eq!(
        owner
            .credential("xai.api-key", status.revision.clone(), Some("***"))
            .error
            .unwrap()
            .code,
        "invalid_request"
    );
    assert_eq!(
        owner
            .update(ConfigurationUpdate {
                resource: read.resource,
                expected_revision: read.revision,
                document: read.document
            })
            .status,
        "committed"
    );
    let stored = std::fs::read_to_string(root.path().join("config/.env")).unwrap();
    assert!(stored.starts_with(original));
    std::fs::write(root.path().join("config/settings.json"), "{broken").unwrap();
    assert!(owner.read(ConfigurationResource::RuntimeSettings).is_err());
    assert_eq!(
        std::fs::read_to_string(root.path().join("config/settings.json")).unwrap(),
        "{broken"
    );
    assert!(owner
        .read(ConfigurationResource::RuntimeEnvironment)
        .is_ok());
}
#[test]
fn aircraft_envelope_recovery_and_explicit_identity() {
    let root = storage_test_directory();
    let path = root.path().join("aircraft/F-14/ptt-bindings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{}").unwrap();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let resource = ConfigurationResource::AircraftBindings {
        resource_key: "F-14".into(),
    };
    let read = owner.read(resource).unwrap();
    let result = owner.update(ConfigurationUpdate {
        resource: read.resource,
        expected_revision: read.revision,
        document: read.document,
    });
    assert_eq!(result.status, "committed");
    assert_eq!(
        std::fs::read(path.with_extension("legacy-recovery.json")).unwrap(),
        b"{}"
    );
    let json: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(json["format_version"], 1);
    for key in ["../F-14", "", "Unknown", "f-14"] {
        assert!(owner
            .read(ConfigurationResource::AircraftBindings {
                resource_key: key.into()
            })
            .is_err());
    }
    std::fs::write(&path, "{broken").unwrap();
    assert!(owner
        .read(ConfigurationResource::AircraftBindings {
            resource_key: "F-14".into()
        })
        .is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "{broken");
}
#[test]
fn automatic_writers_serialize_and_projection_registration_has_no_gap() {
    let root = storage_test_directory();
    let owner = Arc::new(ConfigurationOwner::open(root.path()).unwrap());
    let (initial, mut receiver) = owner.observe();
    assert_eq!(initial.revision, 0);
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let handles: Vec<_> = (0..2)
        .map(|writer| {
            let owner = owner.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                owner
                    .change_settings(|s| {
                        if writer == 0 {
                            s.audio.rio_volume = 0.3;
                        } else {
                            s.dcs.auto_detect = false;
                        }
                        Ok(())
                    })
                    .unwrap()
            })
        })
        .collect();
    barrier.wait();
    for handle in handles {
        assert_eq!(handle.join().unwrap().status, "committed");
    }
    let a = receiver.try_recv().unwrap();
    let b = receiver.try_recv().unwrap();
    assert_eq!((a.revision, b.revision), (1, 2));
    assert_eq!(a.instance_id, initial.instance_id);
    let current = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    assert_eq!(settings(&current).audio.rio_volume, 0.3);
    assert!(!settings(&current).dcs.auto_detect);
    let prior = current.revision.clone();
    owner.state.lock().projection_revision = u32::MAX;
    assert_eq!(
        edit(&owner, &current, |s| s.audio.rio_volume = 0.4)
            .error
            .unwrap()
            .code,
        "unavailable"
    );
    assert_eq!(
        owner
            .read(ConfigurationResource::RuntimeSettings)
            .unwrap()
            .revision,
        prior
    );
}
#[test]
fn unknown_mutation_fields_and_newer_storage_are_rejected() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    let mut value = document_value(&snapshot.document);
    value["unregistered"] = serde_json::json!("untrusted");
    assert!(serde_json::from_value::<ConfigurationDocument>(
        serde_json::json!({"kind":"runtime_settings","value":value})
    )
    .is_err());
    let mut partial = document_value(&snapshot.document);
    partial.as_object_mut().unwrap().remove("vr");
    assert!(serde_json::from_value::<ConfigurationDocument>(
        serde_json::json!({"kind":"runtime_settings","value":partial})
    )
    .is_err());
    let mut value = document_value(&snapshot.document);
    value["version"] = serde_json::json!(4);
    let bytes = serde_json::to_vec(&value).unwrap();
    owner
        .storage
        .replace(Path::new("config/settings.json"), &bytes)
        .unwrap();
    assert!(owner.read(ConfigurationResource::RuntimeSettings).is_err());
    assert_eq!(
        std::fs::read(root.path().join("config/settings.json")).unwrap(),
        bytes
    );
}

#[test]
fn malformed_private_metadata_never_becomes_legacy_defaults() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let aircraft = br#"{"format_version":1,"bindings":{},"unknown_metadata":"retain"}"#;
    owner
        .storage
        .replace(Path::new("aircraft/F-14/ptt-bindings.json"), aircraft)
        .unwrap();
    assert!(owner
        .read(ConfigurationResource::AircraftBindings {
            resource_key: "F-14".into()
        })
        .is_err());
    assert_eq!(
        owner
            .storage
            .read(Path::new("aircraft/F-14/ptt-bindings.json"))
            .unwrap()
            .unwrap(),
        aircraft
    );
    for malformed in [
        "# kiki-configuration-generation:not-a-uuid\n",
        " # kiki-configuration-generation: invalid\n",
        "# kiki-configuration-generation: \n",
    ] {
        owner
            .storage
            .replace(Path::new("config/.env"), malformed.as_bytes())
            .unwrap();
        assert!(owner
            .read(ConfigurationResource::RuntimeEnvironment)
            .is_err());
        assert_eq!(
            owner
                .storage
                .read(Path::new("config/.env"))
                .unwrap()
                .unwrap(),
            malformed.as_bytes()
        );
    }
    assert!(!valid_environment_value(" quoted "));
    assert!(!valid_environment_value("'quoted'"));
    assert!(valid_environment_value("plain-fixture"));
}

#[test]
fn child_owner_probe() {
    if let Some(root) = std::env::var_os("KIKI_TEST_CONFIGURATION_ROOT") {
        let expected = std::env::var("KIKI_TEST_CONFIGURATION_BUSY").unwrap() == "1";
        assert_eq!(
            matches!(ConfigurationOwner::open(Path::new(&root)),Err(ConfigurationError{code}) if code=="busy"),
            expected
        );
    }
}
#[test]
fn independent_process_cannot_bypass_owner_and_lock_releases() {
    let root = storage_test_directory();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let probe = |busy: &str| {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "configuration::tests::child_owner_probe"])
            .env("KIKI_TEST_CONFIGURATION_ROOT", root.path())
            .env("KIKI_TEST_CONFIGURATION_BUSY", busy)
            .output()
            .unwrap()
    };
    assert!(probe("1").status.success());
    drop(owner);
    assert!(probe("0").status.success());
}

#[test]
fn storage_rejections_preserve_public_error_codes() {
    assert_eq!(
        storage_error(StorageError::UnsafePath).code,
        "persistence_failed"
    );
    assert_eq!(storage_error(StorageError::Busy).code, "busy");
}

#[test]
fn conversation_prompts_survive_reopen_without_changing_frontend_preferences() {
    use kiki_core::{
        conversation_prompts::{ConversationPrompts, INTEGRATION_PATH},
        frontend_preferences::{decode, Preferences},
    };

    let frontend = storage_test_directory();
    let frontend_root = frontend.path().join("frontend");
    #[cfg(windows)]
    crate::application::integration::windows_tests::fixture::dir(&frontend_root);
    let integration = storage_test_directory();
    #[cfg(windows)]
    let paths = {
        use crate::application::identity::{run_stopped_identity_action, IdentityAction};

        let paths = windows_paths(integration.path().join("Kiki"));
        crate::application::integration::windows_tests::fixture::dir(&paths.root);
        crate::application::integration::windows_tests::fixture::dir(&paths.config);
        run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).unwrap();
        paths
    };

    let open_integration = || {
        #[cfg(windows)]
        {
            ConfigurationOwner::open_integration(&paths).unwrap().0
        }
        #[cfg(not(windows))]
        Arc::new(ConfigurationOwner::open(integration.path()).unwrap())
    };

    let owner = open_integration();
    assert!(owner
        .conversation_prompts(None)
        .unwrap()
        .general
        .user_profile
        .is_empty());
    for bytes in [b"".as_slice(), br#"{"dcs":{"ai_persona":""}}"#.as_slice()] {
        owner
            .storage
            .replace(Path::new(INTEGRATION_PATH), bytes)
            .unwrap();
        let prompts = owner.conversation_prompts(None).unwrap();
        assert!(prompts.snapshot("general").is_none());
        assert!(prompts.snapshot("dcs").is_none());
    }

    let mut frontend_preferences = Preferences::default();
    frontend_preferences
        .conversation_prompts
        .general
        .user_profile = "Frontend example".into();
    ExclusiveConfigurationRoot::frontend_preferences(&frontend_root)
        .unwrap()
        .replace(&serde_json::to_vec(&frontend_preferences).unwrap())
        .unwrap();

    let mut prompts = ConversationPrompts::default();
    prompts.general.user_profile = "Integration example".into();
    prompts.dcs.ai_persona = "Synthetic DCS preference".into();
    let mut prompts = owner.conversation_prompts(Some(prompts)).unwrap();
    prompts.general.user_profile = "a".repeat(2049);
    assert!(owner.conversation_prompts(Some(prompts)).is_err());
    drop(owner);

    let owner = open_integration();
    let prompts = owner.conversation_prompts(None).unwrap();
    assert_eq!(prompts.general.user_profile, "Integration example");
    assert_eq!(prompts.dcs.ai_persona, "Synthetic DCS preference");
    let bytes = ExclusiveConfigurationRoot::read_frontend_preferences(&frontend_root).unwrap();
    let preferences = decode(bytes.as_deref()).unwrap();
    assert_eq!(
        preferences.conversation_prompts.general.user_profile,
        "Frontend example"
    );
}
