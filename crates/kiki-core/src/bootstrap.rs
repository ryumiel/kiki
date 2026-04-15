//! Process-startup orchestration layer.
//!
//! This module owns helpers that compose `AppPaths` + registry reads into
//! a single canonical resolve at the process edge. Downstream subsystems
//! (`RuntimeWiring`, `CoreRuntime`, preflight probes, CLI handlers) receive
//! the already-resolved values and never re-read the environment.

use crate::config_registry::NetworkConfig;
use crate::paths::AppPaths;
use std::io;

/// Resolve the single `NetworkConfig` snapshot for this process.
///
/// Calls `AppPaths::resolve()` and, on success, delegates to
/// `NetworkConfig::from_env(Some(&paths.env_file()))`. On failure,
/// emits one canonical `log::warn!` and delegates to
/// `NetworkConfig::from_env(None)` so process-env overrides still apply
/// while the `.env` layer is skipped.
///
/// This is the one helper every entry point (desktop preflight, CLI
/// handlers, headless `runtime::run` caller) uses to obtain a
/// `NetworkConfig`. The resulting value is threaded into
/// `RuntimeWiring::new` and `runtime::run` — no subsystem below the
/// entry point re-resolves.
pub fn resolve_network_config() -> NetworkConfig {
    resolve_network_config_with_reporter(AppPaths::resolve(), &|msg| log::warn!("{msg}"))
}

/// Pure decision core for `resolve_network_config`, exposed crate-private
/// for testability. Given the outcome of `AppPaths::resolve`, emits the
/// canonical warn message via `reporter` on the error branch and returns
/// the appropriate `NetworkConfig`.
///
/// The closure seam avoids `log::Log` global registration and its
/// one-shot hazards — tests assert on the exact canonical message by
/// passing a capturing closure, and the production wrapper passes a
/// closure that forwards to `log::warn!`.
pub(crate) fn resolve_network_config_with_reporter(
    paths: io::Result<AppPaths>,
    reporter: &dyn Fn(&str),
) -> NetworkConfig {
    match paths {
        Ok(paths) => NetworkConfig::from_env(Some(&paths.env_file())),
        Err(source) => {
            reporter(&format!(
                "AppPaths::resolve failed ({source}); process-env overrides still apply, \
                 but values in the app-data .env will not be honored"
            ));
            NetworkConfig::from_env(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::{AppMode, AppPaths};
    use std::cell::RefCell;
    use std::path::PathBuf;

    /// RAII guard that removes a process env var and restores the prior
    /// state on drop. Mirrors the pattern in `config_registry.rs`'s test
    /// module; duplicated here because that one is private to its module.
    /// Tests using this guard MUST also carry `#[serial_test::serial]` so
    /// they don't race each other or other env-mutating tests in the crate.
    struct EnvGuard {
        key: &'static str,
        previous: Option<std::ffi::OsString>,
    }

    impl EnvGuard {
        fn unset(key: &'static str) -> Self {
            let previous = std::env::var_os(key);
            std::env::remove_var(key);
            Self { key, previous }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match self.previous.take() {
                Some(val) => std::env::set_var(self.key, val),
                None => std::env::remove_var(self.key),
            }
        }
    }

    /// RAII guard that recursively removes its directory on drop. Used
    /// so test tempdirs are cleaned up even if an assertion panics.
    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Construct a synthetic `AppPaths` rooted at the given directory.
    /// Matches the pattern used in `kiki-tools/src/cli/standalone.rs`'s
    /// `test_paths()` helper — all fields are `pub`, so direct struct
    /// literals are the idiomatic way to build test fixtures.
    fn test_paths(root: PathBuf) -> AppPaths {
        AppPaths {
            root: root.clone(),
            config: root.join("config"),
            logs: root.join("logs"),
            dcs_backups: root.join("dcs-backups"),
            dcs_patcher: root.join("dcs-patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: AppMode::Custom(root),
        }
    }

    /// Unique tempdir for a test — avoids cross-test collision even under
    /// `cargo test`'s default parallel runner. Matches the naming scheme
    /// used by `unique_missing_env_path` in `config_registry.rs` tests.
    fn unique_tempdir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock after UNIX_EPOCH")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("kiki-bootstrap-{tag}-{nanos}"));
        std::fs::create_dir_all(&dir).expect("create tempdir");
        dir
    }

    #[test]
    #[serial_test::serial]
    fn test_resolve_network_config_with_reporter_ok_uses_env_file() {
        // Ok arm: the reporter must not fire, and the config must reflect
        // the file-layer values for a concrete .env. Write one known value
        // into a real env file, point AppPaths at it, and assert the
        // resolved config picks up the file value.
        //
        // `#[serial_test::serial]` + `EnvGuard::unset` guarantees
        // `CORE_HTTP_PORT` is not set in the process environment — without
        // this, the precedence rule (process env > .env) would mask the
        // .env file read and the assertion would be non-deterministic.
        let _g_http = EnvGuard::unset("CORE_HTTP_PORT");

        let dir = unique_tempdir("ok-uses-envfile");
        let _dir_guard = TempDirGuard(dir.clone());
        let config_dir = dir.join("config");
        std::fs::create_dir_all(&config_dir).expect("create config dir");
        std::fs::write(config_dir.join(".env"), "CORE_HTTP_PORT=9001\n").expect("write .env");

        let reported = RefCell::new(Vec::<String>::new());
        let cfg = resolve_network_config_with_reporter(Ok(test_paths(dir.clone())), &|msg| {
            reported.borrow_mut().push(msg.to_string())
        });

        assert!(
            reported.borrow().is_empty(),
            "Ok arm must not invoke the reporter",
        );
        // The .env file's CORE_HTTP_PORT flows through. Other fields fall
        // back to registered defaults since the file only sets http_port
        // and no process env is forced here.
        assert_eq!(cfg.http_port, 9001);
    }

    #[test]
    fn test_resolve_network_config_with_reporter_err_emits_canonical_warn() {
        // Err arm: the reporter fires exactly once with the canonical
        // message. The returned config reflects the None arm (registered
        // defaults absent process env).
        let reported = RefCell::new(Vec::<String>::new());
        let cfg = resolve_network_config_with_reporter(
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "simulated AppPaths failure",
            )),
            &|msg| reported.borrow_mut().push(msg.to_string()),
        );

        let reported = reported.borrow();
        assert_eq!(reported.len(), 1, "Err arm must invoke the reporter once");
        let msg = &reported[0];
        assert!(
            msg.contains("AppPaths::resolve failed"),
            "canonical message must identify the failure: {msg:?}",
        );
        assert!(
            msg.contains("simulated AppPaths failure"),
            "canonical message must include the underlying error: {msg:?}",
        );
        assert!(
            msg.contains("process-env overrides still apply"),
            "canonical message must state the precedence guarantee: {msg:?}",
        );
        assert!(
            msg.contains("values in the app-data .env will not be honored"),
            "canonical message must state what is lost: {msg:?}",
        );

        // Sanity: the config is well-formed. Assertions are intentionally
        // shape-only — `from_env(None)` skips the `.env` file layer but
        // still reads process env, so any concrete value check would
        // couple to the test-runner's environment and race with
        // concurrent env-mutating tests. The four substring checks above
        // are the real coverage for this arm.
        assert!(!cfg.bind_host.is_empty(), "bind_host must be populated");
        assert!(cfg.http_port > 0, "http_port must be populated");
    }
}
