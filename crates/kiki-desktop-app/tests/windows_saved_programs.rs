#![cfg(windows)]

#[path = "../src/saved_program_catalog.rs"]
#[allow(dead_code)]
mod saved_program_catalog;
#[path = "../src/saved_programs.rs"]
mod saved_programs;
#[path = "../src/saved_shortcut_catalog.rs"]
#[allow(dead_code)]
mod saved_shortcut_catalog;
#[path = "../../kiki-desktop/src/saved_shortcuts.rs"]
mod saved_shortcuts;

#[path = "fixtures/saved_program_probe.rs"]
#[allow(dead_code)]
mod probe;

use saved_programs::{
    ArgumentSlot::{Fixed, Named},
    InputType, LocalProgram, ProgramError, ProgramOutcome, SavedPrograms, SuccessProof,
};
use serde_json::{json, Map, Value};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};

const ID: &str = "program";

struct Fixture {
    root: PathBuf,
    executable: PathBuf,
    receipt: PathBuf,
    release: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "kiki-saved-programs-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let fixture = Self {
            executable: root.join("local probe.exe"),
            receipt: root.join("receipt.txt"),
            release: root.join("release"),
            root,
        };
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let source = fixture.root.join("saved_program_probe.rs");
        fs::write(&source, include_bytes!("fixtures/saved_program_probe.rs")).unwrap();
        assert!(Command::new(rustc)
            .args(["--edition", "2021", "-C", "linker=lld-link"])
            .arg(source)
            .arg("-o")
            .arg(&fixture.executable)
            .status()
            .unwrap()
            .success());
        fixture
    }

    fn definition(&self, success: SuccessProof, held: bool, code: i32) -> LocalProgram {
        LocalProgram {
            executable: self.executable.clone(),
            allow_paired_invocation: true,
            success,
            arguments: vec![
                Fixed(self.receipt.to_str().unwrap().into()),
                Fixed(if held {
                    self.release.to_str().unwrap().into()
                } else {
                    String::new()
                }),
                Fixed(code.to_string()),
            ],
        }
    }

    fn receipt(&self) -> String {
        let limit = deadline();
        loop {
            if let Ok(content) = fs::read_to_string(&self.receipt) {
                if !content.is_empty() {
                    return content;
                }
            }
            assert!(
                Instant::now() < limit,
                "probe did not record its invocation"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn starts(&self) -> usize {
        match fs::read(self.receipt.with_extension("starts")) {
            Ok(starts) => starts.len(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
            Err(error) => panic!("read probe starts: {error}"),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::write(&self.release, []);
        for _ in 0..50 {
            if fs::remove_dir_all(&self.root).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

fn inputs(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

#[test]
fn completion_preserves_individual_arguments_and_the_windows_user() {
    let fixture = Fixture::new();
    let mut definition = fixture.definition(SuccessProof::Completed, false, 0);
    definition.arguments.extend([
        Named {
            name: "title".into(),
            kind: InputType::String,
            required: true,
            option: Some("--title".into()),
        },
        Named {
            name: "skip".into(),
            kind: InputType::String,
            required: false,
            option: Some("--skip".into()),
        },
        Named {
            name: "empty".into(),
            kind: InputType::String,
            required: true,
            option: None,
        },
        Named {
            name: "enabled".into(),
            kind: InputType::Boolean,
            required: true,
            option: None,
        },
        Named {
            name: "integer".into(),
            kind: InputType::Integer,
            required: true,
            option: None,
        },
        Named {
            name: "number".into(),
            kind: InputType::Number,
            required: true,
            option: None,
        },
        Fixed("--".into()),
        Named {
            name: "literal".into(),
            kind: InputType::String,
            required: true,
            option: None,
        },
    ]);
    let title = "한글 \"value\" and a trailing \\";
    let mut programs = SavedPrograms::default();
    programs.save(ID.into(), definition).unwrap();
    let prepared = programs
        .prepare(
            ID,
            &inputs(json!({
                "literal": "--leading & literal",
                "integer": -2147483647.0,
                "number": 1.25,
                "empty": "",
                "title": title,
                "enabled": false
            })),
        )
        .unwrap();
    let outcome = programs
        .launch(prepared, deadline(), || true)
        .unwrap()
        .observe();
    assert_eq!(outcome, ProgramOutcome::Confirmed(SuccessProof::Completed));
    let expected = [
        probe::windows_user().unwrap(),
        "--title".into(),
        title.into(),
        "".into(),
        "false".into(),
        "-2147483647".into(),
        "1.25".into(),
        "--".into(),
        "--leading & literal".into(),
    ];
    assert_eq!(fixture.receipt(), expected.join("\0"));
}

#[test]
fn provider_manifest_publishes_only_opted_in_commands_and_fences_edits() {
    let fixture = Fixture::new();
    let path = fixture.root.join("commands.json");
    let mut document = json!({
        "device": "Office PC",
        "feedback": "quiet",
        "programs": [
            {
                "id": "disabled", "description": "Disabled by default",
                "executable": fixture.executable, "success": "started"
            },
            {
                "id": "probe", "description": "Record one label",
                "executable": fixture.executable, "success": "completed",
                "allow_paired_invocation": true,
                "arguments": [
                    {"type":"fixed", "value":fixture.receipt},
                    {"type":"fixed", "value":""},
                    {"type":"fixed", "value":"0"},
                    {"type":"named","name":"label","value_type":"string","required":true}
                ]
            }
        ]
    });
    fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    let catalog = saved_program_catalog::ProgramCatalog::load_file(path.clone()).unwrap();
    let [description] = catalog.descriptions() else {
        panic!("expected one opted-in command")
    };
    assert_eq!(description["id"], "probe");
    assert_eq!(description["saved_program"]["confirmation"], "inherit");
    assert_eq!(description["saved_program"]["feedback"], "quiet");
    assert!(!description.to_string().contains("local probe.exe"));
    let args = inputs(json!({"label":"two words"}));
    assert_eq!(
        catalog.launch("probe", &args, deadline(), || false).err(),
        Some(ProgramError::Unavailable)
    );
    assert_eq!(fixture.starts(), 0);
    let invocation = catalog.launch("probe", &args, deadline(), || true).unwrap();
    let result =
        saved_program_catalog::settle(json!({"result":"rejected"}), Ok(invocation.observe()));
    assert_eq!(
        result,
        json!({"result":"executed","output":{"status":"completed"}})
    );
    assert_eq!(fixture.receipt().split('\0').next_back(), Some("two words"));
    {
        use std::os::windows::fs::OpenOptionsExt;
        let _locked = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert_eq!(
            catalog.launch("probe", &args, deadline(), || true).err(),
            Some(ProgramError::Unavailable)
        );
    }
    document["programs"][1]["allow_paired_invocation"] = json!(false);
    fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    assert_eq!(
        catalog.launch("probe", &args, deadline(), || true).err(),
        Some(ProgramError::DefinitionChanged)
    );
    assert_eq!(fixture.starts(), 1);
}

#[test]
fn shortcuts_keep_the_program_manifest_readable_and_accept_no_call_arguments() {
    let fixture = Fixture::new();
    let program_path = fixture.root.join("commands.json");
    let path = fixture.root.join("shortcuts.json");
    let target = fixture.root.join("local-target.exe");
    fs::write(
        &program_path,
        serde_json::to_vec(&json!({
            "device": "Office PC",
            "programs": [{
                "id": "log", "description": "Write a log", "executable": fixture.executable,
                "allow_paired_invocation": true, "success": "started"
            }],
        }))
        .unwrap(),
    )
    .unwrap();
    let document = json!({
        "device": "Office PC", "feedback": "sound",
        "shortcuts": [{
            "id": "cue", "description": "Send the cue",
            "keys": [17, 119], "target_executable": target,
            "allow_paired_invocation": true
        }, {
            "id": "private_cue", "description": "Send the private cue", "keys": [119]
        }]
    });
    fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    let legacy = saved_program_catalog::ProgramCatalog::load_file(program_path).unwrap();
    assert_eq!(legacy.descriptions().len(), 1);
    assert_eq!(legacy.descriptions()[0]["id"], "log");
    assert_eq!(
        legacy.launch("cue", &Map::new(), deadline(), || true).err(),
        Some(ProgramError::Unavailable),
    );

    let current =
        saved_shortcut_catalog::ShortcutCatalog::load_file(path.clone(), legacy.descriptions())
            .unwrap();
    let [descriptor] = current.descriptions() else {
        panic!("expected one opted-in shortcut");
    };
    assert_eq!(descriptor["saved_program"]["success"], "dispatched");
    assert_eq!(descriptor["saved_program"]["feedback"], "sound");
    assert_eq!(descriptor["tool"]["parameters"]["properties"], json!({}));
    assert!(!descriptor.to_string().contains("local-target.exe"));
    assert_eq!(
        current
            .prepare("cue", &inputs(json!({"keys":"12"})), deadline())
            .err(),
        Some(ProgramError::InvalidInputs),
    );
    assert_eq!(
        current.prepare("cue", &Map::new(), deadline()).err(),
        Some(ProgramError::Unavailable),
    );
    fs::write(path, b"{}").unwrap();
    assert_eq!(
        current.prepare("cue", &Map::new(), deadline()).err(),
        Some(ProgramError::DefinitionChanged),
    );
}

#[test]
fn changed_prepared_shortcut_posts_no_keys_and_new_registration_posts_new_keys() {
    use windows::{
        core::w,
        Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, PeekMessageW, MSG, PM_REMOVE, WM_KEYDOWN, WM_KEYUP,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
        },
    };
    // The test owns a separate nonactivating window and reads only its key messages.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("Kiki shortcut test"),
            WS_POPUP | WS_VISIBLE,
            -10000,
            -10000,
            1,
            1,
            None,
            None,
            None,
            None,
        )
    }
    .unwrap();
    let keys = || {
        let mut messages = Vec::new();
        let mut message = MSG::default();
        // SAFETY: the window belongs to this test thread and the output is initialized.
        while unsafe { PeekMessageW(&mut message, window, WM_KEYDOWN, WM_KEYUP, PM_REMOVE) }
            .as_bool()
        {
            messages.push((message.message, message.wParam.0));
        }
        messages
    };
    let fixture = Fixture::new();
    let path = fixture.root.join("shortcuts.json");
    let save = |key| {
        fs::write(&path, serde_json::to_vec(&json!({
        "device":"Desk","shortcuts":[{"id":"cue","description":"Test key","allow_paired_invocation":true,
        "keys":[key],"target_executable":std::env::current_exe().unwrap()}]
    })).unwrap()).unwrap()
    };
    save(119);
    let first = saved_shortcut_catalog::ShortcutCatalog::load_file(path.clone(), &[]).unwrap();
    let prepared = first.prepare("cue", &Map::new(), deadline()).unwrap();
    save(120);
    assert_eq!(
        prepared.verify_for_dispatch().dispatch(),
        Err(saved_shortcuts::DispatchError::DefinitionChanged)
    );
    assert!(keys().is_empty());
    let current = saved_shortcut_catalog::ShortcutCatalog::load_file(path.clone(), &[]).unwrap();
    let checked = current
        .prepare("cue", &Map::new(), deadline())
        .unwrap()
        .verify_for_dispatch();
    // A successful check keeps the exact manifest open until dispatch.
    assert!(fs::write(&path, b"replacement").is_err());
    checked.dispatch().unwrap();
    assert_eq!(keys(), vec![(WM_KEYDOWN, 120), (WM_KEYUP, 120)]);
    fs::write(&path, b"replacement").unwrap();
    // SAFETY: this thread created and exclusively owns the window.
    unsafe { DestroyWindow(window) }.unwrap();
}

#[test]
fn replacement_executable_at_the_same_path_requires_a_fresh_shortcut_publication() {
    let fixture = Fixture::new();
    let path = fixture.root.join("shortcuts.json");
    let target = fixture.root.join("target.exe");
    fs::copy(&fixture.executable, &target).unwrap();
    fs::write(
        &path,
        serde_json::to_vec(&json!({
            "device": "Office PC",
            "shortcuts": [{
                "id": "cue", "description": "Send the cue",
                "keys": [119], "target_executable": target, "allow_paired_invocation": true
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    let catalog = saved_shortcut_catalog::ShortcutCatalog::load_file(path.clone(), &[]).unwrap();
    fs::rename(&target, fixture.root.join("prior-target.exe")).unwrap();
    fs::copy(&fixture.executable, &target).unwrap();
    assert_eq!(
        catalog.prepare("cue", &Map::new(), deadline()).err(),
        Some(ProgramError::TargetChanged)
    );
    let refreshed = saved_shortcut_catalog::ShortcutCatalog::load_file(path, &[]).unwrap();
    assert_eq!(
        refreshed.prepare("cue", &Map::new(), deadline()).err(),
        Some(ProgramError::Unavailable)
    );
    fs::write(&target, b"updated contents in the same file").unwrap();
    assert_eq!(
        refreshed.prepare("cue", &Map::new(), deadline()).err(),
        Some(ProgramError::TargetChanged)
    );
}

#[test]
fn start_can_be_confirmed_while_the_process_is_still_held() {
    let fixture = Fixture::new();
    let mut programs = SavedPrograms::default();
    programs
        .save(
            ID.into(),
            fixture.definition(SuccessProof::Started, true, 7),
        )
        .unwrap();
    let prepared = programs.prepare(ID, &Map::new()).unwrap();
    assert_eq!(
        programs
            .launch(prepared, deadline(), || true)
            .unwrap()
            .observe(),
        ProgramOutcome::Confirmed(SuccessProof::Started)
    );
    assert!(!fixture.release.exists());
    assert_eq!(fixture.receipt(), probe::windows_user().unwrap());
}

#[test]
fn completion_distinguishes_nonzero_exit_from_confirmation() {
    let fixture = Fixture::new();
    let mut programs = SavedPrograms::default();
    programs
        .save(
            ID.into(),
            fixture.definition(SuccessProof::Completed, false, 7),
        )
        .unwrap();
    let prepared = programs.prepare(ID, &Map::new()).unwrap();
    assert_eq!(
        programs
            .launch(prepared, deadline(), || true)
            .unwrap()
            .observe(),
        ProgramOutcome::FailedExit(Some(7))
    );
}

#[test]
fn kernel_rejection_is_reported_as_start_failure() {
    let fixture = Fixture::new();
    fs::write(&fixture.executable, "not a Windows image").unwrap();
    let mut programs = SavedPrograms::default();
    programs
        .save(
            ID.into(),
            fixture.definition(SuccessProof::Started, false, 0),
        )
        .unwrap();
    let prepared = programs.prepare(ID, &Map::new()).unwrap();
    assert_eq!(
        programs.launch(prepared, deadline(), || true).err(),
        Some(ProgramError::StartFailed)
    );
    assert!(!fixture.receipt.exists());
}

#[test]
fn completion_timeout_is_final_even_if_the_original_process_can_finish() {
    let fixture = Fixture::new();
    let mut programs = SavedPrograms::default();
    programs
        .save(
            ID.into(),
            fixture.definition(SuccessProof::Completed, true, 0),
        )
        .unwrap();
    let prepared = programs.prepare(ID, &Map::new()).unwrap();
    let invocation = programs
        .launch(prepared, Instant::now() + Duration::from_secs(2), || true)
        .unwrap();
    let receipt = fixture.receipt();
    assert_eq!(
        invocation.observe(),
        ProgramOutcome::Unconfirmed(SuccessProof::Completed)
    );
    fs::write(&fixture.release, []).unwrap();
    let limit = deadline();
    while !fixture.receipt.with_extension("finished").exists() {
        assert!(Instant::now() < limit, "original process did not finish");
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(fixture.receipt(), receipt);
    assert_eq!(fixture.starts(), 1);
}

#[test]
fn opt_in_definition_edits_and_deadlines_gate_spawn() {
    let fixture = Fixture::new();
    let mut programs = SavedPrograms::default();
    let mut disabled = fixture.definition(SuccessProof::Completed, false, 0);
    disabled.allow_paired_invocation = false;
    programs.save(ID.into(), disabled).unwrap();
    assert_eq!(
        programs.prepare(ID, &Map::new()).err(),
        Some(ProgramError::Unavailable)
    );

    programs
        .save(
            ID.into(),
            fixture.definition(SuccessProof::Completed, false, 0),
        )
        .unwrap();
    let before_edit = programs.prepare(ID, &Map::new()).unwrap();
    programs
        .save(
            ID.into(),
            fixture.definition(SuccessProof::Started, false, 0),
        )
        .unwrap();
    assert_eq!(
        programs.launch(before_edit, deadline(), || true).err(),
        Some(ProgramError::DefinitionChanged)
    );
    let expired = programs.prepare(ID, &Map::new()).unwrap();
    assert_eq!(
        programs.launch(expired, Instant::now(), || true).err(),
        Some(ProgramError::DeadlineElapsed)
    );
    let removed = programs.prepare(ID, &Map::new()).unwrap();
    let empty_catalog = SavedPrograms::default();
    assert_eq!(
        empty_catalog.launch(removed, deadline(), || true).err(),
        Some(ProgramError::DefinitionChanged)
    );
    assert!(!fixture.receipt.exists());
    assert_eq!(fixture.starts(), 0);
}

#[test]
fn saved_program_runs_after_in_place_content_change() {
    use std::io::Write;

    assert_updated_program_runs(|fixture| {
        // Append to the image without replacing the file or changing its code.
        fs::OpenOptions::new()
            .append(true)
            .open(&fixture.executable)
            .unwrap()
            .write_all(b"updated")
            .unwrap();
    });
}

#[test]
fn saved_program_runs_after_same_path_replacement() {
    assert_updated_program_runs(|fixture| {
        let previous = fixture.root.join("previous.exe");
        fs::rename(&fixture.executable, &previous).unwrap();
        fs::copy(previous, &fixture.executable).unwrap();
    });
}

fn assert_updated_program_runs(update: impl FnOnce(&Fixture)) {
    let fixture = Fixture::new();
    let mut programs = SavedPrograms::default();
    programs
        .save(
            ID.into(),
            fixture.definition(SuccessProof::Completed, false, 0),
        )
        .unwrap();
    let prepared = programs.prepare(ID, &Map::new()).unwrap();
    update(&fixture);
    assert_eq!(
        programs
            .launch(prepared, deadline(), || true)
            .unwrap()
            .observe(),
        ProgramOutcome::Confirmed(SuccessProof::Completed)
    );
    assert_eq!(fixture.starts(), 1);
}

#[test]
fn invalid_inputs_and_missing_or_unsupported_targets_never_spawn() {
    let fixture = Fixture::new();
    let mut definition = fixture.definition(SuccessProof::Completed, false, 0);
    definition.arguments.extend([
        Named {
            name: "count".into(),
            kind: InputType::Integer,
            required: true,
            option: None,
        },
        Named {
            name: "text".into(),
            kind: InputType::String,
            required: false,
            option: None,
        },
    ]);
    let mut programs = SavedPrograms::default();
    programs.save(ID.into(), definition).unwrap();
    for value in [
        json!({}),
        json!({"count": true}),
        json!({"count": 1.5}),
        json!({"count": 2147483648_u64}),
        json!({"count": 1, "other": "unknown"}),
        json!({"count": 1, "text": null}),
        json!({"count": 1, "text": "nul\0character"}),
        json!({"count": 1, "text": "a".repeat(4097)}),
    ] {
        assert_eq!(
            programs.prepare(ID, &inputs(value)).err(),
            Some(ProgramError::InvalidInputs)
        );
    }

    let prepared = programs.prepare(ID, &inputs(json!({"count": 1}))).unwrap();
    fs::rename(&fixture.executable, fixture.root.join("old.exe")).unwrap();
    assert_eq!(
        programs.launch(prepared, deadline(), || true).err(),
        Some(ProgramError::TargetUnavailable)
    );
    for target in [
        "probe.exe",
        r"\\server\share\probe.exe",
        r"C:\probe.bat",
        r"C:\cmd.exe",
    ] {
        let mut definition = fixture.definition(SuccessProof::Completed, false, 0);
        definition.executable = target.into();
        assert_eq!(
            programs.save(ID.into(), definition),
            Err(ProgramError::UnsupportedTarget)
        );
    }
    assert!(!fixture.receipt.exists());
    assert_eq!(fixture.starts(), 0);
}
