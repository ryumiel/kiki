# Dependency Audit Guideline

**Applies to:** Cargo, root npm tooling, Rio, desktop/Tauri, dependency
lockfiles, and dependency-audit findings in the Kiki repository\
**Goal:** Keep dependency remediation scoped, reviewable, and tied to runtime
exposure without hiding unrelated lockfile drift.

---

## 1) Scope

Kiki has five dependency surfaces that must be reviewed independently:

- **Rust workspace:** `Cargo.toml`, crate manifests, `Cargo.lock`, and
  `cargo audit` findings.
- **Root Node tooling:** root `package.json`, `package-lock.json`, and root
  `npm audit` findings.
- **TypeScript Rio compatibility host:** `rio/package.json`, `rio/package-lock.json`,
  and the separate Rio npm audit report for the retained operating package.
- **Go Rio service:** `kiki-rio/go.mod`, `kiki-rio/go.sum`, and the Go module graph.
- **Desktop/Tauri package:** `desktop/package.json`,
  `desktop/package-lock.json`, desktop frontend code, and Tauri integration.

Follow the [implementation and verification policy](../../CONTRIBUTING.md#implementation-and-verification)
when an audit finding suggests adding a Rust crate or npm package.

---

## 2) Audit finding triage

For each finding, identify the affected dependency, whether it is direct or
transitive, the consumers that reach it, and the runtime exposure. Then choose
one of these outcomes.

| Outcome | Use when | PR expectation |
|---------|----------|----------------|
| **Dependency update** | A compatible update removes the finding without expanding scope or breaking supported workflows. | Update only the relevant manifest and lockfile entries, explain the affected dependency surface, and run the matching audit plus normal validation. |
| **Temporary ignore or override** | The finding is real, but no compatible low-risk update is available, or remediation depends on an upstream stack update. | Add or update the ignore with advisory id, affected dependency path, runtime exposure, rationale, owner-facing cleanup trigger, and expected review point. |
| **Follow-up tech-debt entry** | Remediation needs broader design, a coordinated dependency refresh, CI or hook policy changes, or risk review outside the current issue. | Create or update `docs/tech-debt/` with affected modules, impact, why it exists, cleanup trigger, priority, and related docs. |
| **No action** | The finding does not affect the checked dependency surface, is already fixed by the proposed change, is a false positive with evidence, or is unreachable in Kiki's supported runtime. | State the evidence in the PR description or review comment. Do not add ignores for findings that no longer apply. |

Prefer a dependency update when it is narrow and compatible. Prefer a
follow-up tech-debt entry over bundling a broad dependency refresh into an
unrelated PR.

---

## 3) Lockfile policy

Lockfiles are review evidence. Keep each lockfile diff scoped to the dependency
work being proposed.

- `Cargo.lock` changes must correspond to Rust manifest changes, cargo-audit
  remediation, or a clearly named Rust lockfile refresh.
- Root `package-lock.json` changes must correspond to root npm tooling changes
  or root npm-audit remediation.
- `rio/package-lock.json` changes must correspond to the TypeScript compatibility
  host manifest, its npm audit remediation, or an explicitly scoped lockfile refresh.
- Changes to `kiki-rio/go.sum` must correspond to Go dependency work.
- `desktop/package-lock.json` changes must correspond to desktop or Tauri
  package work.
- Do not mix unrelated lockfile refreshes across Cargo, root npm, Rio, and
  desktop in the same PR.
- Do not commit lockfile churn produced by incidental installs, local platform
  differences, or package-manager version drift.
- If multiple lockfiles must change together, explain why the dependency graph
  crosses those surfaces.

When reviewing a lockfile-only change, verify that the new resolved versions
and transitive paths match the stated audit or maintenance purpose.

---

## 4) Runtime exposure review

Every audit remediation PR must call out which runtime consumers are exposed to
the affected dependency and how. Use this as the minimum checklist:

- **Core runtime:** telemetry ingestion, intent execution, state updates,
  WebSocket or SSE servers, and file or network input.
- **Rio:** WebSocket clients or servers, tool-request IPC payload handling,
  speech or agent-side voice services, and JSON parsing.
- **Desktop/Tauri:** frontend dependencies, Tauri commands, local filesystem
  access, app settings, and desktop-to-Core or desktop-to-Rio IPC.
- **Audio:** capture, playback, mixer paths, codecs, buffering, and any code
  touched by real-time callbacks.
- **IPC and WebSocket surfaces:** malformed input handling, authentication,
  backpressure, reconnection, and contract-defined messages.
- **VR overlay:** shared-memory writers or readers, overlay consumers, binary
  layout handling, and Windows-specific integration.

For each exposed consumer, state whether the affected code is runtime-reachable
in Kiki, build-time only, test-only, platform-specific, or currently unreachable
under supported workflows.

---

## 5) Temporary ignores and overrides

Temporary audit ignores and dependency overrides must be narrow and removable.
They are acceptable only when the PR records enough context for a later cleanup.

Each ignore or override must include:

- advisory id or audit finding identifier
- affected dependency and the shortest known dependency path
- affected dependency surface, such as Cargo, root npm, Rio, or desktop
- runtime exposure assessment
- rationale for why an immediate update is not appropriate
- cleanup trigger, such as an upstream release, planned stack refresh, or
  replacement of an affected runtime path
- review point, such as the next planned dependency refresh or a named
  tech-debt entry

Do not leave permanent ignores for findings that can be resolved by a narrow,
compatible update.

---

## 6) PR evidence

Dependency remediation PRs should make review easy by including:

- audit command output or a concise summary of the before and after findings
- dependency surface affected: Cargo, root npm, Rio, desktop, or a combination
- lockfiles changed and why each changed
- runtime exposure for affected consumers
- any proposed new Rust crate or npm package and any required separate approval
- any temporary ignores, overrides, or tech-debt entries created or updated
- validation run, including relevant audits and normal repository checks

Documentation-only policy changes do not need dependency audits unless they
change dependency metadata, CI behavior, hooks, or lockfiles.

---

## 7) Existing transitive advisory debt

Known transitive Cargo advisory debt is tracked in
[cargo-audit-transitive-unsound-advisories.md](../tech-debt/cargo-audit-transitive-unsound-advisories.md).
Use this guideline when updating that entry, removing resolved ignores, or
deciding whether a future advisory belongs in a tech-debt entry instead of an
unrelated dependency PR.

## 8) Independent audit reporting

The dependency-audit workflow reports Cargo, root npm, Rio npm, and desktop npm independently.
The [platform/gate decision](../adr/ci-platform-ownership-and-merge-gates.md)
requires separate audit results without suppressing correctness scheduling or
failing its intended Code Gate. The independent [audit workflow](../../.github/workflows/audits.yml) implements
these four surfaces; the [CI architecture](../ci/pipeline-architecture.md#selection-stable-results-and-audits)
owns its triggers, report retention and selection/evaluation verification.
Do not disguise audit findings or audit infrastructure failures as success with
a blanket continue-on-error policy. An unavailable audit is missing evidence.

The repository maintainer owns triage until explicitly delegated to a dependency
maintainer. Review scheduled reports at least weekly, before the next release
qualification and on new critical findings. Each surface reports on relevant
changes, scheduled runs and manual dispatch through the independent workflow.
Retain command/tool versions and finding or infrastructure-failure summaries in
the audit workflow summary/artifacts. For actionable findings, create or update
a scoped GitHub issue or existing tech-debt entry, deduplicating by advisory and
dependency path. Record exposure, owner, disposition and review trigger using
this guideline's triage and exception requirements. No external notification is
implied. Audit separation does not waive remediation or broaden dependencies.

The documentation checklist's audit-reporting item verifies ownership and report
cadence; the implementing workflow's negative test proves an audit failure leaves
selected correctness jobs runnable and their gate unaffected.
