# ADR-016: Single NetworkConfig Resolve Per Process

## Context

PR #139 introduced `CORE_HTTP_PORT` support and, while threading the registry read into the desktop preflight, also added a second `NetworkConfig::from_env` resolve in the Tauri `setup` closure alongside the existing one inside `RuntimeWiring::new`. The two resolves are deterministic and idempotent today — both run on the main thread in the same setup closure over the same process env and `.env` — but they invite drift the moment anyone adds a side effect to `from_env` or mutates process env between calls.

Three additional resolve sites emerged during that work at the CLI boundary:

- `kiki-desktop/src/main.rs` (Tauri preflight fallback)
- `kiki-cli/src/standalone.rs` (`resolve_core_network_for_cli`)
- `kiki-cli/src/main.rs` (`resolve_default_core_http_port`)

All three independently reached for the same pattern to express "no `.env` layer": `NetworkConfig::from_env(Path::new(""))`. The sentinel works because `read_env_entries` fast-paths on `!path.exists()`, but each callsite carries a paragraph of per-callsite justification for why passing an empty path is safe. Independent convergence of three authoring contexts on the same workaround — accompanied by per-site rationale comments — is the signal that the API shape is wrong, not the callers.

At the time, both `RuntimeWiring::new` for the Tauri GUI and `kiki_runtime::runtime::run` for the former `kiki-tools` launch path re-resolved `NetworkConfig` internally. Each entry point could enforce a single resolution locally, but callers could still resolve it again.

## Decision

One resolve per process, at the edge, threaded inward.

1. **`NetworkConfig::from_env(env_file: Option<&Path>)`** replaces the `&Path` signature. `None` skips the `.env` layer entirely; `Some(path)` preserves today's "read if exists, empty if not" behavior. The `Path::new("")` sentinel is deleted at every callsite.

2. **New `kiki_core::bootstrap` module** owns exactly one public function, `resolve_network_config() -> NetworkConfig`. It calls `AppPaths::resolve()`. On success it delegates to `from_env(Some(&paths.env_file()))`. On failure it emits one canonical `log::warn!` and delegates to `from_env(None)`. Every former resolve callsite collapses to one call to this function, except the `--simulate` entry in [the headless entry point](../../crates/kiki-headless/src/main.rs), which calls `NetworkConfig::from_env(None)` directly. This existing simulation path deliberately skips the application `.env` layer while retaining process-environment overrides and registered defaults. It resolves once before entering simulation and returns before normal bootstrap, so the exception concerns the resolver helper, not the one-resolve-per-process invariant. The module scope is intentionally narrow — one helper, one responsibility.

3. **The caller supplies the network snapshot or a one-shot resolver.** `RuntimeWiring::new` accepts a resolved `NetworkConfig`. Standalone Core startup acquires configuration ownership before resolving the snapshot shared by all listeners.

   With no subcommand, [kiki-cli](../../crates/kiki-cli/src/main.rs) passes `bootstrap::resolve_network_config` to [runtime::run](../../crates/kiki-runtime/src/runtime/cli.rs), which installs interrupt handling, acquires ownership and invokes the resolver once. Resolving earlier would allow an offline edit to change the saved port between resolution and acquisition. Normal [kiki-headless startup](../../crates/kiki-headless/src/main.rs) acquires ownership itself and passes the helper's result to [HeadlessApplication::start](../../crates/kiki-runtime/src/application.rs). The `--simulate` branch described above returns before this startup path.

4. **Closure-seam testability** for `resolve_network_config`'s fallback branch. A `pub(crate) fn resolve_network_config_with_reporter(paths: io::Result<AppPaths>, reporter: &dyn Fn(&str)) -> NetworkConfig` is the pure decision core; the public wrapper delegates with `&|msg| log::warn!("{msg}")`. Tests exercise both arms and assert the canonical warn message by injecting a capturing closure — no global logger state, no test ordering hazards.

## Rationale

Resolving once at process edges removes sentinel workarounds and prevents
configuration snapshots from diverging inside a running process.

## Rejected alternatives

- **Method on `NetworkConfig` (`NetworkConfig::resolve()`).** Most type-discoverable shape. Rejected in favor of the dedicated `bootstrap` module because `resolve()` couples `config_registry` to `paths` for orchestration logic that isn't `NetworkConfig`-specific, and because the `bootstrap` module leaves room for future process-startup helpers (data-dir resolution, session-dir resolution) without further crate-surface growth — 2026-04-16.

- **Method on `AppPaths` (`AppPaths::resolve_network_config()`).** Structurally confused — an `AppPaths`-namespaced API that doesn't require an `AppPaths` instance and in fact tolerates its own failure. The hazard should not own the tolerance — 2026-04-16.

- **Global `log::Log` capture harness for testing the fallback warn.** The `log` facade allows one-shot logger registration per process; `log::set_boxed_logger` cannot be replaced once set. Sharing that single registration across tests creates registration-collision and cross-test-interference hazards that would need `#[serial]` gating and a mutex-guarded buffer. The closure seam achieves the same assertion with no global state — 2026-04-16.

- **Separate PRs for (a) signature change and (b) entry-point threading.** Rejected because every production callsite needs both changes atomically — a signature-first PR would require temporary `from_env_compat(&Path)` adapters that the threading PR deletes. Pure churn — 2026-04-16.

- **Defer the headless-entry (`runtime::run`) threading to a follow-up issue.** Rejected because it would leave the single-resolve-per-process invariant half-applied and the design's mental model inconsistent across the two entry points — 2026-04-16.

## Consequences

**API shape becomes self-documenting.** `None` is the canonical way to opt out of the `.env` layer. No more per-callsite paragraphs explaining that an empty path is safe. Adding a new callsite that wants to skip `.env` doesn't require re-verifying `read_env_entries`'s fast-path behavior.

**Single authoritative `NetworkConfig` per process.** Every subsystem downstream of the entry point sees the same bind host and port set. Future drift hazards (side effects in `from_env`, process-env mutation between resolves) cannot introduce snapshot disagreement because there is only one snapshot.

**Observability of the fallback path becomes consistent.** Every site that previously logged differently (`log::warn!` with `[Preflight]`, `eprintln!` with `⚠ [tag]`, silent) now emits one canonical message through `log::warn!`. The CLI port resolver gains visibility (previously silent); the CLI doctor command moves from `eprintln!` to `log::warn!` — same destination (stderr via `env_logger` per [ADR-010](workspace-logging-convention.md)), now timestamped and level-tagged.

**Breaking API changes inside the workspace.** The original migration changed the signatures of `NetworkConfig::from_env`, `RuntimeWiring::new`, and `runtime::run`. With no external consumers at the time, the workspace (`kiki-core`, `kiki-runtime`, `kiki-desktop`, `kiki-tools`, plus test fixtures) could migrate in one PR. Splitting the change would have required temporary adapters that the follow-up PR would immediately delete.

**`resolve_core_network_for_cli`'s `command_tag` parameter becomes dead weight** once the canonical log message drops per-site tagging. The parameter is removed; the function becomes a 1-line delegator or is deleted in favor of direct `bootstrap::resolve_network_config()` calls at its sites.

## Related

- [Issue #140](https://github.com/ryumiel/kiki/issues/140)
- [PR #139](https://github.com/ryumiel/kiki/pull/139)
- [ADR-010](workspace-logging-convention.md)
