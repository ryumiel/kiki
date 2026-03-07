# Module Doc Template

Use module docs when a module is important enough that code alone does not make
ownership, boundaries, verification, or tricky constraints obvious.

## When To Add Module Docs

- The module owns distinct runtime responsibilities.
- The module has platform-specific setup or behavior.
- The module has non-obvious boundaries or failure modes.
- The module has local verification workflows that are worth documenting.
- The module owns tricky algorithms, invariants, or implementation constraints.

## Module `README.md`

```md
# <Module>

## Purpose
<What this module owns>

## Public API / entry points
<Main binaries, library entry points, commands, or services>

## Dependencies
<Important upstream/downstream dependencies>

## Quickstart
<How to run, build, or exercise the module locally>
```

## Module `architecture.md`

```md
# <Module> Architecture

## Ownership
<Clear responsibility boundary>

## Data flow
<Important internal or external flows>

## Key decisions
<Local design choices that matter for maintainers>

## Non-obvious constraints
<Tricky invariants, algorithms, edge cases, or integration quirks>

## Failure modes & observability
<What breaks, how it shows up, and what signals exist>
```

## Optional `tests/README.md`

```md
# <Module> Tests

## How to run
<Unit, integration, fixture, or e2e commands>

## Fixtures and env vars
<Required data, test doubles, secrets, or flags>

## Scenario notes
<What important scenarios or failure cases the tests cover>
```

## Usage Notes

- Put module-owned tricky logic here instead of creating a side bucket.
- Link upward to `docs/arch/`, `docs/specs/`, `docs/adr/`, or `docs/ipc/` when the module doc depends on broader repo truth.
- Keep module docs local and focused; avoid repeating system-wide architecture.
