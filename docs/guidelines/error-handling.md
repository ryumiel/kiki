# Error Handling Guideline

**Applies to:** All Rust crates in this workspace; the Rust↔TypeScript boundary in desktop/web frontends\
**Parent:** [code-review-guideline.md](code-review-guideline.md)

This document captures the error-handling policy this workspace has converged on, and — more importantly — the reasoning behind each rule. It is written to be portable: other Rust + TS-frontend projects should be able to adopt it by replacing project-specific crate names without rethinking the structure.

---

## 1) Why this document exists

Error handling in Rust has several equally idiomatic shapes. Library crates like `tokio`, `hyper`, `reqwest`, and `sqlx` all solve the same problem differently. Binaries like `cargo`, `ripgrep`, and `rust-analyzer` lean on `anyhow`. The ecosystem is not prescriptive — you must pick a position and defend it.

Without a written policy, a workspace drifts. One subsystem adds `anyhow`, another returns `Result<_, String>`, a third attaches `#[non_exhaustive]` to every enum "to be safe." Each decision looks reasonable in isolation; together they produce an error surface no reviewer can keep in their head.

This guideline exists to make the position explicit, so reviewers can reject drift with a concrete reference and authors can make consistent decisions without re-litigating each time.

---

## 2) Core principles

These are the non-negotiable rules. Every later section elaborates one of them.

1. **Typed `Result<T, E>` everywhere that crosses a crate boundary.** No `anyhow::Error` in library crates.
2. **One `error.rs` per crate.** Category-shaped (crate-wide concern), not module-shaped (one enum per file).
3. **Structured variants over string blobs.** Fields like `path: PathBuf`, `key: String`, `version: u32` — callers inspect them, they do not parse `Display` output.
4. **`#[source]` on every wrapped cause.** `io::Error`, `serde_json::Error`, native-lib errors attach as sources so the error chain is preserved for logging and tracing.
5. **Two cross-crate seams per process.** A **composition seam** (typed `#[from]` aggregation for bootstrap/wiring) and a **serialization seam** (stable wire contract exposed to TS). Each binary process has its own pair. Subsystems never import each other's error types; only these seams compose.
6. **`#[non_exhaustive]` only when SemVer matters.** This workspace has no published crates; the annotation is off by default.
7. **Decompose on caller-facing cohesion, not variant count.** Split an enum when variants fall into disjoint handling groups, or when a subsystem evolves at a different cadence — not at some magic number.

---

## 3) Typed errors and the `anyhow` rule

### The rule

No `anyhow::Error` in the public surface of any library crate. Errors that cross a crate boundary must be typed with `thiserror::Error`.

### Why

Typed errors let downstream code `match` on variants. In this workspace, the desktop UI derives stable wire codes by matching on `RuntimeError` variants; if that source were `anyhow::Error`, the codes would have to be parsed out of formatted message strings, which is brittle (wording drifts, tests pass while production breaks).

More broadly, a library's error type is an API. `anyhow::Error` declares "I do not want you to match on this" — which is fine for an application's `main()`, hostile for a library.

### Carve-outs

`anyhow` is **mandatory** at three seams and **recommended** at a fourth:

- **Log-and-die binary entrypoints** — **use `anyhow`**. A `main()` or subcommand that only prints the error and exits has no consumer that benefits from typed variants. `anyhow::Error` provides `.context()`, automatic source-chain `Display`, and backtrace capture that `Box<dyn std::error::Error>` lacks. `Box<dyn Error>` is **not** an acceptable substitute at this seam.
- **Examples (`examples/`)** — **use `anyhow`**. Readers want to see the feature, not a custom error hierarchy; `anyhow!` / `.context()` keep the example focused on what it demonstrates.
- **Build scripts (`build.rs`)** — **use `anyhow`**. `anyhow::Result<()>` is the conventional fail-fast choice; a custom error type at this seam adds cost with no value.
- **Test code (`#[cfg(test)]`, `tests/`)** — `anyhow` is **recommended** but not mandatory. `.unwrap()` / `.expect()` remain acceptable — tests are developer-facing and `cargo test` already surfaces panic chains.

