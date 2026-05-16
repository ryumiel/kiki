# Documentation Checklists

Quick operational checklists that complement
[documentation-standard.md](documentation-standard.md),
[initial-gardening-guide.md](initial-gardening-guide.md), and
[code-review-guideline.md](code-review-guideline.md). Keep policy and
rationale in those docs; use this file for fast review and migration lookup.

## Documentation Impact Gate

Run this gate before opening a PR and again when review changes alter scope.
Every PR must choose either the update path or the no-update path.

- **Update path:** update every durable owner touched by the change in the same
  PR, then list the validation that proves the docs, contracts, examples, and
  navigation stayed aligned.
- **No-update path:** write `No doc/spec/contract update needed because...`
  with a short rationale in the PR description.

Check these Kiki-specific impact areas:

- Core/Rio IPC or tool request flow: update `contracts/` and related
  `docs/ipc/` material.
- DCS-BIOS telemetry ingestion: update contracts, fixtures, architecture, or
  `docs/knowledge/` when exported state, assumptions, or external behavior
  changes.
- Audio capture, recognition, or streaming: update
  `docs/ipc/desktop-rio-audio.md`, architecture docs, or module docs.
- Desktop Tauri commands or events: update desktop/module docs and any IPC
  examples that describe the command boundary.
- VR overlay shared memory: update `docs/ipc/vr-overlay-shmem.md`, module docs,
  or shared-memory contract notes.
- Specs, roadmap, ADRs, or tech debt: update the owning bucket when behavior,
  planned outcomes, durable decisions, or structural debt changes.
- Module docs: update the owning module `README.md`, `architecture.md`, or local
  test docs when tricky logic, invariants, or setup paths change.
- Navigation and discoverability: update `MAP.md` when docs or code move, or a
  new major path appears.

## Change Review Checklist

- Contracts or interfaces changed: update `contracts/`, related `docs/ipc/` material, and affected tests or e2e scenarios.
- Docs or code moved, or a new major path was added: update `MAP.md`.
- Root workflow changed: update `AGENTS.md`.
- Major module added or reshaped: add or update the module `README.md`, `architecture.md`, and local test docs when needed.
- Durable design decision changed: add or update an ADR.
- New or updated doc stored by scope: use `docs/arch/` for cross-module architecture, module docs for module-owned algorithms and internals, `docs/specs/` for intended behavior, `docs/knowledge/` only for external systems we do not own, `docs/harness/` for harness or environment assumptions, and `docs/roadmap/` only for forward-looking roadmap direction and target outcomes.
- Legacy bucket file touched: reclassify or delete it; do not add new files to retirement buckets.
- Structural debt discovered or resolved: update `docs/tech-debt/`.
- Validation needed: run `npm run validate:docs` for routine documentation validation; use the individual doc validators below for targeted checks.

## Gardening Review Checklist

- Can a newcomer find the root overview, `MAP.md`, and the main architecture doc quickly?
- Is every important interface owned by `contracts/`?
- Does every active doc have one clear owning bucket?
- Has durable content been merged into owned docs instead of parked in a side bucket?
- Are external-system quirks in `docs/knowledge/` rather than internal design docs?
- Are harness and environment assumptions in `docs/harness/` rather than knowledge or roadmap docs?
- Does module-specific tricky logic live in module docs?
- Does cross-module tricky behavior live in `docs/arch/`?
- Have stale shadow docs been deleted after useful content was extracted?
- Do validation checks catch obvious link or path drift?

## Validation Commands

- `npm run validate:docs`
- `npm run validate:local`
- `npm run lint:markdown`
- `npm run validate:mermaid`
- `node scripts/validate-doc-paths.mjs`
- `node scripts/validate-doc-ports.mjs` when architecture docs or port references change
- `npm run check:docs:conformance` for advisory semantic documentation
  conformance checks

## Advisory Conformance Checks

`npm run check:docs:conformance` reports likely semantic documentation
governance issues without enforcing them. It currently checks for:

- unresolved template placeholders or task markers in durable docs, skipping
  guideline templates, fenced examples, and inline code
- missing required headings for ADRs, roadmap items, tech-debt items, and
  module documentation types
- possible `MAP.md` coverage gaps for primary durable docs

The command is advisory unless a separate issue explicitly promotes one of its
rules into CI or hooks. Findings should be reviewed for intent before editing
docs; some reports may identify historical template drift rather than work that
belongs in the current PR.

Initial trial on 2026-05-16 reported 49 advisory findings in the current repo.
The known baseline is mostly older ADR/module docs missing newer template
headings, plus possible `MAP.md` coverage candidates for supporting docs. Treat
that count as trial evidence, not as an enforcement threshold.
