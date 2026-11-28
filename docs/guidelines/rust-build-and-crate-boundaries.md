# Rust Build and Crate Boundaries

Use this guide when changing Kiki's Cargo packages, features, test targets, or
product build inputs. The [architecture overview](../arch/overview.md#crate-roles--responsibilities)
describes the current crate owners and dependency graph.

## Decide where the boundary belongs

Start with responsibility and dependency direction. Identify who owns the
behavior, who consumes it, and what each consumer needs to build. Use change
frequency to choose between placements that already respect those boundaries.

1. **Place frequently changing product policy near its consumer.** In Kiki,
   a change to Desktop startup belongs on the product side of the graph.
   A lifecycle rule shared by Integration and Headless can change frequently
   and still belong in Runtime, where both products get the same behavior.
2. **Put shared contracts below their consumers.** A lower-level crate can own
   stable types, protocols, and interfaces that several consumers need.
   Desktop and the binding exporter both depend on `kiki-desktop-contracts`,
   so the exporter can use the product's Rust types without building the app,
   Runtime, or VR. A type used by one module can stay with that module.
3. **Separate core decisions from OS, GPU, and UI dependencies.** Give core
   logic explicit inputs and observable outputs so its tests can run without a
   device or window. Keep actual callback, rendering, and event wiring with the
   adapter that exercises it. Modules can provide this separation within a crate.
4. **Keep `main.rs` thin.** A binary entrypoint can read arguments, select its
   role, delegate startup, and return the exit status. Kiki's Desktop product
   supplies the generated Tauri context and owns its resources and packaging.
   Its non-iOS entrypoints delegate shared app assembly to `kiki-desktop-app`.
5. **Limit how far generic implementations travel.** Expose a type parameter
   when callers need to choose the type. If only input conversion varies, a
   thin generic function can convert once and call a concrete implementation.
   This keeps the shared body out of each type-specific instantiation.
6. **Use a module while ownership, consumers, and build needs coincide.** A
   separate crate is useful when it exposes an independently consumed API,
   removes a dependency from a supported build, or isolates a product or
   platform that needs its own verification. For example, standalone
   `kiki-tools` can build its DCS operations without Runtime. Each small crate
   adds a compilation unit and a boundary to maintain. A proposed speedup
   needs evidence from the affected build path.

## Keep test support with its owner

Keep helpers local to their owner until multiple crates need them. Use
`dev-dependencies` for test-only dependencies. Features such as Tokio's
`test-util` belong to the builds that exercise them. See the
[Testing Guideline](testing-guideline.md) for assertions, fixtures, and target placement.

## Review dependency costs

Inspect the graph when adding or upgrading a dependency, changing default
features, or investigating a build regression. Match the package selection,
target, and feature flags of the command under investigation. For example,
these commands inspect the standalone Windows Desktop build:

```sh
cargo tree --locked -p kiki-desktop --target x86_64-pc-windows-msvc -e normal,build --duplicates
cargo tree --locked -p kiki-desktop --target x86_64-pc-windows-msvc -e features,no-dev
cargo tree --locked -p kiki-desktop --target x86_64-pc-windows-msvc -e features,no-dev --invert tokio
```

The first command lists packages present at multiple versions and their
consumers. The second shows which features each dependency requests. The third
traces the paths that enable Tokio features. For workspace tests, match the
workspace selection and exclusions, and include development dependencies
(`-e features` for the feature view).

| What to inspect | When to change it |
| --- | --- |
| Default features | Disable an unused default when the supported product still works and no other dependency enables it. |
| Multiple versions | Follow each version to its consumers. Consolidate when their version requirements can be reconciled without losing required behavior. |
| Procedural macros | Check the cost of compiling the macro crate and compiling its consumers. Keep derives that maintain a shared contract unless the replacement preserves that guarantee. |
| Generics | If repeated type-specific code generation is costly, move the common work into a concrete function. The dependency graph alone cannot show monomorphization cost. |
| Build scripts | For a script that reruns on an unrelated edit, match its `rerun-if-changed` and `rerun-if-env-changed` declarations to the files and environment it reads. Verify that changing a real input still triggers it. |
| Native dependencies | Keep device and platform libraries with their consumers so portable logic can build independently. |
| Feature unification | Trace the consumer that requests each feature. Align equivalent builds where their requirements match. Preserve features that exercise a distinct test or product configuration. |

Kiki has examples of both decisions:

- **Keep separate Runtime configurations.** Windows workspace tests use
  `tokio/test-util` for virtual time and `kiki-vr/test-support` for VR worker
  tests. The standalone Desktop link verifies the product with those features
  disabled. Enabling them in the product to reuse a test build would change
  the configuration the link verifies.
- **Remove the exporter’s dependency on Desktop.** The ts-rs drift check needs
  the same Rust types the app uses. With those types in
  `kiki-desktop-contracts`, the exporter can regenerate the bindings and
  compare them with the checked-in files without compiling Desktop, Runtime,
  or VR. The standalone product build still verifies the Desktop link.

## Verify the affected build paths

Treat build savings as a separate claim from improved ownership.
Kiki's shared Desktop rlib separates app assembly from product packaging. The
workspace test and standalone product invocations can still compile distinct
Runtime and shared-app units.

1. **Compare the dependency and feature graphs.** Use the same package
   selection, target, and feature flags before and after the change. Compare
   transitive features even when the crate's own feature list matches.
   [Cargo feature resolution](https://doc.rust-lang.org/cargo/reference/features.html#feature-resolver-version-2)
2. **Exercise the entrypoints that own each guarantee.** Verify the affected
   product with its supported default and reduced configurations and run the
   relevant test targets. A Desktop change can require both workspace tests and
   the [standalone Windows product link and role check](../../crates/kiki-desktop/src/README.md#native-test-diagnostics).
   Run the independent binding check when the types or exporter change. For package inputs or
   native behavior, follow the [platform qualification scope](../getting-started.md#platform-qualification-scope).
   Use the commands in the [local test guide](../getting-started.md#running-tests)
   and the affected CI workflow.
3. **Check reuse in the real build.** Use `--timings` and the build logs to
   identify which Cargo units compiled or were reused. Record compiler cache
   hits separately from Cargo reusing files in its output directory. Use linker
   records to count calls and compare wall time. When comparing `cargo check`,
   `cargo clippy`, and `cargo test`, account for the profile and required
   outputs as well as features. A test executable needs linked code even when
   an earlier check produced metadata for the same types. [Cargo timings](https://doc.rust-lang.org/cargo/reference/timings.html)

## Measure build performance changes

State which compilation or link work the change is expected to remove. Compare
the same commands on the same machine with equivalent tooling, target,
profile, and cache configuration. Record each condition separately.

- **Empty Cargo output.** Record whether the compiler cache starts empty or
  populated.
- **After an edit.** Warm the output for each revision before making a comparable
  representative edit. Record what Cargo rebuilds.
- **No changes.** Rerun with existing output to measure the usual validation
  loop and confirm what stays fresh.

For variable timings, alternate baseline and candidate order and repeat.
Record total elapsed time and the stages that changed. Parallel compiler,
linker, and test durations can overlap. Use elapsed time at the command or
pipeline boundary for the overall comparison. See [CI timing collection](../ci/pipeline-architecture.md#ordinary-validation-timings).
