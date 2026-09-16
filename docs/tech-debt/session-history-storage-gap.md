# Session History Storage Gap

## Affected Modules

- `crates/kiki-runtime/src/wiring.rs`
- `crates/kiki-core/src/logging/`
- `crates/kiki-desktop/src/commands/session_events.rs`
- `desktop/src/components/views/SessionTimelineView.tsx`

## Impact

The desktop's historical event query does not reach the runtime's persisted session directory in
normal development or installed layouts. It returns no persisted history when its separate lookup
directory is absent. Live timeline entries can still appear independently.

## Why It Exists

[Runtime wiring](../../crates/kiki-runtime/src/wiring.rs) supplies the resolved `AppPaths.sessions`
directory to the event logger. The [desktop query](../../crates/kiki-desktop/src/commands/session_events.rs)
instead constructs `workspace_path/session-logs`. The writer and reader use compatible JSONL
formats but independently choose directories. Reader tests manually populate the legacy directory
and replicate parsing without exercising the actual writer-to-reader wiring.

## Suggested Cleanup Direction

Share the resolved session storage authority between logging and retrieval. Exercise the actual
writer and query together under development, installed, and overridden data roots. Preserve
filtering, pagination, session selection, and live/history merging; define unavailable-storage
behavior and any legacy-file compatibility explicitly.

## Cleanup Trigger

Before using persisted Session Timeline history for diagnostics or extending the query surface.

## Priority

Medium

## Related Docs

- [Implementation follow-up #272](https://github.com/ryumiel/kiki/issues/272)
- [Desktop module](../../crates/kiki-desktop/src/README.md)
- [Runtime architecture](../../crates/kiki-runtime/architecture.md)