### How to apply

If a binary crate grows a library surface (exported types, reusable helpers), the library surface returns typed errors even if `main()` wraps them in `anyhow` one layer up.

### 3.1) Current state

Binary entrypoints that log and exit (`kiki-cli`, `kiki-headless`, `terrain_preset_export`) use `anyhow::Result<()>`. Other binaries (`dcs-backup`, `dcs-patcher`, `vaicom_live_test`) use `ExitCode` directly with typed error handling and do not need anyhow.

Library APIs (`runtime::run()`, `AudioPlaybackSink::write_samples()`) retain `Box<dyn std::error::Error>` at intentional trait-object or erasure seams — these are not log-and-die entrypoints.

Examples return framework-specific result types (e.g. `eframe::Result<()>`). Build scripts do not return `Result`.

---

## 4) Decomposition: when and how to split

### The rule

Split a crate's error enum into subsystem sub-enums when variants fall into **disjoint caller-facing handling groups**, or when a subsystem has **independent evolution cadence** from the rest of the crate.

Do **not** split based on variant count alone. `std::io::ErrorKind` has over 40 variants and is fine — every caller handles it as a single vocabulary. Conversely, a 10-variant enum mixing `ConfigParse` and `NetworkTimeout` is poorly cohesive even though it is small.

### The shape

```rust
#[derive(Debug, thiserror::Error)]
pub enum CrateError {
    #[error(transparent)] SubsystemA(#[from] SubsystemAError),
    #[error(transparent)] SubsystemB(#[from] SubsystemBError),
    // small misc variants stay inline
    SomethingNarrow(String),
}
```

Two annotations earn their keep:

- **`#[error(transparent)]`** — the outer `Display` defers 100% to the inner error, so log output is unchanged. No `"CrateError: "` prefix, no rewrapping.
- **`#[from]`** — code returning `Result<_, CrateError>` can `?`-propagate a `SubsystemAError` without manual conversion.

### Why

A grab-bag enum couples unrelated subsystems: a reviewer editing audio code sees process errors in the same file. New variants have a crate-wide blast radius. Match sites grow long and flat.

Subsystem sub-enums localize change: adding a variant to `AudioError` affects only audio code. Match sites become two-level walks, which are shorter and easier to reason about. Subsystem modules own their error vocabulary instead of polluting a shared file.

### Do not introduce blanket `impl From<io::Error>` on sub-enums

When two sub-enums both derive `#[from] io::Error`, the outer enum cannot unify them — both paths conflict. More importantly, a bare `#[from] io::Error` loses context: you no longer know *which* file failed, only that some `io` error happened.

Wrap `io::Error` (and `serde_json::Error`, and native-lib errors) at the call site with a contextual variant:

```rust
pub enum SettingsError {
    Io { path: PathBuf, #[source] source: io::Error },
    Parse { path: PathBuf, #[source] source: serde_json::Error },
}
```

This is strictly better than `#[from] io::Error` in every case where context is available, and context is always available at the call site.

### Canonical examples

Two crates demonstrate this pattern:

- **`kiki-tools`**: `ToolsError` wraps `BackupError`, `CliError`, `LiveTestError`, `PatcherError`, and `PatcherOperationError`. Each sub-enum owns its `io::Error` wrapping via `{ action, path, source }` constructors.
- **`kiki-runtime`**: `RuntimeError` wraps `ProcessError`, `AudioError`, and `SettingsError`. Process lifecycle, audio hardware, and settings persistence evolve independently and have disjoint handling paths — the textbook decomposition signal. Three misc variants (`InvalidAircraftId`, `RioAudio`, `MissingTokioRuntime`) stay inline because they don't form a cohesive group.

---

