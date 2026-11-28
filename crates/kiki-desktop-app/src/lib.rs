//! Shared desktop assembly. Product crates own the generated Tauri build context.

// The product binary owns the self-spawning native harness, including when
// Cargo checks every target explicitly.
#[cfg(all(not(target_os = "ios"), not(test)))]
include!("../../kiki-desktop/src/desktop_app.rs");
