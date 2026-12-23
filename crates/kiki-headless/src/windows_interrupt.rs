use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::BOOL;
use windows::Win32::System::Console::{
    GenerateConsoleCtrlEvent, GetConsoleProcessList, SetConsoleCtrlHandler, CTRL_C_EVENT,
};
use windows::Win32::System::Threading::CREATE_NEW_CONSOLE;

const CHILD: &str = "KIKI_HEADLESS_INTERRUPT_CASE";
static DELIVERED: AtomicUsize = AtomicUsize::new(0);
static SHUTDOWN: OnceLock<Instant> = OnceLock::new();

// Installed after Tokio. Observe dispatch, then pass the event on unhandled.
unsafe extern "system" fn observe(event: u32) -> BOOL {
    if event == CTRL_C_EVENT {
        DELIVERED.fetch_add(1, Ordering::SeqCst);
    }
    BOOL(0)
}

fn interrupt(number: usize) {
    let mut ids = [0; 2];
    // SAFETY: The binding supplies the length of the writable process buffer.
    assert_eq!(unsafe { GetConsoleProcessList(&mut ids) }, 1);
    assert_eq!(ids[0], std::process::id());
    // SAFETY: Clear the inherited Ctrl+C ignore flag only in this child.
    unsafe { SetConsoleCtrlHandler(None, false) }.unwrap();
    // SAFETY: Only the child occupies this new console. Group zero targets
    // this console; Windows cannot target an individual PID with CTRL_C_EVENT.
    unsafe { GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) }.unwrap();
    while DELIVERED.load(Ordering::SeqCst) < number {
        thread::sleep(Duration::from_millis(5));
    }
    eprintln!("Ctrl+C {number} delivered");
}

struct Probe {
    startup: bool,
    timeout: bool,
}

impl log::Log for Probe {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn flush(&self) {}

    fn log(&self, record: &log::Record<'_>) {
        let message = record.args().to_string();
        if self.startup && message.starts_with("Headless mode ready.") {
            panic!("startup interrupt missed the wiring worker");
        }
        // The joystick decision runs synchronously on the wiring worker.
        // Hold it until shutdown starts so startup cannot publish readiness.
        if (self.startup && message.starts_with("KIKI_DISABLE_JOYSTICK_LISTENER set"))
            || (!self.startup && message.starts_with("Headless mode ready."))
        {
            eprintln!("{message}");
            // SAFETY: The callback has process lifetime and only updates an atomic.
            unsafe { SetConsoleCtrlHandler(Some(observe), true) }.unwrap();
            interrupt(1);
            if self.startup {
                while SHUTDOWN.get().is_none() {
                    thread::sleep(Duration::from_millis(5));
                }
            }
        } else if message == "Shutting down..." {
            SHUTDOWN.set(Instant::now()).unwrap();
            eprintln!("{message}");
        } else if message == "Telemetry consumer shutting down" {
            // Only reached after Quit broadcasts stop. Retirement must join
            // this very task. Leave the timer driver free to expire the wait.
            tokio::task::block_in_place(|| {
                eprintln!("{message} Holding join");
                thread::sleep(Duration::from_millis(1500));
                interrupt(2);
                thread::sleep(Duration::from_millis(if self.timeout { 7000 } else { 300 }));
                eprintln!("Releasing join");
            });
        } else if message == "Headless cleanup unconfirmed" {
            eprintln!("{message}");
        }
    }
}

fn run_child(case: &str) {
    thread::spawn(|| {
        thread::sleep(Duration::from_secs(30));
        std::process::exit(99);
    });
    let timeout = case.ends_with("timeout");
    log::set_boxed_logger(Box::new(Probe {
        startup: case.starts_with("startup"),
        timeout,
    }))
    .unwrap();
    log::set_max_level(log::LevelFilter::Info);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let outcome = runtime.block_on(super::run_normal()).unwrap();
    let elapsed = SHUTDOWN.get().unwrap().elapsed();
    eprintln!("Quit result: {outcome:?} after {elapsed:?}");
    assert_eq!(DELIVERED.load(Ordering::SeqCst), 2);
    if timeout {
        assert!((Duration::from_secs(5)..Duration::from_secs(6)).contains(&elapsed));
    }
    super::finish(outcome).unwrap();
}

#[test]
#[ignore = "requires private Windows consoles and free Headless service ports"]
fn repeated_ctrl_c() {
    if let Ok(case) = std::env::var(CHILD) {
        return run_child(&case);
    }
    for phase in ["startup", "ready"] {
        for ending in ["release", "timeout"] {
            let case = format!("{phase}-{ending}");
            let exe = std::env::current_exe().unwrap();
            // Match the protected storage ancestry required by ConfigurationOwner.
            let data = tempfile::tempdir_in(std::env::var_os("APPDATA").unwrap()).unwrap();
            let output = Command::new(exe)
                .creation_flags(CREATE_NEW_CONSOLE.0)
                .args([
                    "--ignored",
                    "--exact",
                    "windows_interrupt::repeated_ctrl_c",
                    "--nocapture",
                ])
                .env(CHILD, &case)
                .env("KIKI_DATA_DIR", data.path().join("data"))
                .env("KIKI_DISABLE_JOYSTICK_LISTENER", "1")
                .env("CORE_BIND_ADDR", "127.0.0.1")
                .output()
                .unwrap();
            let logs = String::from_utf8_lossy(&output.stderr);
            let timeout = ending == "timeout";
            eprintln!("{case}: {:?}\n{logs}", output.status.code());
            assert_eq!(output.status.code(), Some(i32::from(timeout)));
            assert!(logs.contains("Holding join"));
            assert!(logs.contains("Ctrl+C 2 delivered"));
            assert_eq!(logs.contains("Releasing join"), !timeout);
            assert_eq!(logs.contains("Headless cleanup unconfirmed"), timeout);
        }
    }
}