## 5) The `#[non_exhaustive]` rule

### The rule

`#[non_exhaustive]` is **off by default** in this workspace. Apply it only to error types in crates that are published externally, exposed as plugin/FFI boundaries, or otherwise need SemVer stability for non-workspace consumers.

### Why

`#[non_exhaustive]` exists to let an externally-published crate add variants without breaking downstream `match` sites. The cost: downstream code *must* include a `_ =>` catch-all, because exhaustive matching is forbidden across the `#[non_exhaustive]` boundary.

In a workspace that is built atomically, that cost buys nothing. There are no external consumers to protect. The annotation only prevents the compiler from flagging a missing match arm when you add a variant — which is *precisely the check you want* inside a workspace.

Concrete failure mode this annotation produces: a human-written `_ =>` arm in a downstream match maps missing variants to a generic fallback (e.g. `code: "runtime_error"`). New variants silently join that fallback bucket. No compile error, no test failure, but the UI loses its specific error code and telemetry loses the ability to distinguish. The annotation feels like safety and is in fact a mechanism by which bugs ship.

### Re-evaluation triggers

Turn the annotation back on — per-type, with rationale — if any of these become true:

- A crate is published to crates.io or an internal package registry consumed by non-workspace code.
- A type crosses an FFI boundary, a plugin API, or a stable wire protocol where adding fields without notifying consumers would break them.
- A type is exposed as `pub` from a library whose SemVer contract the workspace formally commits to.

None of these currently apply in this workspace.

### Style note

An outer crate-public enum re-adding `#[non_exhaustive]` later is a small change. Adding it early "just in case" is a correctness regression today. Prefer correctness now; add protection when you actually have a contract to protect.

### Wrapping third-party `#[non_exhaustive]` errors

Many ecosystem error types are themselves `#[non_exhaustive]` — `io::Error` (via `io::ErrorKind`), `reqwest::Error`, `serde_json::Error`. Matching on them directly *requires* a `_ =>` arm by compiler rule; that requirement cannot be waived.

Two patterns are acceptable when a workspace error needs to wrap such a type:

1. **Match at the wrap site, where context is added.** A single `_ =>` arm at the point you construct a workspace variant. *Not* in a shared downstream code-mapping function where one wildcard hides a class of variants from every caller.

2. **Re-classify at the wrap point into workspace variants.** The richest error surface — downstream matches on the workspace variant stay exhaustive, and the `_ =>` boundary is confined to one site per wrap.

Concrete example — wrapping `io::Error` by classifying `io::ErrorKind`:

```rust
// Anti-pattern: one shared mapping function with a catch-all.
// Every future io::ErrorKind silently joins "io_error".
fn io_error_code(err: &io::Error) -> &'static str {
    match err.kind() {
        ErrorKind::NotFound => "not_found",
        ErrorKind::PermissionDenied => "permission_denied",
        _ => "io_error",
    }
}

// Preferred: classify at the wrap site where context is available.
// The `_ =>` is bounded to one construction site; downstream code
// matches exhaustively on SettingsError.
pub enum SettingsError {
    NotFound { path: PathBuf },
    PermissionDenied { path: PathBuf },
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

impl SettingsError {
    fn from_io(path: PathBuf, source: io::Error) -> Self {
        match source.kind() {
            ErrorKind::NotFound => Self::NotFound { path },
            ErrorKind::PermissionDenied => Self::PermissionDenied { path },
            _ => Self::Io { path, source },
        }
    }
}
```

Picking specifically which `ErrorKind` variants to promote to workspace variants is a caller-facing cohesion question (see §4): elevate the ones that branch differently upstream; leave the rest behind the opaque `Io` variant with full `#[source]` context.

---

## 6) The two seams

### The rule

Cross-crate error composition happens at **two seams per process** with different jobs. A workspace can have multiple binary processes (desktop, headless, CLIs); each process has its own composition seam at bootstrap and its own serialization seam at whatever surface it exposes to non-Rust code.

