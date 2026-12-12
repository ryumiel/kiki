# Shared Desktop application assembly

This internal Rust library compiles the common Windows and macOS application
assembly used by the three [Desktop product targets](../kiki-desktop/Cargo.toml).
It selects the product role, assembles Tauri commands and event handlers, and
coordinates the role's services and lifecycle.

The [product entry point](../kiki-desktop/src/lib.rs) passes the executable
target name and a Tauri context factory to
[`run_desktop_with_context`](../kiki-desktop/src/desktop_app.rs).
The [Desktop product crate](../kiki-desktop/src/README.md) owns the generated
Tauri context, embedded frontend and package resources, and the binary test
harness. The iOS library takes its own entry path in that crate.

To run the assembly, follow the [Desktop quickstart](../kiki-desktop/src/README.md#quickstart).
Use the [product binary harness](../kiki-desktop/src/README.md#native-test-diagnostics)
for native tests. This [library](Cargo.toml) has no test target of its own.
