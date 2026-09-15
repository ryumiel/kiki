# Checklist Step Verification Gap

## Affected Modules

- `crates/kiki-core/src/checklists/`
- `crates/kiki-runtime/src/runtime/`

## Impact

Runtime progression does not implement the intended per-step verification or explicit pilot
fallback. It can advance steps without evidence that their required states have been reached.
This describes internal progression; pilot-visible false-completion feedback has not been established.

## Why It Exists

The [rule evaluation path](../../crates/kiki-runtime/src/runtime/mod.rs) starts suggested checklists
and immediately invokes [confidence-based advancement](../../crates/kiki-core/src/checklists/runner.rs).
Approach can suggest the landing checklist; confidence of at least 0.6 advances an active step in
that same evaluation and on later evaluations, without a step-specific predicate. Phase confidence
therefore stands in for completion evidence. Completed or aborted state remains stored, preventing
another start in the same engine instance.

## Suggested Cleanup Direction

Preserve the [intended behavior](../specs/comms-intents/checklists.md). Require evidence for the
current step or explicit pilot progression, hold mismatches, and define lifecycle reset behavior.
Test repeated high-confidence evaluations as well as missing telemetry and subsequent starts.

## Cleanup Trigger

Before qualifying automatic checklist progression or adding pilot progression controls.

## Priority

Medium

## Related Docs

- [Implementation follow-up #270](https://github.com/ryumiel/kiki/issues/270)
- [Checklist behavior](../specs/comms-intents/checklists.md)
- [Code-driven rule engine](code-driven-rule-engine.md) — separate debt about suggestion-rule extensibility