In this workspace:

- **Desktop process.** Composition: `WiringError`. Serialization: `DesktopCommandError` (at the Tauri command boundary).
- **CLI process (`kiki-tools`).** Composition: `CliError` (absorbs `RuntimeError`, `CoreError`, `DcsError`, `CommError`, `HttpClientError`). Serialization: plain-text printing to `stderr` before exit.
- **Headless process.** Symmetric to desktop; composition via `WiringError`.

**Composition seam.** A single typed enum at the bootstrap/wiring layer uses `#[from]` to absorb the error types of the subsystems it composes. Steady-state runtime errors do **not** flow through this seam — they stay in their own typed paths.

**Serialization seam.** At the Rust→non-Rust boundary, a serializable struct (e.g. `DesktopCommandError` — see section 7) converts typed internal errors into a stable wire contract. The struct's `Display` is human-facing; its serialized shape is machine-facing.

### Why

Without a rule about where composition happens, `#[from]` is a gravity well: every new subsystem that bubbles up anywhere adds a free `#[from]` to whichever enum happens to be in scope, and in a year that enum is a 30-variant god-enum with no cohesion. Naming the seam up-front lets reviewers reject drive-by `#[from]` impls that blur the boundary.

Two separate seams exist because they solve separate problems. The composition seam answers "how do I `?`-propagate errors from multiple typed subsystems during bootstrap?" The serialization seam answers "how do I expose these errors to a non-Rust consumer without leaking internal variants?" Collapsing them into one type (e.g. serializing the wiring enum directly) couples the wire format to internal refactors.

### How to apply

- Bootstrap-phase errors (setting up the process, loading config, wiring subsystems together) compose through the composition seam via `#[from]`.
- Runtime errors stay in their subsystem's typed path. A WebSocket handler returning `Result<_, ApiError>` does **not** convert to the wiring enum.
- Any UI-visible error converts through the serialization seam exactly once, at the `invoke`/command handler.

---

## 7) The UI boundary (Rust↔TS)

### The rule

Errors exposed to a TypeScript frontend pass through a single serializable struct whose shape is pinned by a contract test. The struct's error-classification fields (`kind`, `code`) are **ts-rs-exported enums**, not free-form strings.

### The shape

```rust
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum DesktopErrorKind {
    Runtime,
    Validation,
    Platform,
    Io,
    State,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum DesktopErrorCode {
    // one variant per distinct failure the UI may want to branch on
    AppPaths,
    ProcessSpawn,
    RioAlreadyRunning,
    AudioInputDeviceNotFound,
    // ...
}

#[derive(Debug, thiserror::Error, Serialize, TS)]
#[ts(export)]
#[error("{message}")]
pub struct DesktopCommandError {
    pub kind: DesktopErrorKind,
    pub code: DesktopErrorCode,
    pub message: String,
}
```

The `#[error("{message}")]` attribute on `DesktopCommandError` is deliberate: `message` is populated by `error.to_string()` at the `From` conversion site, which renders exactly what the internal error's `#[error("...")]` format string specifies — it does **not** automatically walk `source()`. The struct carries no `#[source]`, so there is no Rust-side source chain to preserve; `message` is a one-way serialization boundary.

Typed internal errors (`RuntimeError`, `WiringError`, etc.) have `From` impls that map each internal variant to a `DesktopErrorCode`. The frontend imports the ts-rs-generated bindings and does exhaustive `switch` on `code`.

### Why

Three properties matter at this boundary, and a different pattern handles each:

1. **Stable wire format across internal refactors.** Internal variant names churn; the UI does not re-deploy every time. The struct-with-classification-fields pattern acts as a translation layer: internal enums can split, rename, merge, or reshape freely as long as their `From<InternalError>` impl keeps producing the same `code` values.

