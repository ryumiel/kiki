//! RAII guard for safe env-var mutation in `#[serial_test::serial]` tests.

use std::ffi::OsString;

/// Saves the current value of an environment variable and restores it on drop.
///
/// # Safety contract
///
/// Every test that uses this guard **must** be annotated with
/// `#[serial_test::serial]` so that no other test in the same binary can
/// mutate the process environment concurrently.
pub struct EnvVarGuard {
    key: &'static str,
    previous: Option<OsString>,
}

impl EnvVarGuard {
    /// Save the current value (if any) of `key`, then set it to `value`.
    pub fn set(key: &'static str, value: &str) -> Self {
        let previous = std::env::var_os(key);
        // SAFETY: Callers must ensure this runs under `#[serial_test::serial]`
        // so no other test in the binary can mutate the environment concurrently.
        unsafe { std::env::set_var(key, value) };
        Self { key, previous }
    }

    /// Save the current value (if any) of `key`, then remove it from the
    /// environment.
    pub fn unset(key: &'static str) -> Self {
        let previous = std::env::var_os(key);
        // SAFETY: Same invariant as `EnvVarGuard::set`.
        unsafe { std::env::remove_var(key) };
        Self { key, previous }
    }
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        // SAFETY: Same invariant as `EnvVarGuard::set`.
        match &self.previous {
            Some(value) => unsafe { std::env::set_var(self.key, value) },
            None => unsafe { std::env::remove_var(self.key) },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[serial_test::serial]
    fn restores_absence_when_originally_unset() {
        const KEY: &str = "KIKI_TEST_GUARD_ABSENCE_PROBE";
        // SAFETY: serial-test-only; other tests do not use this key.
        unsafe {
            std::env::remove_var(KEY);
        }
        assert!(std::env::var(KEY).is_err());
        {
            let _g = EnvVarGuard::set(KEY, "temp-value");
            assert_eq!(std::env::var(KEY).as_deref(), Ok("temp-value"));
        }
        assert!(
            std::env::var(KEY).is_err(),
            "guard must restore absence when originally unset",
        );
    }

    #[test]
    #[serial_test::serial]
    fn restores_prior_value_when_originally_set() {
        const KEY: &str = "KIKI_TEST_GUARD_PRIOR_PROBE";
        // SAFETY: serial-test-only.
        unsafe {
            std::env::set_var(KEY, "original");
        }
        {
            let _g = EnvVarGuard::set(KEY, "override");
            assert_eq!(std::env::var(KEY).as_deref(), Ok("override"));
        }
        assert_eq!(
            std::env::var(KEY).as_deref(),
            Ok("original"),
            "guard must restore the prior value, not leave the override in place",
        );
        // SAFETY: serial-test-only cleanup.
        unsafe {
            std::env::remove_var(KEY);
        }
    }
}
