# Code-Driven Rule Engine

## Status

Accepted debt

## Affected Modules

- `crates/kiki-core`

## Impact

RuleEngine::evaluate() uses hard-coded if statements to check flight phases and trigger checklist suggestions or callouts. Adding new rules requires a code change, recompile, and redeployment. This contrasts with the intent catalog and terrain presets, which are fully data-driven and can be extended without code changes.

## Why It Exists

The rule engine was built with a small, fixed set of flight-phase rules that did not justify a declarative rule format. The hard-coded approach was simple and sufficient for the initial rule set.

## Suggested Cleanup Direction

- Define a declarative rule format (JSON or YAML) that maps flight phases and conditions to actions (checklist suggestions, callouts, state transitions).
- Load rules at startup from a rules directory, similar to how intent_definitions/ works for the intent catalog.
- Keep the Rust evaluation engine but make it interpret data-driven rule definitions rather than hard-coded conditions.

## Cleanup Trigger

This debt should be addressed when the rule set grows beyond what is comfortable to maintain as hard-coded conditions, or when operators or content creators need to customize rules without building the project.

## Priority

Medium

## Related Docs

- [docs/arch/overview.md](../arch/overview.md)
- [docs/specs/interaction-model.md](../specs/interaction-model.md)