2. **Typed contract rather than stringly-typed blob.** If `code` is `&'static str`, the frontend cannot exhaustively match — a typo on the Rust side (`"audio_input_device_not_fund"`) ships to production without a compile break. Making `code` a ts-rs-exported enum gives the frontend a closed set of values, exhaustive `switch` coverage, and compile-time rejection of typos on either side.

3. **Human-readable fallback.** `message` provides a display string for logs, toasts, and error screens. The UI never *parses* it — it uses `code` for logic and `message` for text. Whether `message` equals the raw internal `Display` or a redacted user-safe string depends on the project's threat model — see the next subsection.

This is the pattern ecosystems like `hyper` use internally (opaque `Error` + classification query methods) applied at the serialization boundary rather than at the Rust API surface. Internal code gets rich typed variants; the frontend gets a closed, stable union.

### 7.1) Current state

Both `DesktopErrorKind` and `DesktopErrorCode` are `#[derive(TS)]` enums defined in `crates/kiki-desktop/src/error.rs`. The ts-rs-generated TypeScript bindings live in `desktop/src/contracts/` and are checked into the repository. The frontend imports them and narrows `CommandError.kind` / `CommandError.code` to the generated union types.

The wire format is `{ "kind": "...", "code": "...", "message": "..." }` — identical before and after the promotion. `ts-rs` is a dependency of `kiki-desktop`; ordinary Cargo tests export only into private temporary directories. The [generation guide](../arch/contracts.md) documents explicit publication with `npm run generate:tsrs` and fresh validation with `npm run validate:tsrs`.

### Threat model: what goes in `message`?

What belongs in `message` depends on who reads it.

**Category A — local single-user tools.** Desktop apps, CLIs, and other surfaces where the end user is also the operator/developer: they own the machine, they own the data, they read the error to fix it themselves. Raw `Display` output including file paths, device names, settings keys, and formatted `#[source]` chains is appropriate; obscuring it just degrades debuggability.

**Category B — multi-tenant, network-served, or end-user-visible applications.** Web apps, SaaS backends, shared-infrastructure tools — anywhere end users are not the same people who read the logs. Raw `Display` leaks implementation detail (filesystem paths, internal config keys, dependency error text, source-chain framing) into a user-visible surface by default. For these projects the rule changes:

- `message: String` carries a **redacted user-safe string** chosen per `code` (e.g. `"The audio input device is not available."`), not the underlying `Display`.
- Raw `Display` plus the `source()` chain go into a separate `details: Option<String>` field that is logged Rust-side and is **not** sent over the wire by default. The frontend sees it only via an explicit "show diagnostics" affordance or a developer build.
- Contract tests must assert that the public `message` does not contain recognisable path separators, environment-variable names, home-directory markers, or other leak-shaped strings for representative inputs.

The category is a **per-project** decision, not per-error. Choose it once at adoption time, document it in your project's copy of this guideline, and update the struct shape if you are Category B.

**How to tell which category you're in.** If you would be comfortable showing the raw text of your Rust-side `stderr` logs to an arbitrary end user, you are Category A. If the answer is "no" for any plausible error, you are Category B.

**Shape for Category B projects**

```rust
pub struct DesktopCommandError {
    pub kind: DesktopErrorKind,
    pub code: DesktopErrorCode,
    pub message: String,           // redacted user-safe text, per-code
    pub details: Option<String>,   // raw Display + source chain; dev-only or gated
}
```

**This workspace is Category A.** The struct shape shown earlier in section 7 (no `details` field, `message` equals `Display`) is the correct implementation here and does not need to change. If a future subsystem becomes network-served or exposes errors to non-local users, re-evaluate.

### Acceptance criteria for changes at this boundary

- `DesktopErrorCode` variant added → corresponding `From` impl arm added → ts-rs binding regenerated → frontend `switch` updated (exhaustive lint catches this) → contract test asserts the new serialized shape.
- Contract test asserts the serialized JSON object's keys and values (expected field names in snake_case, expected code/kind string values), so a serde attribute change cannot silently rename a code. Assert keyed lookups (`obj["code"] == "..."`), not byte-for-byte output — `serde_json` does not guarantee field order without the `preserve_order` feature.
- **Category B only:** redaction tests assert the public `message` does not contain filesystem path patterns, environment-variable references, or source-chain formatting for any `DesktopErrorCode` variant.

---

## 8) Message style and discipline

### The rule

Error messages are user-facing (they appear in logs, CLIs, UI toasts). Style them like plain prose:

- Lowercase first letter: `"failed to read {path}"`, not `"Failed to read..."`.
- No trailing period.
- No `{source}` interpolation in the format string if the variant also uses `#[source]` — duplicating the chain once in `Display` and once in `source()` produces double-logged messages when a formatter walks the chain. Dropping the interpolation does not lose information: chain-walking formatters (`tracing`, `eyre`, `anyhow`) render each `source()` link automatically.
- **Generic-wrapper exemption:** the lowercase-first, verb-led style applies to variants that describe a specific failed operation (e.g., `"failed to read {path}"`). Variants that wrap an entire subsystem's error type without implying a specific operation (e.g., `"WebSocket error"`, `"serialization error"`) use a noun-phrase instead and may retain proper-noun capitalization. A misleading verb-phrase is worse than an honest noun-phrase.
- Include the **distinguishing context** — the file path, the key name, the device name — not just the error category. For Category B projects (see §7 "Threat model"), the redaction rule applies to the public UI-boundary `message`; see that section for details.

### Why

This matches [Rust API guidelines C-GOOD-ERR](https://rust-lang.github.io/api-guidelines/interoperability.html#c-good-err) and plays well with tracing/eyre formatters that walk the `source()` chain. Trailing punctuation and capitalization interact badly when messages get concatenated (`"Failed to parse file. : I/O error: permission denied."`).

### Example

```rust
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("failed to read {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}
```

When a chain-walking formatter prints this, it reads: `failed to read /etc/app/settings.json: permission denied` — with the `#[source]` supplying the tail naturally.

---

## 9) Panics versus errors

### The rule

Return errors for anything reachable at runtime. Panic only for invariants that are provably true — usually at startup, or for operations on literal compile-time inputs.

### Concrete guidance

`unwrap()`/`expect()` are allowed in:

- **Tests** (`#[cfg(test)]`, `tests/`). Assertion code does not need graceful handling.
- **Startup initialization that fails fatally.** `listener.bind(addr).expect("failed to bind listener")` is fine if the process cannot meaningfully proceed; the descriptive `expect` message must explain why it cannot fail or what it means if it does.
- **Provably-infallible operations.** `Regex::new("^foo$").unwrap()` on a literal, `OnceCell::get().unwrap()` after a documented init phase.

`unwrap()` is **forbidden** on:

- User input (parsing what the user typed or sent).
- Network I/O (responses, message bodies, protocol frames).
- File I/O on user-data paths.
- Any code path reachable from a request handler, event loop, or long-running task.

The reviewer test: "could this panic in production, even rarely?" If yes, it must return `Result`.

---

## 10) Ergonomics

### `Send + Sync + 'static`

All public error types must be `Send + Sync + 'static`. This is required for use with `tokio`, `tracing`, and trait-object error bridges. `thiserror` produces this automatically as long as no variant holds a non-`Send` source (e.g. raw pointers, `Rc`, unboxed trait objects). Review new variants for this.

### Size budget

`Result<T, E>` is sized to `max(T, E)` plus discriminant. A fat error enum makes every `Result` in the codebase wide. If `size_of::<E>() > ~128 bytes`, box the larger variants:

```rust
pub enum MyError {
    Common(io::Error),
    RareButLarge(Box<LargePayload>),
}
```

Measure with `size_of::<MyError>()` in a test if uncertain.

An alternative for uniformly-large enums — where *every* variant carries a similarly-heavy payload — is to box the enum at call sites: `Result<T, Box<MyError>>`. This shifts the cost to every error path rather than only the large-payload ones, so it's appropriate only when no one or two variants are the size outliers. Prefer variant-boxing as the default.

### Backtrace capture

`thiserror` supports `#[backtrace]` on source fields. Enable it on the **composition seam** type (see section 6) where errors converge before being logged; enabling it on every variant of every enum produces noisy traces. Backtrace capture is off by default and opted into via `RUST_BACKTRACE=1`.

---

## 11) Anti-patterns

- **Grab-bag enums** that mix unrelated subsystems. Split on cohesion (section 4).
- **Universal `#[non_exhaustive]`** inside a workspace. Section 5.
- **String-blob variants** (`MyError::Something(String)`) when structure is available. Callers cannot discriminate; `Display` has to be parsed. Prefer structured fields.
- **`anyhow`/`?` bypassing the serialization seam.** Any path from a Rust command handler back to the frontend must produce the pinned wire shape; an `anyhow::Error` slipping through breaks the UI contract.
- **`#[from] io::Error`** on sub-enums. Loses context (*which file?*); conflicts with sibling sub-enums that also want it. Use `{ path, source }` constructors instead.
- **`Result<_, String>`** on any crate-public function. It declares the author gave up on variant typing; downstream code has no recourse except string matching.
- **Logging at the catch site while also propagating.** Either log *or* propagate, not both — double-logging appears when a higher layer also logs.
- **`#[error("{source}")]`** as the entire format message. Produces `"I/O error: I/O error: …"` when a chain-walking formatter runs.
- **Forwarding raw `Display` to a Category B UI.** Leaks implementation detail into a user-visible surface. See §7 "Threat model" for the redaction policy and the `details: Option<String>` escape hatch.

---

## 12) When this policy needs to be re-evaluated

- A crate is split out for external publication. Re-enable `#[non_exhaustive]` on its public surface (section 5). Audit library-vs-binary distinctions on the published crate.
- A plugin API, FFI boundary, or stable wire protocol is added. That boundary needs its own explicit contract document; the UI-boundary section (7) is a template.
- A subsystem begins serving errors to users who are not also operators/developers — a network-served admin panel, a public web UI, a multi-tenant API. At that point the project (or that subsystem) shifts from Category A to Category B: add a `details` field to the serialization struct, refactor `From` impls to produce per-`code` redacted `message` strings, and add redaction contract tests. See section 7.
- The workspace grows to a size where `cargo check` on the whole graph becomes slow enough that compile-enforced exhaustiveness feels costly. At that point, `#[non_exhaustive]` *inside* the workspace may be worth re-evaluating as a cost/benefit trade — but that point is not today.

---

## Reading this document from other projects

Projects that are also Rust + TS (e.g. Tauri apps, web-served Rust backends with typed-union clients) can adopt this policy as-is. Make these substitutions:

- **Category (do this first).** Decide Category A (local single-user tools) vs. Category B (multi-tenant, network-served). See §7 "Threat model" for the test and the per-category shape changes.
- **Crate names.** Replace project-specific crate names in examples with your own. The rules are crate-name-agnostic.
- **Composition seam name.** `WiringError` is this workspace's name. Pick a name that matches your bootstrap module (e.g. `BootError`, `StartupError`).
- **Serialization seam name.** `DesktopCommandError` is this workspace's name; frameworks differ (Tauri "commands", Electron IPC, HTTP handlers). The shape — `{ kind, code, message }` for Category A, plus `details: Option<String>` for Category B, with ts-rs-exported enums for `kind` and `code` — ports unchanged.
- **Frontend framework specifics.** Exhaustive-switch lints differ by tool (ESLint `consistent-return-enum`, TypeScript `switch` exhaustiveness via `never`). Enable whichever your frontend uses.

Anything not substituted above is a principle, not a convention — change it only if you also change the reasoning, and record the change in your own guideline.
